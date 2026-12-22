//! Japanese speech to text with Whisper, on this Mac's GPU.

use std::ffi::c_void;
use std::path::Path;

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::audio::SAMPLE_RATE;
use crate::clean::Heard;
use crate::event::{ErrorKind, Span, UserError};
use crate::pipeline::Stop;
use crate::speech::Window;

pub struct Listener {
    state: WhisperState,
    context: WhisperContext,
}

impl Listener {
    pub fn load(model: &Path) -> Result<Self, UserError> {
        // whisper.cpp prints pages of detail to stderr otherwise.
        whisper_rs::install_logging_hooks();
        let mut params = WhisperContextParameters::default();
        params.use_gpu(cfg!(target_os = "macos"));
        // A faster way of doing the same sums.
        params.flash_attn(true);
        let failed = |e: whisper_rs::WhisperError| {
            UserError::new(
                ErrorKind::Model,
                "The speech model couldn't be loaded.",
                "Delete it in Settings and download it again. If your Mac is low on memory, close some apps or choose a smaller model.",
            )
            .with_detail(e.to_string())
        };
        let context = WhisperContext::new_with_params(model, params).map_err(failed)?;
        let state = context.create_state().map_err(failed)?;
        Ok(Self { state, context })
    }

    /// Listen to one window. `chunk` is the audio the window was cut from, and
    /// the returned times are seconds from the start of that chunk.
    pub fn listen(
        &mut self,
        window: &Window,
        chunk: &[f32],
        speech: &[Span],
        prompt: Option<&str>,
        stop: &Stop,
    ) -> Result<Vec<Heard>, UserError> {
        let mut heard = vec![];
        let mut window = window.clone();
        // Whisper sometimes stops early. If a good part of the window is still
        // unheard, give it the rest. Normally this runs once.
        for _ in 0..4 {
            let phrases = self.decode(&window.audio(chunk), prompt, stop)?;
            let reached = phrases.last().map(|p| p.end);
            heard.extend(phrases.iter().flat_map(|p| place(p, &window, speech)));
            let Some(reached) = reached.filter(|r| *r > 1.0) else { break };
            match window.rest_from(reached) {
                Some(rest) if talking_in(&rest, speech) > 1.5 => window = rest,
                _ => break,
            }
        }
        Ok(heard)
    }

    /// One pass over at most 30 seconds.
    fn decode(
        &mut self,
        audio: &[f32],
        prompt: Option<&str>,
        stop: &Stop,
    ) -> Result<Vec<Phrase>, UserError> {
        let length = audio.len() as f64 / SAMPLE_RATE as f64;
        // Considering five wordings at once is slower than taking the likeliest
        // word each time, and noticeably better on mumbled or fast speech.
        let mut params =
            FullParams::new(SamplingStrategy::BeamSearch { beam_size: 5, patience: -1.0 });
        params.set_n_threads(crate::system::worker_threads());
        params.set_language(Some("ja"));
        params.set_translate(false);
        // Letting Whisper read its own earlier output makes one mistake snowball.
        params.set_no_context(true);
        // One pass, giving back the raw tokens. We read the time marks in them
        // ourselves, which avoids a second full pass over the last half second.
        params.set_single_segment(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);
        if let Some(prompt) = prompt {
            params.set_initial_prompt(prompt);
        }

        unsafe extern "C" fn should_stop(stop: *mut c_void) -> bool {
            // SAFETY: points at the `Stop` borrowed by `decode` below.
            unsafe { &*(stop as *const Stop) }.is_set()
        }
        // SAFETY: `stop` outlives the `full` call, the only user of the pointer.
        // The crate's safe wrapper is avoided on purpose: in 0.16.0 it calls
        // the closure through a pointer of the wrong type.
        unsafe {
            params.set_abort_callback(Some(should_stop));
            params.set_abort_callback_user_data(stop as *const Stop as *mut c_void);
        }

        let result = self.state.full(params, audio);
        if stop.is_set() {
            return Err(UserError::cancelled());
        }
        result.map_err(|e| {
            UserError::new(
                ErrorKind::Model,
                "The speech model stopped working.",
                "Your Mac may be low on memory. Close some apps or choose a smaller model, then try again.",
            )
            .with_detail(e.to_string())
        })?;

        let (eot, first_time) = (self.context.token_eot(), self.context.token_beg());
        let mut phrases = vec![];
        for segment in self.state.as_iter() {
            let tokens = (0..segment.n_tokens()).filter_map(|i| segment.get_token(i)).map(|t| {
                let data = t.token_data();
                if data.id >= first_time {
                    Token::Time((data.id - first_time) as f64 * 0.02)
                } else if data.id < eot {
                    Token::Text(t.to_bytes().unwrap_or_default().to_vec(), data.plog)
                } else {
                    Token::Other
                }
            });
            phrases.extend(read_tokens(tokens, length, segment.no_speech_probability()));
        }
        Ok(phrases)
    }
}

