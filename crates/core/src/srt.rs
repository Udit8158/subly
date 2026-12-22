//! Writing subtitles that are comfortable to read.

use std::fs;
use std::path::Path;

use crate::event::Cue;

/// Widely used limits: two lines of 42, and about 17 characters a second.
const LINE_WIDTH: usize = 42;
const CHARS_PER_SECOND: f64 = 17.0;
const MIN_SECONDS: f64 = 0.9;
/// Longest a line may linger after the voice has stopped.
const MAX_LINGER: f64 = 2.0;
/// A sliver of blank screen, so back-to-back lines read as a change.
const GAP: f64 = 0.04;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Japanese,
    English,
}

/// Turn cues into finished lines: long enough to read, never overlapping.
pub fn arrange(cues: &[Cue], language: Language) -> Vec<Line> {
    let mut lines: Vec<Line> = cues
        .iter()
        .filter_map(|c| {
            let text = match language {
                Language::Japanese => c.ja.trim(),
                Language::English => c.en.as_deref()?.trim(),
            };
            (!text.is_empty()).then(|| Line {
                start: c.start.max(0.0),
                end: c.end,
                text: text.into(),
            })
        })
        .collect();
    lines.sort_by(|a, b| a.start.total_cmp(&b.start));

    for i in 0..lines.len() {
        let next = lines.get(i + 1).map_or(f64::INFINITY, |l| l.start);
        let line = &mut lines[i];
        let reading = match language {
            Language::English => line.text.chars().count() as f64 / CHARS_PER_SECOND,
            Language::Japanese => line.text.chars().count() as f64 / 7.0,
        };
        let wanted = line.start + reading.max(MIN_SECONDS);
        line.end = line.end.max(wanted.min(line.end + MAX_LINGER)).min(next - GAP);
        // Two lines at the same moment: keep both visible for an instant
        // rather than writing one that ends before it starts.
        line.end = line.end.max(line.start + 0.1);
        if language == Language::English {
            line.text = wrap(&line.text);
        }
    }
    lines
}

/// Break a long line in two near its middle, preferably after punctuation.
fn wrap(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let length = text.chars().count();
    if length <= LINE_WIDTH {
        return text;
    }
    let mut best: Option<(f64, usize)> = None;
    for (position, (byte, c)) in text.char_indices().enumerate() {
        if c != ' ' {
            continue;
        }
        let (left, right) = (position, length - position - 1);
        let mut cost = (left as f64 - right as f64).abs();
        cost += (left.max(right).saturating_sub(LINE_WIDTH) * 10) as f64;
        if text[..byte].ends_with([',', '.', '?', '!', ';', ':', '—']) {
            cost -= 12.0;
        }
        if best.is_none_or(|(b, _)| cost < b) {
            best = Some((cost, byte));
        }
    }
    match best {
        Some((_, at)) => format!("{}\n{}", &text[..at], &text[at + 1..]),
        None => text,
    }
}

fn timestamp(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn to_srt(lines: &[Line]) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            format!("{}\n{} --> {}\n{}\n", i + 1, timestamp(l.start), timestamp(l.end), l.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Write through a temporary file, so a crash can't leave half a file behind.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".part");
    let temporary = path.with_file_name(name);
    let result = fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: f64, end: f64, en: &str) -> Cue {
        Cue { start, end, ja: "日本語".into(), en: Some(en.into()) }
    }

    #[test]
    fn writes_valid_srt() {
        let lines =
            arrange(&[cue(1.0, 2.5, "Hello."), cue(3661.0, 3663.25, "Bye.")], Language::English);
        assert_eq!(
            to_srt(&lines),
            "1\n00:00:01,000 --> 00:00:02,500\nHello.\n\n2\n01:01:01,000 --> 01:01:03,250\nBye.\n"
        );
    }

    #[test]
    fn short_cues_stay_up_long_enough_to_read() {
        let lines = arrange(&[cue(1.0, 1.2, "Yes, I will go there tomorrow.")], Language::English);
        assert!(lines[0].end - lines[0].start > 1.7, "{lines:?}");
    }

    #[test]
    fn lines_never_overlap() {
        let cues = [
            cue(1.0, 4.0, "First line, which is long."),
            cue(3.0, 3.2, "Second."),
            cue(3.3, 5.0, "Third."),
        ];
        let lines = arrange(&cues, Language::English);
        assert!(lines.windows(2).all(|w| w[0].end <= w[1].start), "{lines:?}");
        assert!(lines.iter().all(|l| l.end > l.start));
    }

    #[test]
    fn long_lines_break_near_the_middle() {
        let wrapped =
            wrap("If you had told me that yesterday, I would have come here a lot earlier.");
        assert_eq!(
            wrapped,
            "If you had told me that yesterday,\nI would have come here a lot earlier."
        );
        assert_eq!(wrap("Short."), "Short.");
        assert_eq!(wrap(&"a".repeat(60)), "a".repeat(60));
    }

    #[test]
    fn untranslated_and_empty_lines_are_left_out() {
        let mut none = cue(0.0, 1.0, "");
        assert!(arrange(std::slice::from_ref(&none), Language::English).is_empty());
        none.en = None;
        assert!(arrange(std::slice::from_ref(&none), Language::English).is_empty());
        assert_eq!(arrange(&[none], Language::Japanese).len(), 1);
    }
}
