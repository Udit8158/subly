//! Folds the engine's events into one picture of a job.
//!
//! The UI draws from [`JobState`] only, never from raw events, so what is on
//! screen can be unit-tested without a window.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::event::{Cue, Event, Span, UserError};

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// In the queue.
    Waiting,
    /// Opening the file and reading through its audio.
    Reading,
    /// Fetching or loading the speech model, nothing else can happen yet.
    PreparingModel,
    /// Listening and translating.
    Working,
    Saving,
    Finished,
    Paused,
    Failed(UserError),
}

impl Phase {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Reading | Self::PreparingModel | Self::Working | Self::Saving)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkStage {
    Waiting,
    /// Being listened to.
    Listening,
    /// Heard; its lines are queued for translation.
    Heard,
    Translating,
    Done,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChunkState {
    pub span: Span,
    pub stage: ChunkStage,
    /// Where someone is talking. `None` until voice detection has run.
    pub speech: Option<Vec<Span>>,
    /// 0–1.
    pub listened: f32,
    /// 0–1.
    pub translated: f32,
    pub cues: Vec<Cue>,
    pub listen_seconds: Option<f64>,
    pub translate_seconds: Option<f64>,
    /// Reused from an earlier run.
    pub cached: bool,
}

impl ChunkState {
    fn new(span: Span) -> Self {
        Self {
            span,
            stage: ChunkStage::Waiting,
            speech: None,
            listened: 0.0,
            translated: 0.0,
            cues: vec![],
            listen_seconds: None,
            translate_seconds: None,
            cached: false,
        }
    }

    pub fn is_silent(&self) -> bool {
        self.speech.as_ref().is_some_and(|s| s.is_empty())
    }

