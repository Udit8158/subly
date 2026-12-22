//! Finding where people talk, and packing just those parts for Whisper.
//!
//! Whisper always works on 30 seconds at a time, however little is said in
//! them, and it invents text when it is given silence. So the silence is cut
//! out: stretches of speech are laid next to each other in windows of up to 28
//! seconds, and the times are mapped back afterwards. Less to process, and
//! nothing to make things up over.

use std::fs;

use whisper_rs::{WhisperVadContext, WhisperVadContextParams, WhisperVadParams};

use crate::audio::SAMPLE_RATE;
use crate::event::{Span, UserError};
use crate::paths;

/// Silero VAD v5.1.2 (MIT licence), small enough to live inside the app.
static MODEL: &[u8] = include_bytes!("../assets/silero-vad.bin");

/// Room kept around speech, so soft beginnings and endings aren't clipped.
const PAD: f64 = 0.25;
/// Pauses shorter than this stay as they are.
const KEEP_PAUSE: f64 = 0.8;
/// Whisper hears 30 s at a time. A little less leaves it room to finish.
const WINDOW: f64 = 28.0;

pub struct VoiceDetector {
    context: WhisperVadContext,
}

impl VoiceDetector {
    pub fn new() -> Result<Self, UserError> {
        // whisper.cpp prints pages of detail to stderr otherwise.
        whisper_rs::install_logging_hooks();
        // whisper.cpp can only read this model from a file.
        let path = paths::data_dir().join("voice-detector-5.1.2.bin");
        if fs::metadata(&path).map_or(true, |m| m.len() != MODEL.len() as u64) {
            fs::create_dir_all(paths::data_dir())
                .and_then(|()| fs::write(&path, MODEL))
                .map_err(|e| UserError::disk("Couldn't set up voice detection.", e))?;
        }
        let mut params = WhisperVadContextParams::new();
        // The model is tiny: handing it to the GPU costs more than it saves,
        // and the GPU has better things to do.
        params.set_use_gpu(false);
        params.set_n_threads(1);
        let context = WhisperVadContext::new(&path.to_string_lossy(), params)
            .map_err(|e| UserError::internal(format!("voice detector: {e}")))?;
        Ok(Self { context })
    }

    /// Where someone is talking, in seconds from the start of `audio`.
    pub fn detect(&mut self, audio: &[f32]) -> Result<Vec<Span>, UserError> {
        if audio.is_empty() {
            return Ok(vec![]);
        }
        let mut params = WhisperVadParams::new();
        // On the sensitive side. Extra sound is caught by the later clean-up,
        // but a missed line is gone for good.
        params.set_threshold(0.35);
        params.set_min_speech_duration(120);
        params.set_min_silence_duration(300);
        params.set_speech_pad(60);
        let segments = self
            .context
            .segments_from_samples(params, audio)
            .map_err(|e| UserError::internal(format!("voice detection: {e}")))?;
        let length = audio.len() as f64 / SAMPLE_RATE as f64;
        Ok(segments
            .map(|s| {
                Span::new((s.start as f64 / 100.0).max(0.0), (s.end as f64 / 100.0).min(length))
            })
            .filter(|s| s.seconds() > 0.0)
            .collect())
    }
}

/// A run of original audio inside a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    /// Position in the chunk, in seconds.
    pub source: Span,
    /// Where it starts in the window, in seconds.
    pub at: f64,
}

/// Up to 28 seconds of speech, ready for Whisper.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub pieces: Vec<Piece>,
}

impl Window {
    pub fn seconds(&self) -> f64 {
        self.pieces.last().map_or(0.0, |p| p.at + p.source.seconds())
    }

    /// Cut the window's audio out of its chunk.
    pub fn audio(&self, chunk: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity((self.seconds() * SAMPLE_RATE as f64) as usize + 1);
        for p in &self.pieces {
            let from = ((p.source.start * SAMPLE_RATE as f64) as usize).min(chunk.len());
            let to = ((p.source.end * SAMPLE_RATE as f64) as usize).clamp(from, chunk.len());
            out.extend_from_slice(&chunk[from..to]);
        }
        out
    }

    /// Which piece a moment in the window falls in.
    pub fn piece_at(&self, t: f64) -> usize {
        self.pieces.iter().rposition(|p| t >= p.at).unwrap_or(0)
    }

    /// Window time → chunk time, staying inside the given piece.
    pub fn to_source(&self, piece: usize, t: f64) -> f64 {
        let p = &self.pieces[piece];
        (p.source.start + t - p.at).clamp(p.source.start, p.source.end)
    }

