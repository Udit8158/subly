//! Removing what Whisper makes up.
//!
//! On breathing, music or silence Whisper invents text: a stock phrase from
//! its training videos, one name over and over, endless vowels. This runs
//! before translation, so none of it is paid for.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::event::Cue;

/// A line as Whisper heard it, with how sure it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// Average log-probability of the words. 0 is certain, below -1 is a guess.
    pub confidence: f32,
    /// How likely Whisper thinks it is that nobody was talking, 0–1.
    pub no_speech: f32,
}

/// Sign-offs from the online videos Whisper was trained on. They are real
/// sentences, so they are dropped only when Whisper itself was unsure.
const STOCK_PHRASES: [&str; 13] = [
    "ご視聴ありがとうございました",
    "ご視聴ありがとうございます",
    "ご清聴ありがとうございました",
    "最後までご視聴いただきありがとうございます",
    "最後までご視聴ありがとうございました",
    "最後まで見てくれてありがとう",
    "チャンネル登録をお願いいたします",
    "チャンネル登録お願いします",
    "チャンネル登録よろしくお願いします",
    "高評価とチャンネル登録お願いします",
    "字幕by",
    "字幕視聴ありがとうございました",
    "次の動画でお会いしましょう",
];

/// Only the letters, in one form: full and half width, small and large vowels
/// and hiragana and katakana vowels all compare equal.
fn letters(text: &str) -> String {
    text.nfkc()
        .filter(|c| c.is_alphanumeric() && !matches!(c, 'ー' | 'っ' | 'ッ'))
        .map(|c| match c {
            'ぁ' | 'ァ' | 'ア' => 'あ',
            'ぃ' | 'ィ' | 'イ' => 'い',
            'ぅ' | 'ゥ' | 'ウ' => 'う',
            'ぇ' | 'ェ' | 'エ' => 'え',
            'ぉ' | 'ォ' | 'オ' => 'お',
            'ン' => 'ん',
            other => other,
        })
        .collect()
}

/// A drawn-out vowel such as ああああ or んんん. It takes three in a row, so
/// real short answers (はい, うん, ええ, いい) are never touched.
fn is_drawn_out_sound(text: &str) -> bool {
    let s = letters(text);
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false };
    "あいうえおん".contains(first) && s.chars().count() >= 3 && chars.all(|c| c == first)
}

fn is_stock_phrase(heard: &Heard) -> bool {
    let s = letters(&heard.text);
    let unsure = heard.confidence < -0.5 || heard.no_speech > 0.3;
    unsure
        && STOCK_PHRASES
            .iter()
            .any(|p| s == letters(p) || (p.len() > 20 && s.starts_with(&letters(p))))
}

/// "ああああああああ" → "あああ": more than three repeats of a short unit add
/// nothing, and long runs can send a language model into a loop.
pub fn shorten_repeats(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'next: while i < chars.len() {
        for unit in 1..=6.min((chars.len() - i) / 4) {
            let pattern = &chars[i..i + unit];
            let repeats = chars[i..].chunks_exact(unit).take_while(|c| *c == pattern).count();
            if repeats >= 4 {
                out.extend(pattern.iter().cycle().take(unit * 3));
                i += unit * repeats;
                continue 'next;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Turn what was heard into subtitle lines worth translating.
pub fn clean(heard: &[Heard], keep_sounds: bool) -> Vec<Cue> {
    let mut out: Vec<Cue> = vec![];
    for h in heard {
        let text = h.text.trim();
        // Nobody says anything in under 0.12 s; such lines are artefacts.
        if letters(text).is_empty() || h.end - h.start < 0.12 {
            continue;
        }
        // Whisper's own rule for "this was silence".
        if h.no_speech > 0.6 && h.confidence < -1.0 {
            continue;
        }
        if is_stock_phrase(h) || (!keep_sounds && is_drawn_out_sound(text)) {
            continue;
        }
        // The same line again right away is Whisper stuck in a loop. After a
        // real pause it is someone repeating themselves.
        if let Some(last) = out.last_mut() {
            if letters(&last.ja) == letters(text) && h.start - last.end < 1.5 {
                last.end = last.end.max(h.end);
                continue;
            }
        }
        out.push(Cue { start: h.start, end: h.end, ja: shorten_repeats(text), en: None });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(start: f64, end: f64, text: &str) -> Heard {
        Heard { start, end, text: text.into(), confidence: -0.2, no_speech: 0.05 }
    }

    fn texts(cues: Vec<Cue>) -> Vec<String> {
        cues.into_iter().map(|c| c.ja).collect()
    }

    #[test]
    fn real_short_answers_survive() {
        for word in ["はい", "うん", "いや", "ええ", "いい", "ああ", "え？"] {
            assert_eq!(texts(clean(&[heard(0.0, 0.5, word)], false)), [word]);
        }
    }

    #[test]
    fn drawn_out_sounds_go_unless_asked_for() {
        for sound in ["あああ", "んんんっ", "アァあー、あ", "ううう…"] {
            assert!(clean(&[heard(0.0, 2.0, sound)], false).is_empty(), "{sound}");
            assert_eq!(clean(&[heard(0.0, 2.0, sound)], true).len(), 1, "{sound}");
        }
    }

    #[test]
    fn a_loop_collapses_but_a_repeated_line_stays() {
        let looped: Vec<_> =
            (0..20).map(|i| heard(i as f64, i as f64 + 1.0, "シャルロット")).collect();
        let cues = clean(&looped, false);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].end, 20.0);
        let twice = [heard(0.0, 1.0, "待って"), heard(5.0, 6.0, "待って")];
        assert_eq!(clean(&twice, false).len(), 2);
    }

    #[test]
    fn stock_phrases_go_only_when_unsure() {
        let mut h = heard(0.0, 2.0, "ご視聴ありがとうございました。");
        assert_eq!(clean(&[h.clone()], false).len(), 1);
        h.confidence = -0.8;
        assert!(clean(&[h], false).is_empty());
    }

    #[test]
    fn specks_and_bare_punctuation_go() {
        assert!(clean(&[heard(1.0, 1.05, "はい"), heard(2.0, 3.0, "……。")], false).is_empty());
    }

    #[test]
    fn repeats_are_shortened() {
        assert_eq!(shorten_repeats("あああああああ行く"), "あああ行く");
        assert_eq!(shorten_repeats("待って待って待って待って待って"), "待って待って待って");
        assert_eq!(shorten_repeats("1000円です"), "1000円です");
        assert_eq!(shorten_repeats(""), "");
    }
}