enum Token {
    /// A time mark, in seconds from the start of the window.
    Time(f64),
    /// Part of a word, and its log-probability. One Japanese character can be
    /// spread over several tokens, so this is bytes, not text.
    Text(Vec<u8>, f32),
    Other,
}

/// Something said between two time marks, in window time.
#[derive(Debug, Clone, PartialEq)]
struct Phrase {
    start: f64,
    end: f64,
    text: String,
    confidence: f32,
    no_speech: f32,
}

/// Whisper writes `<0.00> words <2.40><2.40> more words <5.12>`.
fn read_tokens(tokens: impl Iterator<Item = Token>, length: f64, no_speech: f32) -> Vec<Phrase> {
    let mut phrases: Vec<Phrase> = vec![];
    let mut start = 0.0;
    let (mut bytes, mut sum, mut count) = (vec![], 0.0f32, 0u32);
    let mut finish = |start: f64, end: f64, bytes: &mut Vec<u8>, sum: &mut f32, count: &mut u32| {
        let text = String::from_utf8_lossy(bytes).replace('\u{FFFD}', "").trim().to_string();
        if !text.is_empty() {
            let confidence = *sum / (*count).max(1) as f32;
            phrases.push(Phrase { start, end: end.max(start), text, confidence, no_speech });
        }
        bytes.clear();
        (*sum, *count) = (0.0, 0);
    };
    for token in tokens {
        match token {
            Token::Text(b, plog) => {
                bytes.extend(b);
                sum += plog;
                count += 1;
            }
            Token::Time(t) => {
                let t = t.min(length);
                finish(start, t, &mut bytes, &mut sum, &mut count);
                start = t;
            }
            Token::Other => {}
        }
    }
    // No closing time mark means the phrase runs to the end.
    finish(start, length, &mut bytes, &mut sum, &mut count);
    phrases
}

/// Seconds of detected speech inside a window.
fn talking_in(window: &Window, speech: &[Span]) -> f64 {
    window
        .pieces
        .iter()
        .flat_map(|p| {
            speech.iter().map(|s| (s.end.min(p.source.end) - s.start.max(p.source.start)).max(0.0))
        })
        .sum()
}

/// Seconds of detected speech between two moments of one piece of a window.
fn talking_between(window: &Window, piece: usize, from: f64, to: f64, speech: &[Span]) -> f64 {
    let (from, to) = (window.to_source(piece, from), window.to_source(piece, to));
    speech.iter().map(|s| (s.end.min(to) - s.start.max(from)).max(0.0)).sum()
}

