//! How the app puts things into words.

use std::time::{Duration, Instant};

use subly_core::job::{human_duration, ChunkStage, ChunkState, JobState, Phase, StepKind};

/// What is happening right now, in one line.
pub fn headline(job: &JobState) -> String {
    let at = |stage| job.chunks.iter().position(|c| c.stage == stage);
    match &job.phase {
        Phase::Waiting => "Waiting for its turn".into(),
        Phase::Reading => "Reading the audio".into(),
        Phase::PreparingModel if job.download.is_some() => "Downloading the speech model".into(),
        Phase::PreparingModel => "Loading the speech model".into(),
        Phase::Working if job.chunks.len() == 1 => match job.chunks[0].stage {
            ChunkStage::Waiting | ChunkStage::Listening => "Listening".into(),
            _ => "Translating".into(),
        },
        Phase::Working => match (at(ChunkStage::Listening), at(ChunkStage::Translating)) {
            (Some(l), Some(t)) => {
                format!("Listening to chunk {}, translating chunk {}", l + 1, t + 1)
            }
            (Some(l), None) => format!("Listening to chunk {}", l + 1),
            (None, Some(t)) => format!("Translating chunk {}", t + 1),
            (None, None) => "Working".into(),
        },
        Phase::Saving => "Saving the subtitles".into(),
        Phase::Finished => "Finished".into(),
        Phase::Paused => "Paused".into(),
        Phase::Failed(error) => error.title.clone(),
    }
}

/// The short status under a file name in the sidebar.
pub fn row_status(job: &JobState, now: Instant) -> String {
    match &job.phase {
        Phase::Waiting => "Waiting".into(),
        Phase::Finished => format!("Done · {} lines", thousands(job.line_count())),
        Phase::Paused => format!("Paused at {}", percent(job.progress())),
        Phase::Failed(_) => "Needs attention".into(),
        _ => match job.eta(now) {
            Some(left) => format!("{} · {}", percent(job.progress()), time_left(left)),
            None => percent(job.progress()),
        },
    }
}

pub fn percent(fraction: f32) -> String {
    format!("{}%", (fraction * 100.0).floor() as u32)
}

/// The same as a sentence of its own: "About 7 min left".
pub fn time_left_sentence(left: Duration) -> String {
    match time_left(left) {
        few if few.starts_with("a few") => few.replacen('a', "A", 1),
        text => format!("About {text}"),
    }
}

/// Rounded so it doesn't twitch every second.
pub fn time_left(left: Duration) -> String {
    match left.as_secs() {
        0..=9 => "a few seconds left".into(),
        s @ 10..=54 => format!("{} s left", (s + 5) / 10 * 10),
        s @ 55..=3599 => format!("{} min left", ((s + 30) / 60).max(1)),
        _ => format!("{} left", human_duration(left)),
    }
}

pub fn chunk_stage(chunk: &ChunkState) -> &'static str {
    match chunk.stage {
        ChunkStage::Waiting => "Waiting",
        ChunkStage::Listening => "Listening",
        ChunkStage::Heard => "Heard, waiting to be translated",
        ChunkStage::Translating => "Translating",
        ChunkStage::Done if chunk.is_silent() => "No talking, skipped",
        ChunkStage::Done => "Done",
    }
}

pub fn step_name(kind: StepKind) -> (&'static str, &'static str) {
    match kind {
        StepKind::Read => ("Read audio", "Read the audio out of the video"),
        StepKind::Split => ("Split", "Split it into chunks at quiet moments"),
        StepKind::Listen => ("Listen", "Listen to the Japanese on this Mac"),
        StepKind::Translate => ("Translate", "Translate to English with OpenAI"),
        StepKind::Save => ("Save", "Save the subtitle file"),
    }
}

pub fn file_size(bytes: u64) -> String {
    match bytes {
        0..=999_999 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{} MB", (bytes as f64 / 1e6).round()),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

pub fn memory(mb: u32) -> String {
    if mb < 1000 {
        format!("{mb} MB")
    } else {
        format!("{:.1} GB", mb as f64 / 1024.0)
    }
}

pub fn cost(usd: f64) -> String {
    match usd {
        c if c <= 0.0 => "$0".into(),
        c if c < 0.01 => "under 1¢".into(),
        c if c < 1.0 => format!("{}¢", (c * 100.0).round()),
        c => format!("${c:.2}"),
    }
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use subly_core::event::{Event, Span};

    #[test]
    fn the_headline_names_both_things_happening_at_once() {
        let t = Instant::now();
        let mut job = JobState::new("/a.mp4".into());
        job.begin(t);
        assert_eq!(headline(&job), "Reading the audio");
        let chunks = (0..3).map(|i| Span::new(i as f64 * 60.0, i as f64 * 60.0 + 60.0)).collect();
        job.apply(Event::Planned { chunks, waveform: vec![] }, t);
        assert_eq!(headline(&job), "Loading the speech model");
        job.apply(Event::ListenStarted { chunk: 1 }, t);
        assert_eq!(headline(&job), "Listening to chunk 2");
        job.apply(Event::TranslateStarted { chunk: 0 }, t);
        assert_eq!(headline(&job), "Listening to chunk 2, translating chunk 1");
    }

    #[test]
    fn numbers_read_naturally() {
        assert_eq!(time_left(Duration::from_secs(4)), "a few seconds left");
        assert_eq!(time_left(Duration::from_secs(41)), "40 s left");
        assert_eq!(time_left(Duration::from_secs(400)), "7 min left");
        assert_eq!(time_left_sentence(Duration::from_secs(4)), "A few seconds left");
        assert_eq!(time_left_sentence(Duration::from_secs(400)), "About 7 min left");
        assert_eq!(file_size(1_081_140_203), "1.1 GB");
        assert_eq!(file_size(190_085_487), "190 MB");
        assert_eq!(cost(0.004), "under 1¢");
        assert_eq!(cost(0.237), "24¢");
        assert_eq!(cost(1.5), "$1.50");
        assert_eq!(count(1, "line", "lines"), "1 line");
        assert_eq!(count(12345, "line", "lines"), "12,345 lines");
        // Never claims 100% while something is left.
        assert_eq!(percent(0.996), "99%");
    }
}
