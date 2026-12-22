//! Runs a job from video to subtitles.
//!
//! Three things happen at once, so none waits for the others:
//!
//! ```text
//! reader thread      decode chunk, find speech      (processor)
//! listening thread   Whisper                        (graphics chip)
//! translator thread  OpenAI                         (network)
//! ```
//!
//! The reader is at most one chunk ahead. However long the video is, no more
//! than three chunks of audio are ever in memory, and none is written to disk.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{self, Decoder, SAMPLE_RATE};
use crate::cache::{Cache, HeardChunk, Plan};
use crate::clean::clean;
use crate::event::{Cue, ErrorKind, Event, Span, UserError};
use crate::listen::{prompt_from_notes, Listener};
use crate::models::{self, ModelId};
use crate::settings::Settings;
use crate::speech::{self, VoiceDetector, Window};
use crate::srt::{self, Language};
use crate::system::{self, StayAwake};
use crate::translate::Translator;
use crate::{key, plan};

const WAVEFORM_BARS: usize = 1200;

#[derive(Debug, Clone)]
pub struct JobRequest {
    pub input: PathBuf,
    pub model: ModelId,
    /// What the video is about, names and so on. May be empty.
    pub notes: String,
    pub settings: Settings,
}

/// Tells every part of a job to wind down.
#[derive(Clone, Default)]
pub struct Stop {
    /// The user pressed Pause.
    user: Arc<AtomicBool>,
    /// Another part of the job failed.
    failed: Arc<AtomicBool>,
}

impl Stop {
    /// Something failed, so the rest of the job has no point.
    pub fn set(&self) {
        self.failed.store(true, Ordering::Relaxed);
    }

    pub fn is_set(&self) -> bool {
        self.user.load(Ordering::Relaxed) || self.failed.load(Ordering::Relaxed)
    }

    /// Sleep unless told to stop. Returns false if it was.
    pub fn sleep(&self, duration: Duration) -> bool {
        let until = Instant::now() + duration;
        while Instant::now() < until {
            if self.is_set() {
                return false;
            }
            thread::sleep(Duration::from_millis(50).min(until - Instant::now()));
        }
        !self.is_set()
    }
}

/// Lets go of the job without stopping it when dropped.
#[derive(Clone)]
pub struct JobHandle {
    stop: Stop,
}

impl JobHandle {
    /// Stop soon. The job ends with [`Event::Paused`], and running it again
    /// continues where it stopped.
    pub fn pause(&self) {
        self.stop.user.store(true, Ordering::Relaxed);
    }
}

type Emit = Arc<dyn Fn(Event) + Send + Sync>;

/// Run a job on background threads. `emit` is called from those threads. The
/// last event is always `Finished`, `Paused` or `Failed`.
pub fn start(request: JobRequest, emit: impl Fn(Event) + Send + Sync + 'static) -> JobHandle {
    let stop = Stop::default();
    let handle = JobHandle { stop: stop.clone() };
    let emit: Emit = Arc::new(emit);
    thread::spawn(move || {
        if crate::demo::enabled() {
            crate::demo::run(&request.input, &stop.user, |e| emit(e));
            return;
        }
        let _awake = StayAwake::new();
        let outcome = catch_unwind(AssertUnwindSafe(|| run(&request, &stop, &emit)))
            .unwrap_or_else(|panic| Err(UserError::internal(panic_text(&*panic))));
        emit(match outcome {
            Ok(finished) => finished,
            Err(_) if stop.user.load(Ordering::Relaxed) => Event::Paused,
            Err(error) => Event::Failed(error),
        });
    });
    handle
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "unexpected crash".into())
}

/// A decoded chunk with its speech marked. Times are within the chunk.
struct Prepared {
    chunk: usize,
    audio: Vec<f32>,
    speech: Vec<Span>,
    windows: Vec<Window>,
}