/// Put a phrase back at the time it was said. If it crosses a long silence that
/// was cut out, it becomes one line on each side.
fn place(phrase: &Phrase, window: &Window, speech: &[Span]) -> Vec<Heard> {
    /// With less talking than this on one side of a silence, the time mark was
    /// just a little off, and dividing there would tear a word apart.
    const SLIVER: f64 = 0.6;
    /// Someone catching their breath mid-sentence. The line stays whole.
    const SHORT_PAUSE: f64 = 1.5;

    let line = |start: f64, end: f64, text: &str| {
        let span = tighten(Span::new(start, end), speech);
        Heard {
            start: span.start,
            end: span.end,
            text: text.trim().to_string(),
            confidence: phrase.confidence,
            no_speech: phrase.no_speech,
        }
    };
    let first = window.piece_at(phrase.start);
    let last = window.piece_at(phrase.end).max(first);
    let talking = |i: usize, from: f64| {
        let end = window.pieces.get(i + 1).map_or(phrase.end, |next| next.at.min(phrase.end));
        talking_between(window, i, from.max(window.pieces[i].at), end, speech)
    };

    let mut out = vec![];
    let mut rest = phrase.text.as_str();
    // Where the line being put together starts, and in which piece.
    let (mut from, mut begin) = (phrase.start, first);
    for i in first..last {
        let pause = window.pieces[i + 1].source.start - window.pieces[i].source.end;
        if pause < SHORT_PAUSE {
            continue;
        }
        let before: f64 = (begin..=i).map(|j| talking(j, from)).sum();
        let after: f64 = (i + 1..=last).map(|j| talking(j, from)).sum();
        let mut at = split_point(rest, before / (before + after).max(0.01));
        // A short side is still a line of its own if a sentence ends there.
        if !rest[..at].ends_with(ends_a_phrase) {
            if before < SLIVER && before <= after {
                at = 0;
            } else if after < SLIVER {
                at = rest.len();
            }
        }
        if at > 0 {
            let part =
                line(window.to_source(begin, from), window.pieces[i].source.end, &rest[..at]);
            divide_long(part, speech, &mut out);
            rest = &rest[at..];
        }
        if rest.is_empty() {
            return out;
        }
        (from, begin) = (window.pieces[i + 1].at, i + 1);
    }
    let part = line(window.to_source(begin, from), window.to_source(last, phrase.end), rest);
    divide_long(part, speech, &mut out);
    out
}

/// Whisper sometimes returns two or three sentences as one line. That is too
/// much to read at once, so it is divided where a sentence or clause ends.
fn divide_long(line: Heard, speech: &[Span], out: &mut Vec<Heard>) {
    const LONG: f64 = 7.0;
    let total = line.text.chars().map(weight).sum::<f64>().max(1.0);
    let mut so_far = 0.0;
    let mut best = (f64::INFINITY, 0, 0.0);
    for (i, c) in line.text.char_indices() {
        so_far += weight(c);
        let share = so_far / total;
        if !ends_a_phrase(c) || !(0.2..=0.8).contains(&share) {
            continue;
        }
        // The end of a sentence is worth being further from the middle for.
        let off_centre = (share - 0.5).abs() + if c == '、' { 0.15 } else { 0.0 };
        if off_centre < best.0 {
            best = (off_centre, i + c.len_utf8(), share);
        }
    }
    let (_, at, share) = best;
    if line.end - line.start <= LONG || at == 0 {
        out.push(line);
        return;
    }
    let (left_end, right_start) = moment(Span::new(line.start, line.end), share, speech);
    let part = |start, end, text: &str| Heard { start, end, text: text.trim().into(), ..line };
    divide_long(part(line.start, left_end, &line.text[..at]), speech, out);
    divide_long(part(right_start, line.end, &line.text[at..]), speech, out);
}

/// When `share` of the talking in `span` has been done: the end of what came
/// before and the start of what comes after. The same moment, unless there is
/// a pause right there.
fn moment(span: Span, share: f64, speech: &[Span]) -> (f64, f64) {
    const NEAR: f64 = 0.7;
    let talk: Vec<Span> = speech
        .iter()
        .map(|s| Span::new(s.start.max(span.start), s.end.min(span.end)))
        .filter(|s| s.end > s.start)
        .collect();
    let mut left = share * talk.iter().map(Span::seconds).sum::<f64>();
    for (i, s) in talk.iter().enumerate() {
        if left > s.seconds() {
            left -= s.seconds();
            continue;
        }
        let at = s.start + left;
        return match (i.checked_sub(1).map(|p| talk[p]), talk.get(i + 1)) {
            (Some(earlier), _) if at - s.start < NEAR => (earlier.end, s.start),
            (_, Some(later)) if s.end - at < NEAR => (s.end, later.start),
            _ => (at, at),
        };
    }
    let at = span.start + share * span.seconds();
    (at, at)
}

/// Roughly how long a character takes to say: kanji about twice as long as kana.
fn weight(c: char) -> f64 {
    match c {
        '\u{4E00}'..='\u{9FFF}' => 2.0,
        c if c.is_alphanumeric() => 1.0,
        _ => 0.0,
    }
}

fn ends_a_phrase(c: char) -> bool {
    matches!(c, '。' | '、' | '！' | '？' | '!' | '?' | '…' | ' ' | '\u{3000}')
}

