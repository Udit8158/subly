//! A scripted job that needs no model, key or video.
//!
//! `SUBLY_DEMO=1` makes the app use this, for working on the UI and for
//! taking screenshots. `SUBLY_DEMO_SPEED` scales how fast it plays.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::event::{Cue, Event, Span};

pub fn enabled() -> bool {
    std::env::var_os("SUBLY_DEMO").is_some()
}

const LINES: [(&str, &str); 14] = [
    ("お待たせしました。", "Sorry to keep you waiting."),
    ("いや、僕も今来たところ。", "No, I just got here myself."),
    ("この店、昔と全然変わってないね。", "This place hasn't changed at all, has it?"),
    ("メニューまで同じだよ。", "Even the menu's the same."),
    ("覚えてる？初めて来た日のこと。", "Do you remember the first day we came here?"),
    ("雨がすごくて、二人ともびしょ濡れだった。", "It was pouring. We were both soaked."),
    ("店長さんがタオル貸してくれたよね。", "The owner lent us towels, didn't he?"),
    ("そうそう。あの時のコーヒー、おいしかったな。", "That's right. That coffee was so good."),
    ("実はね、話したいことがあるんだ。", "Actually, there's something I want to tell you."),
    ("なに？急に改まって。", "What is it? You're so serious all of a sudden."),
    ("来月、京都に引っ越すことになった。", "I'm moving to Kyoto next month."),
    ("え、来月？", "Wait, next month?"),
    ("ずっと言えなくて、ごめん。", "I'm sorry. I couldn't bring myself to say it."),
    ("……そっか。じゃあ、今日はゆっくりしよう。", "...I see. Then let's take our time today."),
];

/// Deterministic noise, so every screenshot looks the same.
fn noise(i: usize) -> f64 {
    let x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    ((x ^ (x >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 40) as f64 / (1u64 << 24) as f64
}

fn speech_in(chunk: Span, seed: usize) -> Vec<Span> {
    let mut at = chunk.start + 2.0 + 6.0 * noise(seed);
    let mut out = vec![];
    let mut i = seed * 100;
    while at < chunk.end - 6.0 {
        let len = 1.5 + 4.0 * noise(i);
        out.push(Span::new(at, at + len));
        let pause = if noise(i + 1) > 0.88 { 22.0 } else { 0.6 + 3.0 * noise(i + 2) };
        at += len + pause;
        i += 3;
    }
    out
}

fn waveform(duration: f64, speech: &[Vec<Span>]) -> Vec<f32> {
    const N: usize = 1200;
    (0..N)
        .map(|i| {
            let t = (i as f64 + 0.5) / N as f64 * duration;
            let talking = speech.iter().flatten().any(|s| t >= s.start - 0.8 && t <= s.end + 0.8);
            let base = if talking { 0.35 + 0.6 * noise(i) } else { 0.03 + 0.07 * noise(i + 7) };
            base as f32
        })
        .collect()
}

/// Plays the script, calling `emit` for every event. Returns early if
/// `cancel` is set.
pub fn run(input: &std::path::Path, cancel: &AtomicBool, emit: impl Fn(Event)) {
    let speed: f64 =
        std::env::var("SUBLY_DEMO_SPEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let pause = |ms: u64| {
        std::thread::sleep(Duration::from_secs_f64(ms as f64 / 1000.0 / speed));
        cancel.load(Ordering::Relaxed)
    };
    macro_rules! wait {
        ($ms:expr) => {
            if pause($ms) {
                emit(Event::Paused);
                return;
            }
        };
    }

    let cuts = [
        0.0, 292.0, 611.0, 897.0, 1204.0, 1488.0, 1811.0, 2093.0, 2402.0, 2716.0, 2988.0, 3310.0,
        3527.0,
    ];
    let duration = *cuts.last().unwrap();
    let chunks: Vec<Span> = cuts.windows(2).map(|w| Span::new(w[0], w[1])).collect();
    let speech: Vec<Vec<Span>> = chunks
        .iter()
        .enumerate()
        .map(|(i, c)| if i == 9 { vec![] } else { speech_in(*c, i + 1) })
        .collect();
    let wave = waveform(duration, &speech);

    wait!(400);
    emit(Event::Opened { duration, audio: "Japanese · AAC".into() });
    emit(Event::ModelLoading);
    for step in 1..=20 {
        wait!(90);
        let read = wave.len() * step / 20;
        let partial =
            wave.iter().enumerate().map(|(i, v)| if i < read { *v } else { 0.0 }).collect();
        emit(Event::Scanning { fraction: step as f32 / 20.0, waveform: partial });
    }
    emit(Event::Planned { chunks: chunks.clone(), waveform: wave });
    wait!(700);
    emit(Event::ModelReady { seconds: 1.8, device: "Apple M2 GPU".into() });

    let mut line = 0;
    let mut cost = 0.0;
    let mut pending: Option<(usize, Vec<Cue>)> = None;
    let translate = |chunk: usize, cues: &[Cue], cost: &mut f64| -> bool {
        emit(Event::TranslateStarted { chunk });
        for (b, batch) in cues.chunks(12).enumerate() {
            if pause(420) {
                return true;
            }
            let lines = batch
                .iter()
                .map(|c| {
                    LINES.iter().find(|l| l.0 == c.ja).map_or(String::new(), |l| l.1.to_string())
                })
                .collect();
            emit(Event::Translating { chunk, first: b * 12, lines });
            *cost += 0.0021;
        }
        emit(Event::Translated { chunk, seconds: 6.0, cached: false });
        false
    };

    for (i, spans) in speech.iter().enumerate() {
        emit(Event::SpeechFound { chunk: i, speech: spans.clone() });
        emit(Event::ListenStarted { chunk: i });
        let mut cues = vec![];
        let windows: Vec<_> = spans.chunks(8).collect();
        for (w, window) in windows.iter().enumerate() {
            wait!(330);
            let fresh: Vec<Cue> = window
                .iter()
                .map(|s| {
                    let (ja, _) = LINES[line % LINES.len()];
                    line += 1;
                    Cue { start: s.start, end: s.end, ja: ja.into(), en: None }
                })
                .collect();
            cues.extend(fresh.clone());
            emit(Event::Listening {
                chunk: i,
                fraction: (w + 1) as f32 / windows.len() as f32,
                cues: fresh,
            });
            emit(Event::Usage { memory_mb: 1640 + (noise(line) * 90.0) as u32, cost_usd: cost });
            if w == windows.len() / 3 {
                if let Some((chunk, earlier)) = pending.take() {
                    if translate(chunk, &earlier, &mut cost) {
                        emit(Event::Paused);
                        return;
                    }
                }
            }
        }
        emit(Event::Listened {
            chunk: i,
            cues: cues.clone(),
            seconds: 34.0 + 9.0 * noise(i),
            cached: false,
        });
        if cues.is_empty() {
            emit(Event::Translated { chunk: i, seconds: 0.0, cached: false });
        } else {
            pending = Some((i, cues));
        }
    }
    if let Some((chunk, cues)) = pending {
        if translate(chunk, &cues, &mut cost) {
            emit(Event::Paused);
            return;
        }
    }
    emit(Event::Usage { memory_mb: 420, cost_usd: cost });
    emit(Event::Saving);
    wait!(300);
    emit(Event::Finished {
        files: vec![input.with_extension("en.srt")],
        lines: line,
        seconds: 452.0,
    });
}