fn run(request: &JobRequest, stop: &Stop, emit: &Emit) -> Result<Event, UserError> {
    let started = Instant::now();
    let source = audio::open(&request.input)?;
    emit(Event::Opened { duration: source.duration.unwrap_or(0.0), audio: source.track.label() });
    // Better to hear about a missing key now than after an hour of listening.
    let key = key::load().ok_or_else(|| {
        UserError::new(
            ErrorKind::Key,
            "Subly needs an OpenAI key to translate.",
            "Add one in Settings, then press Try again.",
        )
    })?;
    let cache = Cache::for_video(&request.input)
        .map_err(|e| UserError::disk("Couldn't read the video.", e))?;
    let prompt = prompt_from_notes(&request.notes);
    let heard_before = |span: Span| cache.heard(span, request.model, prompt.as_deref());

    let length = request.settings.chunk_length;
    let known_plan = cache.plan(length);
    let nothing_to_hear =
        known_plan.as_ref().is_some_and(|p| p.chunks.iter().all(|c| heard_before(*c).is_some()));

    thread::scope(|scope| {
        // Fetch and load the model while the audio is being read.
        let (model_tx, model_rx) = sync_channel(1);
        if !nothing_to_hear {
            scope.spawn(move || {
                let _ = model_tx.send(load_model(request.model, stop, emit));
            });
        }

        let result = (|| {
            let plan = match known_plan {
                Some(plan) => plan,
                None => {
                    let plan = make_plan(&source, request, stop, emit)?;
                    cache.save_plan(length, &plan);
                    plan
                }
            };
            emit(Event::Planned { chunks: plan.chunks.clone(), waveform: plan.waveform.clone() });
            let earlier: Vec<Option<HeardChunk>> =
                plan.chunks.iter().map(|c| heard_before(*c)).collect();

            let (audio_tx, audio_rx) = sync_channel(1);
            if let Some(last) = earlier.iter().rposition(Option::is_none) {
                let wanted: Vec<(Span, bool)> = plan.chunks[..=last]
                    .iter()
                    .zip(&earlier)
                    .map(|(span, heard)| (*span, heard.is_none()))
                    .collect();
                let source = &source;
                scope.spawn(move || {
                    if let Err(e) = prepare_chunks(source, &wanted, stop, &audio_tx) {
                        let _ = audio_tx.send(Err(e));
                    }
                });
            }

            let cost = Mutex::new(0.0f64);
            let usage = |emit: &Emit| {
                let cost_usd = *cost.lock().unwrap_or_else(|e| e.into_inner());
                emit(Event::Usage { memory_mb: system::memory_mb(), cost_usd });
            };
            thread::scope(|inner| {
                let (text_tx, text_rx) = channel::<(usize, Vec<Cue>)>();
                let translation = inner.spawn(|| {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        translate_chunks(request, &key.secret, &cache, text_rx, stop, emit, &cost)
                    }))
                    .unwrap_or_else(|p| Err(UserError::internal(panic_text(&*p))));
                    if result.is_err() {
                        stop.set();
                    }
                    result
                });

                let heard = listen_to_chunks(
                    request,
                    &plan,
                    earlier,
                    prompt.as_deref(),
                    &cache,
                    model_rx,
                    audio_rx,
                    text_tx,
                    stop,
                    emit,
                    &|| usage(emit),
                );
                if heard.is_err() {
                    stop.set();
                }
                let translated = translation
                    .join()
                    .unwrap_or_else(|p| Err(UserError::internal(panic_text(&*p))));
                usage(emit);
                // When one side fails the other is told to stop, and reports
                // being cancelled. The real reason is the other error.
                match (heard, translated) {
                    (Ok(()), done) => done,
                    (Err(e), Err(other)) if e.kind == ErrorKind::Cancelled => Err(other),
                    (Err(e), _) => Err(e),
                }
            })
        })();
        if result.is_err() {
            stop.set();
        }
        let cues = result?;

        if cues.is_empty() {
            return Err(UserError::new(
                ErrorKind::NoSpeech,
                "Nobody seems to be talking in this video.",
                "Subly found no Japanese speech to translate. If there is some, try the Large model.",
            ));
        }
        emit(Event::Saving);
        let files = save(request, &cache, &cues, emit)?;
        Ok(Event::Finished { files, lines: cues.len(), seconds: started.elapsed().as_secs_f64() })
    })
}

fn load_model(id: ModelId, stop: &Stop, emit: &Emit) -> Result<Listener, UserError> {
    if !id.is_installed() {
        models::download_until(id, &|| stop.is_set(), |d| {
            emit(Event::ModelDownload {
                done: d.done,
                total: d.total,
                bytes_per_second: d.bytes_per_second,
            });
        })?;
    }
    emit(Event::ModelLoading);
    let begun = Instant::now();
    let listener = Listener::load(&id.path())?;
    emit(Event::ModelReady {
        seconds: begun.elapsed().as_secs_f64(),
        device: if cfg!(target_os = "macos") {
            format!("{} GPU", system::SystemInfo::detect().chip)
        } else {
            "the processor".into()
        },
    });
    Ok(listener)
}