    /// What is left of the window from `t` on, if it is worth another look.
    pub fn rest_from(&self, t: f64) -> Option<Window> {
        let mut pieces = vec![];
        let mut at = 0.0;
        for p in &self.pieces {
            let start = p.source.start + (t - p.at).max(0.0);
            if start < p.source.end {
                pieces.push(Piece { source: Span::new(start, p.source.end), at });
                at += p.source.end - start;
            }
        }
        (at > 0.3).then_some(Window { pieces })
    }
}

/// Turn quiet passages up to the low end of ordinary speech.
///
/// Both models judge a sound against the louder ones around it, so somebody
/// whispering after an argument would be missed. The volume changes slowly and
/// only ever goes up, and speech at a normal level stays exactly as it was.
pub fn even_out(audio: &mut [f32]) {
    const BLOCK: usize = SAMPLE_RATE / 4;
    /// Blocks looked at on either side, so a pause between words isn't pumped up.
    const AROUND: usize = 3;
    const TARGET: f32 = 0.035; // about -29 dB
    const MOST: f32 = 18.0; // about 25 dB

    let blocks: Vec<(f32, f32)> = audio
        .chunks(BLOCK)
        .map(|b| {
            let power = b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32;
            (power.sqrt(), b.iter().fold(0.0f32, |p, s| p.max(s.abs())))
        })
        .collect();
    let gains: Vec<f32> = (0..blocks.len())
        .map(|i| {
            let near = &blocks[i.saturating_sub(AROUND)..(i + AROUND + 1).min(blocks.len())];
            let level = near.iter().fold(1e-6f32, |m, b| m.max(b.0));
            let peak = near.iter().fold(1e-6f32, |m, b| m.max(b.1));
            (TARGET / level).min(0.99 / peak).clamp(1.0, MOST)
        })
        .collect();
    for (i, sample) in audio.iter_mut().enumerate() {
        // Glide from the middle of one block to the middle of the next.
        let at = (i as f32 / BLOCK as f32 - 0.5).max(0.0);
        let (block, part) = (at as usize, at.fract());
        let next = gains[(block + 1).min(gains.len() - 1)];
        *sample *= gains[block] * (1.0 - part) + next * part;
    }
}

/// Group speech into windows. `audio` is the chunk the spans refer to.
pub fn pack(speech: &[Span], audio: &[f32]) -> Vec<Window> {
    let length = audio.len() as f64 / SAMPLE_RATE as f64;

    // Pad, and join what is only a short pause apart.
    let mut runs: Vec<Span> = vec![];
    for s in speech {
        let padded = Span::new((s.start - PAD).max(0.0), (s.end + PAD).min(length));
        match runs.last_mut() {
            Some(last) if padded.start - last.end < KEEP_PAUSE - 2.0 * PAD => {
                last.end = last.end.max(padded.end);
            }
            _ => runs.push(padded),
        }
    }

    // Break up anything that is too long for one window at its quietest spot.
    let mut pieces: Vec<Span> = vec![];
    for run in runs {
        let mut rest = run;
        while rest.seconds() > WINDOW {
            let cut = quietest(audio, rest.start + WINDOW * 0.6, rest.start + WINDOW);
            pieces.push(Span::new(rest.start, cut));
            rest.start = cut;
        }
        pieces.push(rest);
    }

    let mut windows: Vec<Window> = vec![];
    for source in pieces {
        match windows.last_mut() {
            Some(w) if w.seconds() + source.seconds() <= WINDOW => {
                let at = w.seconds();
                w.pieces.push(Piece { source, at });
            }
            _ => windows.push(Window { pieces: vec![Piece { source, at: 0.0 }] }),
        }
    }
    windows
}