/// Where to divide text so that about `share` of the talking comes before.
/// Moves to nearby punctuation if there is any.
fn split_point(text: &str, share: f64) -> usize {
    let total: f64 = text.chars().map(weight).sum();
    let wanted = share * total;
    let mut so_far = 0.0;
    let mut best = (f64::INFINITY, 0);
    let mut consider = |distance: f64, at: usize| {
        if distance < best.0 {
            best = (distance, at);
        }
    };
    consider(wanted, 0);
    for (i, c) in text.char_indices() {
        so_far += weight(c);
        let bonus = if ends_a_phrase(c) { 4.0 } else { 0.0 };
        consider((so_far - wanted).abs() - bonus, i + c.len_utf8());
    }
    best.1
}

/// Whisper likes to start a line early and end it late. Voice detection knows
/// better where the sound is, so pull the ends in to meet it.
fn tighten(span: Span, speech: &[Span]) -> Span {
    let overlaps = |s: &&Span| s.end > span.start + 0.05 && s.start < span.end - 0.05;
    let (Some(first), Some(last)) =
        (speech.iter().find(overlaps), speech.iter().rev().find(overlaps))
    else {
        return span;
    };
    let tight = Span::new(span.start.max(first.start), span.end.min(last.end + 0.15));
    if tight.seconds() > 0.2 {
        tight
    } else {
        span
    }
}

