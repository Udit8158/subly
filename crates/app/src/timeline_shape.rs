//! Geometry of the chunk timeline: which bars go where. No UI here.

use std::fmt::Write;

use subly_core::job::ChunkState;

/// Bars across the whole video. Few enough to stay crisp in a small window.
const BARS: usize = 280;
/// Heights are drawn in a 0–100 box, mirrored around the middle.
const MID: f32 = 50.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChunkShape {
    /// Position and size as a percentage of the video.
    pub left: f64,
    pub width: f64,
    /// Width of the drawing box, in bars.
    pub bars: f64,
    /// SVG path of every bar.
    pub all: String,
    /// Only the bars where someone is talking.
    pub voiced: String,
}

fn bar(path: &mut String, x: f64, height: f32) {
    let h = (height.clamp(0.0, 1.0) * 46.0).max(1.5);
    let _ = write!(path, "M{:.2} {:.1}h.62v{:.1}h-.62z", x + 0.19, MID - h, h * 2.0);
}

/// The loudest moment in each of `n` equal slices.
fn peaks(waveform: &[f32], n: usize) -> Vec<f32> {
    let slice = |i: usize| waveform.len() * i / n;
    (0..n)
        .map(|i| {
            let (from, to) = (slice(i), slice(i + 1).max(slice(i) + 1).min(waveform.len()));
            waveform.get(from..to).unwrap_or(&[]).iter().copied().fold(0.0, f32::max)
        })
        .collect()
}

/// The whole video as a single shape, before it has been split up.
pub fn unsplit(waveform: &[f32]) -> ChunkShape {
    let mut all = String::new();
    for (i, h) in peaks(waveform, BARS).into_iter().enumerate() {
        bar(&mut all, i as f64, h);
    }
    ChunkShape { left: 0.0, width: 100.0, bars: BARS as f64, all, voiced: String::new() }
}

/// Every chunk at its true place and scale.
pub fn split(waveform: &[f32], chunks: &[ChunkState]) -> Vec<ChunkShape> {
    let total = chunks.last().map_or(0.0, |c| c.span.end).max(0.001);
    let heights = peaks(waveform, BARS);
    let bar_seconds = total / BARS as f64;
    chunks
        .iter()
        .map(|c| {
            let start = c.span.start / bar_seconds;
            let mut shape = ChunkShape {
                left: c.span.start / total * 100.0,
                width: c.span.seconds() / total * 100.0,
                bars: (c.span.seconds() / bar_seconds).max(0.01),
                ..Default::default()
            };
            for (i, h) in heights.iter().enumerate() {
                let middle = (i as f64 + 0.5) * bar_seconds;
                if middle < c.span.start || middle >= c.span.end {
                    continue;
                }
                let x = i as f64 - start;
                bar(&mut shape.all, x, *h);
                let (from, to) = (middle - bar_seconds / 2.0, middle + bar_seconds / 2.0);
                if c.speech.iter().flatten().any(|s| s.start < to && s.end > from) {
                    bar(&mut shape.voiced, x, *h);
                }
            }
            shape
        })
        .collect()
}

/// Round clock times to label along the axis, about six to ten of them.
pub fn ticks(duration: f64) -> Vec<f64> {
    const STEPS: [f64; 13] =
        [5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0, 14400.0];
    if duration <= 0.0 {
        return vec![];
    }
    let step = STEPS.into_iter().find(|s| duration / s <= 9.0).unwrap_or(28800.0);
    // Leave room for the total at the right-hand end, even in the smallest
    // window. Times over an hour are wider.
    let room = if duration < 3600.0 { 0.12 } else { 0.17 };
    (0..).map(|i| i as f64 * step).take_while(|t| *t < duration * (1.0 - room)).collect()
}

/// Which chunk numbers fit above the timeline: every one when there is room,
/// else every 5th or 10th.
pub fn numbered(index: usize, count: usize) -> bool {
    let every = match count {
        0..=24 => return true,
        25..=80 => 5,
        _ => 10,
    };
    index == 0 || (index + 1).is_multiple_of(every)
}

#[cfg(test)]
mod tests {
    use super::*;
    use subly_core::event::{Event, Span};
    use subly_core::job::JobState;

    fn chunks(cuts: &[f64], speech: Option<Vec<Span>>) -> Vec<ChunkState> {
        let now = std::time::Instant::now();
        let mut job = JobState::new("/a.mp4".into());
        let spans = cuts.windows(2).map(|w| Span::new(w[0], w[1])).collect();
        job.apply(Event::Planned { chunks: spans, waveform: vec![] }, now);
        if let Some(speech) = speech {
            job.apply(Event::SpeechFound { chunk: 0, speech }, now);
        }
        job.chunks
    }

    #[test]
    fn every_bar_lands_in_exactly_one_chunk() {
        for cuts in [
            vec![0.0, 100.0],
            vec![0.0, 33.3, 71.0, 100.0],
            (0..=50).map(|i| i as f64 * 2.0).collect(),
        ] {
            let shapes = split(&[0.5; 1200], &chunks(&cuts, None));
            let bars: usize = shapes.iter().map(|s| s.all.matches('M').count()).sum();
            assert_eq!(bars, BARS);
            let width: f64 = shapes.iter().map(|s| s.width).sum();
            assert!((width - 100.0).abs() < 1e-6);
        }
    }

    #[test]
    fn talking_is_marked_only_where_it_happens() {
        let shapes =
            split(&[0.5; 1200], &chunks(&[0.0, 100.0, 200.0], Some(vec![Span::new(0.0, 50.0)])));
        let voiced = shapes[0].voiced.matches('M').count();
        assert!((68..=72).contains(&voiced), "{voiced}");
        assert!(shapes[1].voiced.is_empty());
    }

    #[test]
    fn short_and_empty_waveforms_are_fine() {
        assert_eq!(unsplit(&[]).all.matches('M').count(), BARS);
        assert_eq!(unsplit(&[1.0, 0.0, 1.0]).all.matches('M').count(), BARS);
    }

    #[test]
    fn the_axis_stays_uncrowded() {
        for minutes in [0.2, 1.0, 7.0, 25.0, 38.7, 58.0, 140.0, 600.0] {
            let t = ticks(minutes * 60.0);
            assert!((2..=10).contains(&t.len()), "{minutes} min → {} ticks", t.len());
            assert_eq!(t[0], 0.0);
            assert!(t.last().unwrap() / (minutes * 60.0) < 0.88);
        }
    }
}
