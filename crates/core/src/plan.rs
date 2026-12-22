//! Deciding where to cut a long recording into chunks.

use crate::audio::FRAME_SECONDS;
use crate::event::Span;
use crate::settings::ChunkLength;

/// How long to aim for. A dozen chunks makes progress easy to follow, but
/// never so short that context suffers, or so long that a pause loses much.
pub fn target_seconds(length: ChunkLength, duration: f64) -> f64 {
    match length {
        ChunkLength::Auto => (duration / 12.0).clamp(120.0, 480.0),
        ChunkLength::Minutes(m) => m.max(1) as f64 * 60.0,
    }
}

/// Divide the audio into about `target`-second pieces, moving each cut to the
/// quietest nearby moment so no word is sliced in half.
pub fn split(loudness: &[f32], duration: f64, target: f64) -> Vec<Span> {
    let count = (duration / target).round().max(1.0) as usize;
    let search = (target * 0.25).min(45.0);

    // Average over 0.6 s, so the gap between two syllables doesn't pass for a
    // pause. Running totals make each average a subtraction.
    let half = (0.3 / FRAME_SECONDS) as usize;
    let mut totals = Vec::with_capacity(loudness.len() + 1);
    totals.push(0.0f64);
    for v in loudness {
        totals.push(totals[totals.len() - 1] + *v as f64);
    }
    let around = |i: usize| {
        let (a, b) = (i.saturating_sub(half), (i + half).min(loudness.len()));
        (totals[b] - totals[a]) / (b - a).max(1) as f64
    };
    let typical = (totals[loudness.len()] / loudness.len().max(1) as f64).max(1e-6);

    let mut points = vec![0.0];
    for i in 1..count {
        let ideal = duration * i as f64 / count as f64;
        let from = ((ideal - search) / FRAME_SECONDS) as usize;
        let to = (((ideal + search) / FRAME_SECONDS) as usize).min(loudness.len());
        let best = (from..to)
            .map(|f| {
                let t = f as f64 * FRAME_SECONDS;
                // Quietness decides. Among equally quiet spots, nearest wins.
                (around(f) / typical + 0.15 * (t - ideal).abs() / search, t)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(ideal, |(_, t)| t);
        points.push(best);
    }
    points.push(duration);
    points.windows(2).map(|w| Span::new(w[0], w[1])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talking(seconds: f64, pauses: &[(f64, f64)]) -> Vec<f32> {
        (0..(seconds / FRAME_SECONDS) as usize)
            .map(|f| {
                let t = f as f64 * FRAME_SECONDS;
                if pauses.iter().any(|(a, b)| t >= *a && t < *b) {
                    0.001
                } else {
                    0.2
                }
            })
            .collect()
    }

    #[test]
    fn cuts_land_inside_pauses() {
        let pauses = [(190.0, 191.5), (212.0, 212.2), (415.0, 417.0)];
        let chunks = split(&talking(600.0, &pauses), 600.0, 200.0);
        assert_eq!(chunks.len(), 3);
        assert!((190.0..191.5).contains(&chunks[0].end), "{chunks:?}");
        assert!((415.0..417.0).contains(&chunks[1].end), "{chunks:?}");
    }

    #[test]
    fn chunks_cover_everything_exactly_once() {
        for (duration, target) in [(5.0, 120.0), (3600.0, 300.0), (7127.04, 480.0)] {
            let chunks = split(&talking(duration, &[]), duration, target);
            assert_eq!(chunks[0].start, 0.0);
            assert_eq!(chunks.last().unwrap().end, duration);
            assert!(chunks.windows(2).all(|w| w[0].end == w[1].start && w[0].seconds() > 0.0));
        }
    }

    #[test]
    fn automatic_length_suits_the_video() {
        let count = |minutes: f64| {
            let d = minutes * 60.0;
            split(&talking(d, &[]), d, target_seconds(ChunkLength::Auto, d)).len()
        };
        assert_eq!(count(2.0), 1);
        assert_eq!(count(10.0), 5);
        assert_eq!(count(60.0), 12);
        assert_eq!(count(180.0), 23);
    }
}