/// Names and terms written in Japanese in the user's notes. They steer Whisper
/// to the right spelling. The rest is left out, because English in the prompt
/// can tip it into answering in English.
pub fn prompt_from_notes(notes: &str) -> Option<String> {
    let japanese = |c: char| matches!(c, '\u{3041}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}' | '々');
    let words: Vec<&str> =
        notes.split(|c: char| !japanese(c)).filter(|w| w.chars().count() >= 2).take(40).collect();
    (!words.is_empty()).then(|| format!("{}。", words.join("、")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech;

    fn phrase(start: f64, end: f64, text: &str) -> Phrase {
        Phrase { start, end, text: text.into(), confidence: -0.2, no_speech: 0.0 }
    }

    #[test]
    fn time_marks_divide_phrases_and_split_characters_are_joined() {
        let ha = "は".as_bytes();
        let tokens = vec![
            Token::Other,
            Token::Time(0.0),
            Token::Text(ha[..2].to_vec(), -0.1),
            Token::Text([&ha[2..], "い".as_bytes()].concat(), -0.3),
            Token::Time(1.2),
            Token::Time(2.0),
            Token::Text("そうです。".into(), -0.5),
        ];
        let phrases = read_tokens(tokens.into_iter(), 10.0, 0.1);
        assert_eq!(phrases.len(), 2);
        assert_eq!(
            (phrases[0].start, phrases[0].end, phrases[0].text.as_str()),
            (0.0, 1.2, "はい")
        );
        assert!((phrases[0].confidence + 0.2).abs() < 1e-6);
        assert_eq!((phrases[1].start, phrases[1].end), (2.0, 10.0));
    }

    #[test]
    fn a_phrase_across_a_cut_silence_becomes_two_lines() {
        let speech = [Span::new(10.0, 12.0), Span::new(100.0, 102.0)];
        let window = &speech::pack(&speech, &vec![0.0; 120 * SAMPLE_RATE])[0];
        let lines = place(&phrase(0.2, 4.8, "ありがとう。さようなら"), window, &speech);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0].text, "ありがとう。");
        assert!(lines[0].start >= 10.0 && lines[0].end < 12.5, "{lines:?}");
        assert_eq!(lines[1].text, "さようなら");
        assert!(lines[1].start >= 100.0 && lines[1].end < 102.5, "{lines:?}");
    }

    #[test]
    fn a_phrase_that_ends_at_a_seam_stays_whole() {
        let speech = [Span::new(10.0, 12.0), Span::new(100.0, 102.0)];
        let window = &speech::pack(&speech, &vec![0.0; 120 * SAMPLE_RATE])[0];
        // The seam is at 2.5 s, and the mark is a hair past it.
        let lines = place(&phrase(0.0, 2.58, "ありがとうございます"), window, &speech);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].end < 12.5);
        let next = place(&phrase(2.44, 5.0, "さようなら"), window, &speech);
        assert_eq!(next.len(), 1, "{next:?}");
        assert!(next[0].start >= 100.0);
    }

    #[test]
    fn a_word_is_never_torn_apart_by_a_slightly_wrong_time_mark() {
        let speech = [Span::new(10.0, 14.0), Span::new(100.0, 104.0)];
        let window = &speech::pack(&speech, &vec![0.0; 120 * SAMPLE_RATE])[0];
        // The seam is at 4.5 s, and the talking before it stops at 4.25 s.
        for start in [4.0, 4.2, 4.45] {
            let lines = place(&phrase(start, 8.5, "自然主義者や哲学者たちは"), window, &speech);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert_eq!(lines[0].start, 100.0);
        }
        let lines = place(&phrase(0.2, 5.0, "自然主義者や哲学者たちは"), window, &speech);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].end < 14.5);
        // A short answer that is a sentence by itself does stay where it was.
        let lines = place(&phrase(3.8, 8.5, "はい。それでは始めましょうか"), window, &speech);
        assert_eq!(lines[0].text, "はい。");
        assert!(lines[0].end < 14.5 && lines[1].start == 100.0, "{lines:?}");
    }

    #[test]
    fn a_breath_in_the_middle_of_a_sentence_does_not_divide_it() {
        let speech = [Span::new(10.0, 12.0), Span::new(13.4, 15.0), Span::new(60.0, 62.0)];
        let window = &speech::pack(&speech, &vec![0.0; 120 * SAMPLE_RATE])[0];
        assert_eq!(window.pieces.len(), 3);
        let lines =
            place(&phrase(0.2, 4.4, "多くの国が表彰台に上がれませんでした"), window, &speech);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].start, 10.0);
        assert!((lines[0].end - 15.0).abs() < 0.2, "{lines:?}");
        // The long silence after it still divides.
        let lines = place(
            &phrase(0.2, 7.0, "多くの国が表彰台に上がれませんでした。次です"),
            window,
            &speech,
        );
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!((lines[0].start, lines[1].start), (10.0, 60.0));
    }

    #[test]
    fn long_lines_are_divided_where_a_sentence_ends() {
        let heard = |start, end, text: &str| Heard {
            start,
            end,
            text: text.into(),
            confidence: -0.2,
            no_speech: 0.0,
        };
        let divide = |line, speech: &[Span]| {
            let mut out = vec![];
            divide_long(line, speech, &mut out);
            out
        };
        // Two sentences with a pause between them, at 14.0-14.6 s.
        let speech = [Span::new(10.0, 14.0), Span::new(14.6, 24.0)];
        let text = "技術は学習方法を提供します 生徒たちは教室に居ながらにして博物館の工芸品を見たり、水族館を訪れたりできます";
        let lines = divide(heard(10.0, 24.0, text), &speech);
        assert_eq!(lines[0].text, "技術は学習方法を提供します");
        assert_eq!((lines[0].start, lines[0].end, lines[1].start), (10.0, 14.0, 14.6));
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[1].end == lines[2].start && lines[2].end == 24.0);
        let whole: String = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(whole, text.replace(' ', ""));
        // Short lines, and long ones with nowhere to cut, stay as they are.
        assert_eq!(divide(heard(0.0, 6.0, "はい。わかりました。"), &[]).len(), 1);
        assert_eq!(divide(heard(0.0, 9.0, "多くの国が表彰台に上がれませんでした"), &[]).len(), 1);
    }

    #[test]
    fn line_ends_are_pulled_in_to_the_voice() {
        let speech = [Span::new(5.0, 7.0)];
        let t = tighten(Span::new(3.0, 9.0), &speech);
        assert_eq!((t.start, t.end), (5.0, 7.15));
        // Nothing detected there: trust Whisper.
        assert_eq!(tighten(Span::new(20.0, 21.0), &speech), Span::new(20.0, 21.0));
    }

    #[test]
    fn only_japanese_notes_reach_whisper() {
        assert_eq!(
            prompt_from_notes("Drama with 田中さん and サクラ, in a café"),
            Some("田中さん、サクラ。".into())
        );
        assert_eq!(prompt_from_notes("A cooking show"), None);
    }
}