    pub fn speech_seconds(&self) -> f64 {
        self.speech.iter().flatten().map(Span::seconds).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Read,
    Split,
    Listen,
    Translate,
    Save,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Active,
    Done,
}

/// One of the five steps every video goes through.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub kind: StepKind,
    pub status: StepStatus,
    /// 0–1.
    pub fraction: f32,
    /// Short live detail, such as "7 of 12 chunks".
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    /// Seconds since the job started.
    pub at: f64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelDownload {
    pub done: u64,
    pub total: u64,
    pub bytes_per_second: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobState {
    pub input: PathBuf,
    pub phase: Phase,
    pub duration: f64,
    /// Which audio track is used, such as "Japanese · AAC".
    pub audio: String,
    pub scanned: f32,
    pub waveform: Vec<f32>,
    pub chunks: Vec<ChunkState>,
    pub download: Option<ModelDownload>,
    /// What Whisper runs on, such as "Apple M1 GPU".
    pub device: Option<String>,
    pub memory_mb: u32,
    pub cost_usd: f64,
    pub notice: Option<String>,
    pub files: Vec<PathBuf>,
    /// Total working time of a finished job.
    pub seconds: Option<f64>,
    pub log: Vec<LogLine>,
    started: Option<Instant>,
    /// When the first chunk that isn't cached began.
    working_since: Option<Instant>,
}

impl JobState {
    pub fn new(input: PathBuf) -> Self {
        Self {
            input,
            phase: Phase::Waiting,
            duration: 0.0,
            audio: String::new(),
            scanned: 0.0,
            waveform: vec![],
            chunks: vec![],
            download: None,
            device: None,
            memory_mb: 0,
            cost_usd: 0.0,
            notice: None,
            files: vec![],
            seconds: None,
            log: vec![],
            started: None,
            working_since: None,
        }
    }

    pub fn file_name(&self) -> String {
        self.input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Mark the job as started. Clears whatever an earlier attempt left.
    pub fn begin(&mut self, now: Instant) {
        *self = Self::new(std::mem::take(&mut self.input));
        self.phase = Phase::Reading;
        self.started = Some(now);
    }

    pub fn apply(&mut self, event: Event, now: Instant) {
        match event {
            Event::Opened { duration, audio } => {
                self.duration = duration;
                self.note(now, format!("Opened the video: {} of audio ({audio})", clock(duration)));
                self.audio = audio;
            }
            Event::Scanning { fraction, waveform } => {
                self.scanned = fraction;
                self.waveform = waveform;
            }
            Event::Planned { chunks, waveform } => {
                self.scanned = 1.0;
                self.waveform = waveform;
                self.note(
                    now,
                    match chunks.len() {
                        1 => "Short enough to do in one piece".into(),
                        n => format!("Split into {n} chunks, each cut at a quiet moment"),
                    },
                );
                self.chunks = chunks.into_iter().map(ChunkState::new).collect();
                // The model may still be on its way.
                self.phase =
                    if self.device.is_some() { Phase::Working } else { Phase::PreparingModel };
            }
            Event::ModelDownload { done, total, bytes_per_second } => {
                if self.download.is_none() {
                    self.note(now, "Downloading the speech model".into());
                }
                self.download = Some(ModelDownload { done, total, bytes_per_second });
            }
            Event::ModelLoading => {
                self.download = None;
                self.note(now, "Loading the speech model".into());
            }
            Event::ModelReady { seconds, device } => {
                self.note(now, format!("Speech model ready on {device} in {seconds:.1} s"));
                self.device = Some(device);
                if self.phase == Phase::PreparingModel {
                    self.phase = Phase::Working;
                }
            }
            Event::SpeechFound { chunk, speech } => {
                let Some(c) = self.chunks.get_mut(chunk) else { return };
                let (talking, total) =
                    (speech.iter().map(Span::seconds).sum::<f64>(), c.span.seconds());
                c.speech = Some(speech);
                self.note(
                    now,
                    if talking == 0.0 {
                        format!("Chunk {}: nobody talking, skipped", chunk + 1)
                    } else {
                        format!(
                            "Chunk {}: {} of talking in {}",
                            chunk + 1,
                            clock(talking),
                            clock(total)
                        )
                    },
                );
            }
            Event::ListenStarted { chunk } => {
                self.phase = Phase::Working;
                self.working_since.get_or_insert(now);
                if let Some(c) = self.chunks.get_mut(chunk) {
                    c.stage = ChunkStage::Listening;
                }
            }
            Event::Listening { chunk, fraction, cues } => {
                if let Some(c) = self.chunks.get_mut(chunk) {
                    c.listened = fraction.clamp(0.0, 1.0);
                    c.cues.extend(cues);
                }
            }
            Event::Listened { chunk, cues, seconds, cached } => {
                let Some(c) = self.chunks.get_mut(chunk) else { return };
                let lines = cues.len();
                let speed = c.span.seconds() / seconds.max(0.01);
                c.stage = ChunkStage::Heard;
                c.listened = 1.0;
                c.cues = cues;
                c.cached = cached;
                c.listen_seconds = Some(seconds);
                self.phase = Phase::Working;
                self.note(
                    now,
                    if cached {
                        format!("Chunk {}: reused {lines} lines from last time", chunk + 1)
                    } else {
                        format!("Chunk {}: heard {lines} lines in {seconds:.0} s ({speed:.1}× real time)", chunk + 1)
                    },
                );
            }
            Event::TranslateStarted { chunk } => {
                if let Some(c) = self.chunks.get_mut(chunk) {
                    c.stage = ChunkStage::Translating;
                }
            }
            Event::Translating { chunk, first, lines } => {
                if let Some(c) = self.chunks.get_mut(chunk) {
                    for (cue, en) in c.cues.iter_mut().skip(first).zip(lines) {
                        cue.en = Some(en);
                    }
                    let done = c.cues.iter().filter(|cue| cue.en.is_some()).count();
                    c.translated = done as f32 / c.cues.len().max(1) as f32;
                }
            }
            Event::Translated { chunk, seconds, cached } => {
                let Some(c) = self.chunks.get_mut(chunk) else { return };
                c.stage = ChunkStage::Done;
                c.translated = 1.0;
                c.translate_seconds = Some(seconds);
                let lines = c.cues.len();
                if !cached && lines > 0 {
                    self.note(
                        now,
                        format!("Chunk {}: translated {lines} lines in {seconds:.0} s", chunk + 1),
                    );
                }
            }
            Event::Usage { memory_mb, cost_usd } => {
                self.memory_mb = memory_mb;
                self.cost_usd = cost_usd;
            }
            Event::Notice(text) => {
                self.note(now, text.clone());
                self.notice = Some(text);
            }
            Event::Saving => self.phase = Phase::Saving,
            Event::Finished { files, lines, seconds } => {
                self.phase = Phase::Finished;
                self.seconds = Some(seconds);
                self.notice = None;
                self.note(now, format!("Saved {lines} subtitle lines"));
                self.files = files;
            }
            Event::Paused => {
                self.phase = Phase::Paused;
                self.notice = None;
                self.settle();
                self.note(now, "Paused. Finished chunks are kept.".into());
            }
            Event::Failed(error) => {
                self.note(now, format!("Stopped: {error}"));
                self.notice = None;
                self.settle();
                self.phase = Phase::Failed(error);
            }
        }
    }

    /// Work that was cut short starts over next time, so don't show it as
    /// still running.
    fn settle(&mut self) {
        for c in &mut self.chunks {
            match c.stage {
                ChunkStage::Listening => {
                    c.stage = ChunkStage::Waiting;
                    c.listened = 0.0;
                    c.cues.clear();
                }
                ChunkStage::Translating => c.stage = ChunkStage::Heard,
                _ => {}
            }
        }
    }

    fn note(&mut self, now: Instant, text: String) {
        let at = self.elapsed(now).as_secs_f64();
        self.log.push(LogLine { at, text });
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        match (self.seconds, self.started) {
            (Some(s), _) => Duration::from_secs_f64(s.max(0.0)),
            (None, Some(t)) => now.saturating_duration_since(t),
            _ => Duration::ZERO,
        }
    }

    /// 0–1 over the whole job. Listening is nearly all of the work.
    pub fn progress(&self) -> f32 {
        match self.phase {
            Phase::Waiting => 0.0,
            Phase::Finished => 1.0,
            _ => {
                (0.04 * self.scanned + 0.80 * self.listened() + 0.15 * self.translated()).min(0.99)
            }
        }
    }

    fn weighted(&self, f: impl Fn(&ChunkState) -> f32) -> f32 {
        let total: f64 = self.chunks.iter().map(|c| c.span.seconds()).sum();
        if total <= 0.0 {
            return 0.0;
        }
        let done: f64 = self.chunks.iter().map(|c| f(c) as f64 * c.span.seconds()).sum();
        (done / total) as f32
    }

    pub fn listened(&self) -> f32 {
        self.weighted(|c| c.listened)
    }

    pub fn translated(&self) -> f32 {
        self.weighted(|c| c.translated)
    }

    /// Seconds of video handled per second of work, once there is enough to
    /// judge by. Chunks reused from the cache don't count.
    pub fn speed(&self, now: Instant) -> Option<f64> {
        let working = now.saturating_duration_since(self.working_since?).as_secs_f64();
        let heard: f64 = self
            .chunks
            .iter()
            .filter(|c| !c.cached)
            .map(|c| c.listened as f64 * c.span.seconds())
            .sum();
        (working > 3.0 && heard > 20.0).then(|| heard / working)
    }

    pub fn eta(&self, now: Instant) -> Option<Duration> {
        if self.phase != Phase::Working {
            return None;
        }
        let left: f64 =
            self.chunks.iter().map(|c| (1.0 - c.listened as f64) * c.span.seconds()).sum();
        // Translation runs alongside, and only its tail adds time at the end.
        Some(Duration::from_secs_f64(left / self.speed(now)? + 5.0))
    }

    pub fn chunks_done(&self) -> usize {
        self.chunks.iter().filter(|c| c.stage == ChunkStage::Done).count()
    }

    pub fn line_count(&self) -> usize {
        self.chunks.iter().map(|c| c.cues.len()).sum()
    }

    /// The chunk to show by default: whatever is being listened to, else
    /// whatever is being translated, else the last finished one.
    pub fn current_chunk(&self) -> Option<usize> {
        let at = |stage| self.chunks.iter().position(|c| c.stage == stage);
        at(ChunkStage::Listening)
            .or_else(|| at(ChunkStage::Translating))
            .or_else(|| at(ChunkStage::Heard))
            .or_else(|| self.chunks.iter().rposition(|c| c.stage == ChunkStage::Done))
            .or(if self.chunks.is_empty() { None } else { Some(0) })
    }

    pub fn steps(&self) -> [Step; 5] {
        use StepKind::*;
        let n = self.chunks.len();
        let finished = self.phase == Phase::Finished;
        let planned = n > 0;
        let active = self.phase.is_active();
        let heard = self.chunks.iter().filter(|c| c.listened >= 1.0).count();
        let translated = self.chunks_done();

        let status = |done: bool, started: bool| match (done, started && active) {
            (true, _) => StepStatus::Done,
            (false, true) => StepStatus::Active,
            _ => StepStatus::Pending,
        };
        let of = |done: usize| match n {
            0 => String::new(),
            1 => "1 chunk".into(),
            _ => format!("{done} of {n} chunks"),
        };
        let translating = self
            .chunks
            .iter()
            .any(|c| matches!(c.stage, ChunkStage::Translating | ChunkStage::Done));

        [
            Step {
                kind: Read,
                status: status(planned, true),
                fraction: self.scanned,
                detail: if self.duration > 0.0 { clock(self.duration) } else { String::new() },
            },
            Step {
                kind: Split,
                status: status(planned, self.scanned >= 1.0),
                fraction: if planned { 1.0 } else { 0.0 },
                detail: match n {
                    0 => String::new(),
                    1 => "1 chunk".into(),
                    _ => format!("{n} chunks"),
                },
            },
            Step {
                kind: Listen,
                status: status(planned && heard == n, planned),
                fraction: self.listened(),
                detail: of(heard),
            },
            Step {
                kind: Translate,
                status: status(planned && translated == n, translating),
                fraction: self.translated(),
                detail: of(translated),
            },
            Step {
                kind: Save,
                status: status(finished, self.phase == Phase::Saving),
                fraction: if finished { 1.0 } else { 0.0 },
                detail: String::new(),
            },
        ]
    }
}

/// `75.0` → "1:15", `3675.0` → "1:01:15".
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// "2 h 5 min", "3 min", "40 s".
pub fn human_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", (s as f64 / 60.0).round()),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: f64, ja: &str) -> Cue {
        Cue { start, end: start + 1.0, ja: ja.into(), en: None }
    }

    fn planned() -> (JobState, Instant) {
        let t = Instant::now();
        let mut job = JobState::new("/v/a.mp4".into());
        job.begin(t);
        job.apply(Event::Opened { duration: 200.0, audio: "AAC".into() }, t);
        job.apply(
            Event::Planned {
                chunks: vec![Span::new(0.0, 100.0), Span::new(100.0, 200.0)],
                waveform: vec![0.5; 10],
            },
            t,
        );
        (job, t)
    }

    #[test]
    fn a_chunk_moves_through_every_stage() {
        let (mut job, t) = planned();
        assert_eq!(job.phase, Phase::PreparingModel);
        job.apply(Event::ModelReady { seconds: 1.0, device: "GPU".into() }, t);
        assert_eq!(job.phase, Phase::Working);

        job.apply(Event::ListenStarted { chunk: 0 }, t);
        job.apply(Event::Listening { chunk: 0, fraction: 0.5, cues: vec![cue(1.0, "あ")] }, t);
        assert_eq!(job.chunks[0].stage, ChunkStage::Listening);
        assert_eq!(job.chunks[0].cues.len(), 1);

        // The final list replaces the provisional one instead of adding to it.
        let final_cues = vec![cue(1.0, "あの"), cue(3.0, "はい")];
        job.apply(Event::Listened { chunk: 0, cues: final_cues, seconds: 10.0, cached: false }, t);
        assert_eq!(job.chunks[0].cues.len(), 2);
        assert_eq!(job.listened(), 0.5);

        job.apply(Event::TranslateStarted { chunk: 0 }, t);
        job.apply(Event::Translating { chunk: 0, first: 1, lines: vec!["Yes.".into()] }, t);
        assert_eq!(job.chunks[0].cues[1].en.as_deref(), Some("Yes."));
        assert_eq!(job.chunks[0].translated, 0.5);
        job.apply(Event::Translated { chunk: 0, seconds: 2.0, cached: false }, t);
        assert_eq!(job.chunks_done(), 1);
        assert_eq!(job.steps()[2].detail, "1 of 2 chunks");
    }

    #[test]
    fn pausing_drops_half_heard_lines_but_keeps_finished_ones() {
        let (mut job, t) = planned();
        job.apply(
            Event::Listened {
                chunk: 0, cues: vec![cue(1.0, "はい")], seconds: 5.0, cached: false
            },
            t,
        );
        job.apply(Event::ListenStarted { chunk: 1 }, t);
        job.apply(Event::Listening { chunk: 1, fraction: 0.4, cues: vec![cue(101.0, "え")] }, t);
        job.apply(Event::Paused, t);
        assert_eq!(job.chunks[0].cues.len(), 1);
        assert_eq!(job.chunks[1].stage, ChunkStage::Waiting);
        assert!(job.chunks[1].cues.is_empty());
        assert!(job.steps().iter().all(|s| s.status != StepStatus::Active));
    }

    #[test]
    fn time_left_ignores_chunks_reused_from_the_cache() {
        let (mut job, t) = planned();
        job.apply(Event::ModelReady { seconds: 1.0, device: "GPU".into() }, t);
        job.apply(Event::Listened { chunk: 0, cues: vec![], seconds: 0.0, cached: true }, t);
        assert_eq!(job.eta(t + Duration::from_secs(60)), None);
        job.apply(Event::ListenStarted { chunk: 1 }, t);
        job.apply(Event::Listening { chunk: 1, fraction: 0.5, cues: vec![] }, t);
        // 50 s of video in 10 s = 5×, and 50 s are left: 10 s, plus the tail.
        let eta = job.eta(t + Duration::from_secs(10)).unwrap().as_secs_f64();
        assert!((eta - 15.0).abs() < 0.1, "{eta}");
    }

    #[test]
    fn progress_never_shows_100_percent_early() {
        let (mut job, t) = planned();
        for chunk in 0..2 {
            job.apply(Event::Listened { chunk, cues: vec![], seconds: 1.0, cached: false }, t);
            job.apply(Event::Translated { chunk, seconds: 1.0, cached: false }, t);
        }
        assert!(job.progress() < 1.0);
        job.apply(Event::Finished { files: vec![], lines: 0, seconds: 3.0 }, t);
        assert_eq!(job.progress(), 1.0);
    }

    #[test]
    fn clocks_read_naturally() {
        assert_eq!(clock(75.4), "1:15");
        assert_eq!(clock(3675.0), "1:01:15");
        assert_eq!(human_duration(Duration::from_secs(7500)), "2 h 5 min");
    }
}