/// The middle of the quietest 0.2 s between two times.
fn quietest(audio: &[f32], from: f64, to: f64) -> f64 {
    let step = SAMPLE_RATE / 50;
    let half = SAMPLE_RATE / 10;
    let at = |t: f64| (t * SAMPLE_RATE as f64) as usize;
    (at(from)..at(to))
        .step_by(step)
        .min_by(|a, b| {
            let energy = |i: usize| {
                let window =
                    &audio[i.saturating_sub(half).min(audio.len())..(i + half).min(audio.len())];
                window.iter().map(|s| s * s).sum::<f32>()
            };
            energy(*a).total_cmp(&energy(*b))
        })
        .map_or(to, |i| i as f64 / SAMPLE_RATE as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence(seconds: f64) -> Vec<f32> {
        vec![0.0; (seconds * SAMPLE_RATE as f64) as usize]
    }

    #[test]
    fn long_silences_are_left_out() {
        let audio = silence(300.0);
        let speech = [Span::new(10.0, 14.0), Span::new(100.0, 105.0), Span::new(250.0, 253.0)];
        let windows = pack(&speech, &audio);
        assert_eq!(windows.len(), 1, "12 s of speech fits one window");
        assert!((windows[0].seconds() - 13.5).abs() < 1e-6);
        assert_eq!(windows[0].audio(&audio).len(), (13.5 * SAMPLE_RATE as f64) as usize);
    }

    #[test]
    fn times_map_back_to_where_they_were_said() {
        let speech = [Span::new(10.0, 14.0), Span::new(100.0, 105.0)];
        let w = &pack(&speech, &silence(300.0))[0];
        let source = |t| w.to_source(w.piece_at(t), t);
        assert!((source(0.25) - 10.0).abs() < 1e-6);
        // The first piece is 4.5 s long, so 4.75 s is 0.25 s into the second.
        assert!((source(4.75) - 100.0).abs() < 1e-6);
        // Past the end stays inside the last piece.
        assert!((source(99.0) - 105.25).abs() < 1e-6);
    }

    #[test]
    fn short_pauses_stay_natural() {
        let speech = [Span::new(1.0, 3.0), Span::new(3.6, 6.0)];
        let windows = pack(&speech, &silence(10.0));
        assert_eq!(windows[0].pieces.len(), 1);
        assert_eq!(windows[0].pieces[0].source, Span::new(0.75, 6.25));
    }

    #[test]
    fn nothing_is_longer_than_a_window_and_nothing_is_lost() {
        // Loud throughout, with a quiet dip at 25 s.
        let mut audio = vec![0.5; 100 * SAMPLE_RATE];
        audio[25 * SAMPLE_RATE - 1600..25 * SAMPLE_RATE + 1600].fill(0.0);
        let windows = pack(&[Span::new(0.0, 100.0)], &audio);
        assert!(windows.iter().all(|w| w.seconds() <= WINDOW + 1e-6));
        assert!((windows[0].seconds() - 25.0).abs() < 0.1);
        let total: f64 = windows.iter().map(Window::seconds).sum();
        assert!((total - 100.0).abs() < 1e-6);
    }

    #[test]
    fn the_unheard_rest_of_a_window_keeps_its_times() {
        let speech = [Span::new(10.0, 14.0), Span::new(100.0, 105.0)];
        let w = &pack(&speech, &silence(300.0))[0];
        let rest = w.rest_from(6.0).unwrap();
        assert_eq!(rest.pieces.len(), 1);
        assert!((rest.to_source(0, 0.0) - w.to_source(1, 6.0)).abs() < 1e-6);
        assert!((rest.seconds() - (w.seconds() - 6.0)).abs() < 1e-6);
        assert!(w.rest_from(w.seconds() - 0.1).is_none());
    }

    #[test]
    fn quiet_passages_come_up_and_loud_ones_stay() {
        let tone = |level: f32| {
            (0..4 * SAMPLE_RATE).map(move |i| (i as f32 * 0.1).sin() * level * 2f32.sqrt())
        };
        let mut audio: Vec<f32> = tone(0.2).chain(tone(0.01)).collect();
        let before = audio.clone();
        even_out(&mut audio);
        let level = |a: &[f32]| (a.iter().map(|s| s * s).sum::<f32>() / a.len() as f32).sqrt();
        assert_eq!(audio[..3 * SAMPLE_RATE], before[..3 * SAMPLE_RATE]);
        assert!((level(&audio[6 * SAMPLE_RATE..]) - 0.035).abs() < 0.002);
        assert!(audio.iter().all(|s| s.abs() <= 1.0));
        even_out(&mut []);
        even_out(&mut [0.0; 10]);
    }

    #[test]
    fn the_embedded_model_loads_and_ignores_silence_and_noise() {
        let mut detector = VoiceDetector::new().unwrap();
        assert!(detector.detect(&silence(5.0)).unwrap().is_empty());
        let hum: Vec<f32> = (0..5 * SAMPLE_RATE).map(|i| (i as f32 * 0.02).sin() * 0.3).collect();
        assert!(detector.detect(&hum).unwrap().is_empty());
    }
}