fn make_plan(
    source: &audio::Source,
    request: &JobRequest,
    stop: &Stop,
    emit: &Emit,
) -> Result<Plan, UserError> {
    let expected = source.duration.map_or(0, |d| (d / audio::FRAME_SECONDS) as usize);
    let loudness = audio::measure(
        source,
        || !stop.is_set(),
        |fraction, frames| {
            emit(Event::Scanning {
                fraction,
                waveform: audio::waveform(frames, expected, WAVEFORM_BARS),
            });
        },
    )?;
    let target = plan::target_seconds(request.settings.chunk_length, loudness.duration);
    Ok(Plan {
        duration: loudness.duration,
        waveform: audio::waveform(&loudness.frames, 0, WAVEFORM_BARS),
        chunks: plan::split(&loudness.frames, loudness.duration, target),
    })
}

/// Decode chunks in order and find the speech in them. `wanted` says which
/// ones; the rest is skipped over.
fn prepare_chunks(
    source: &audio::Source,
    wanted: &[(Span, bool)],
    stop: &Stop,
    out: &SyncSender<Result<Prepared, UserError>>,
) -> Result<(), UserError> {
    let mut detector = VoiceDetector::new()?;
    let mut decoder = Decoder::start(source)?;
    let sample = |t: f64| (t * SAMPLE_RATE as f64).round() as usize;
    for (chunk, (span, needed)) in wanted.iter().enumerate() {
        if stop.is_set() {
            return Err(UserError::cancelled());
        }
        let count = sample(span.end) - sample(span.start);
        if !needed {
            decoder.skip(count)?;
            continue;
        }
        let mut audio = decoder.read(count)?;
        speech::even_out(&mut audio);
        let speech = detector.detect(&audio)?;
        let windows = speech::pack(&speech, &audio);
        if out.send(Ok(Prepared { chunk, audio, speech, windows })).is_err() {
            // The listening side has stopped.
            return Ok(());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn listen_to_chunks(
    request: &JobRequest,
    plan: &Plan,
    earlier: Vec<Option<HeardChunk>>,
    prompt: Option<&str>,
    cache: &Cache,
    model: Receiver<Result<Listener, UserError>>,
    audio: Receiver<Result<Prepared, UserError>>,
    text: Sender<(usize, Vec<Cue>)>,
    stop: &Stop,
    emit: &Emit,
    usage: &dyn Fn(),
) -> Result<(), UserError> {
    let mut listener: Option<Listener> = None;
    let keep_sounds = request.settings.keep_sounds;
    for (chunk, earlier) in earlier.into_iter().enumerate() {
        if stop.is_set() {
            return Err(UserError::cancelled());
        }
        let span = plan.chunks[chunk];
        let begun = Instant::now();
        let cached = earlier.is_some();
        let heard = match earlier {
            Some(heard) => {
                emit(Event::SpeechFound { chunk, speech: heard.speech.clone() });
                heard
            }
            None => {
                let prepared =
                    audio.recv().map_err(|_| UserError::internal("the audio reader stopped"))??;
                debug_assert_eq!(prepared.chunk, chunk);
                let to_video = |s: &Span| Span::new(s.start + span.start, s.end + span.start);
                let speech: Vec<Span> = prepared.speech.iter().map(to_video).collect();
                emit(Event::SpeechFound { chunk, speech: speech.clone() });

                let mut lines = vec![];
                if !prepared.windows.is_empty() {
                    if listener.is_none() {
                        listener =
                            Some(model.recv().map_err(|_| {
                                UserError::internal("the speech model didn't load")
                            })??);
                    }
                    let listener = listener.as_mut().expect("loaded just above");
                    emit(Event::ListenStarted { chunk });
                    let total: f64 = prepared.windows.iter().map(Window::seconds).sum();
                    let mut done = 0.0;
                    for window in &prepared.windows {
                        let mut fresh = listener.listen(
                            window,
                            &prepared.audio,
                            &prepared.speech,
                            prompt,
                            stop,
                        )?;
                        for h in &mut fresh {
                            h.start += span.start;
                            h.end += span.start;
                        }
                        done += window.seconds();
                        emit(Event::Listening {
                            chunk,
                            fraction: (done / total) as f32,
                            cues: clean(&fresh, keep_sounds),
                        });
                        lines.extend(fresh);
                        usage();
                    }
                }
                let heard = HeardChunk { speech, lines };
                cache.save_heard(span, request.model, prompt, &heard);
                heard
            }
        };
        let cues = clean(&heard.lines, keep_sounds);
        emit(Event::Listened {
            chunk,
            cues: cues.clone(),
            seconds: begun.elapsed().as_secs_f64(),
            cached,
        });
        if text.send((chunk, cues)).is_err() {
            return Err(UserError::cancelled());
        }
    }
    Ok(())
}

fn translate_chunks(
    request: &JobRequest,
    key: &str,
    cache: &Cache,
    chunks: Receiver<(usize, Vec<Cue>)>,
    stop: &Stop,
    emit: &Emit,
    cost: &Mutex<f64>,
) -> Result<Vec<Cue>, UserError> {
    let choice = request.settings.translator;
    let notice = |text: String| emit(Event::Notice(text));
    let mut translator = Translator::new(key.into(), choice, &request.notes, stop, &notice);
    let mut all = vec![];
    for (chunk, mut cues) in chunks {
        let begun = Instant::now();
        let ja: Vec<&str> = cues.iter().map(|c| c.ja.as_str()).collect();
        let mut cached = true;
        let english = if cues.is_empty() {
            vec![]
        } else if let Some(english) = cache.english(&ja, choice, &request.notes) {
            for (ja, en) in ja.iter().zip(&english) {
                translator.remember(ja, en);
            }
            emit(Event::Translating { chunk, first: 0, lines: english.clone() });
            english
        } else {
            cached = false;
            emit(Event::TranslateStarted { chunk });
            let left_out = translator.untranslated;
            let english = translator.translate(&cues, |t, first, lines| {
                *cost.lock().unwrap_or_else(|e| e.into_inner()) = t.cost_usd;
                emit(Event::Translating { chunk, first, lines: lines.to_vec() });
            })?;
            // Lines that didn't work out deserve another try next time.
            if translator.untranslated == left_out {
                cache.save_english(&ja, choice, &request.notes, &english);
            }
            english
        };
        for (cue, en) in cues.iter_mut().zip(english) {
            cue.en = Some(en);
        }
        emit(Event::Translated { chunk, seconds: begun.elapsed().as_secs_f64(), cached });
        all.extend(cues);
    }
    if stop.is_set() {
        return Err(UserError::cancelled());
    }
    if translator.untranslated > 0 {
        notice(format!(
            "{} lines couldn't be translated and were left in Japanese.",
            translator.untranslated
        ));
    }
    Ok(all)
}

fn save(
    request: &JobRequest,
    cache: &Cache,
    cues: &[Cue],
    emit: &Emit,
) -> Result<Vec<PathBuf>, UserError> {
    let mut wanted = vec![("en", Language::English)];
    if request.settings.save_japanese {
        wanted.push(("ja", Language::Japanese));
    }
    let mut files = vec![];
    for (code, language) in wanted {
        let text = srt::to_srt(&srt::arrange(cues, language));
        let beside = free_name(&request.input, code, cache);
        let path = match srt::write(&beside, &text) {
            Ok(()) => beside,
            Err(error) => {
                // A network share or disc image is often read-only.
                let fallback = dirs::video_dir()
                    .or_else(dirs::home_dir)
                    .map(|d| d.join("Subly").join(request.input.file_name().unwrap_or_default()))
                    .map(|p| free_name(&p, code, cache));
                match fallback {
                    Some(path)
                        if path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                            && srt::write(&path, &text).is_ok() =>
                    {
                        emit(Event::Notice(format!(
                            "The video's folder is read-only, so the subtitles are in {}.",
                            path.parent().unwrap_or(&path).display()
                        )));
                        path
                    }
                    _ => return Err(UserError::disk("Couldn't save the subtitles.", error)),
                }
            }
        };
        cache.remember_output(&path, &text);
        files.push(path);
    }
    Ok(files)
}

/// `film.mp4` → `film.en.srt`, which video players pick up by themselves. A
/// file with that name that isn't ours is left alone, and a number is added.
fn free_name(video: &Path, code: &str, cache: &Cache) -> PathBuf {
    let stem = video.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    (1..)
        .map(|n| match n {
            1 => video.with_file_name(format!("{stem}.{code}.srt")),
            _ => video.with_file_name(format!("{stem} {n}.{code}.srt")),
        })
        .find(|p| !p.exists() || cache.is_our_output(p))
        .expect("there are endless numbers")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean::Heard;
    use crate::net::test_server::{serve, Reply};
    use serde_json::{json, Value};
    use std::fs;

    fn write_silence(path: &Path, seconds: u32) {
        let size = seconds * 32_000;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + size).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data");
        wav.extend(size.to_le_bytes());
        wav.resize(wav.len() + size as usize, 0);
        fs::write(path, wav).unwrap();
    }

    fn run_job(request: &JobRequest) -> Vec<Event> {
        let (tx, rx) = channel();
        let _handle = start(request.clone(), move |e| {
            let _ = tx.send(e);
        });
        rx.into_iter().collect()
    }

    /// One test, because it sets process-wide environment variables.
    #[test]
    fn whole_jobs_without_a_speech_model() {
        let openai = serve(|request, _| {
            let body: Value = serde_json::from_str(&request.body).unwrap();
            let prompt: Value =
                serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            let lines: Vec<Value> = prompt["translate"]
                .as_array()
                .unwrap()
                .iter()
                .map(
                    |l| json!({ "id": l["id"], "en": format!("EN {}", l["ja"].as_str().unwrap()) }),
                )
                .collect();
            let content = json!({ "lines": lines }).to_string();
            Reply::ok(json!({ "choices": [{ "message": { "content": content } }] }).to_string())
        });
        let no_models = serve(|_, _| Reply::status(404, ""));
        std::env::set_var("OPENAI_API_KEY", "sk-test");
        std::env::set_var("SUBLY_OPENAI_BASE_URL", &openai.url);
        std::env::set_var("SUBLY_MODEL_BASE_URL", &no_models.url);

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("映画.wav");
        write_silence(&input, 300);
        let mut request = JobRequest {
            input: input.clone(),
            model: ModelId::Small,
            notes: String::new(),
            settings: Settings::default(),
        };

        // A silent video needs no model, and says so instead of failing oddly.
        let events = run_job(&request);
        match events.last().unwrap() {
            Event::Failed(e) => assert_eq!(e.kind, ErrorKind::NoSpeech, "{e}"),
            other => panic!("{other:?}"),
        }
        let chunks = events
            .iter()
            .find_map(|e| match e {
                Event::Planned { chunks, .. } => Some(chunks.clone()),
                _ => None,
            })
            .unwrap();
        assert!(chunks.len() > 1);

        // Pretend an earlier run heard every chunk. Only translation is left.
        let cache = Cache::for_video(&input).unwrap();
        for (i, chunk) in chunks.iter().enumerate() {
            let at = chunk.start + 5.0;
            let line = Heard {
                start: at,
                end: at + 2.0,
                text: format!("台詞{i}"),
                confidence: -0.1,
                no_speech: 0.0,
            };
            let heard = HeardChunk { speech: vec![Span::new(at, at + 2.0)], lines: vec![line] };
            cache.save_heard(*chunk, ModelId::Small, None, &heard);
        }
        let events = run_job(&request);
        let srt = dir.path().join("映画.en.srt");
        match events.last().unwrap() {
            Event::Finished { files, lines, .. } => {
                assert_eq!(files, std::slice::from_ref(&srt));
                assert_eq!(*lines, chunks.len());
            }
            other => panic!("{other:?}"),
        }
        let text = fs::read_to_string(&srt).unwrap();
        assert!(text.starts_with("1\n00:00:05,000 --> 00:00:07,000\nEN 台詞0\n"), "{text}");
        assert_eq!(openai.requests().len(), chunks.len());

        // Doing it again replaces our file and asks OpenAI nothing.
        request.settings.save_japanese = true;
        run_job(&request);
        assert_eq!(openai.requests().len(), chunks.len());
        assert!(dir.path().join("映画.ja.srt").exists());
        assert!(!dir.path().join("映画 2.en.srt").exists());

        // Once someone has edited the file, it is theirs.
        fs::write(&srt, "my own version").unwrap();
        run_job(&request);
        assert_eq!(fs::read_to_string(&srt).unwrap(), "my own version");
        assert!(dir.path().join("映画 2.en.srt").exists());

        // Pausing ends the job with Paused, whatever it was doing.
        let (tx, rx) = channel();
        request.settings.chunk_length = crate::settings::ChunkLength::Minutes(1);
        let handle = start(request, move |e| {
            let _ = tx.send(e);
        });
        handle.pause();
        assert_eq!(rx.into_iter().last().unwrap(), Event::Paused);
    }
}
