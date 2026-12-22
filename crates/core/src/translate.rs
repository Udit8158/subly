//! Japanese to natural English through OpenAI.
//!
//! Lines go out in batches with an id each, and come back with the same ids,
//! so a translation can never slip onto the wrong moment. Every batch also
//! carries the last few finished lines, which keeps names and tone steady over
//! a whole film.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::event::{Cue, ErrorKind, UserError};
use crate::pipeline::Stop;
use crate::settings::{TranslationModel, Translator as Choice};

const BATCH: usize = 40;
/// Finished lines sent along for context.
const REMEMBER: usize = 8;
/// Upcoming Japanese lines sent along, so a sentence cut in half makes sense.
const LOOK_AHEAD: usize = 3;

const INSTRUCTIONS: &str = "\
You turn Japanese speech into English subtitles.

The Japanese comes from automatic speech recognition. Expect wrong kanji for \
the right sound, missing punctuation, and sentences cut across lines. Work out \
from the context what was really said, and translate that.

- Write what a native English speaker would say in that situation, in the same \
tone and register. Not word for word.
- Keep each line short enough to read while it is spoken.
- Japanese leaves out who is speaking or being spoken about. Infer it from the \
context, and keep names, pronouns and terms consistent with the earlier lines.
- Translate everything faithfully, whatever the subject. Don't soften, censor, \
explain or comment.
- Give exactly one translation per id. If a sentence runs over several lines, \
spread the English over the same lines, in an order that reads naturally.
- For sounds that aren't words, write a brief equivalent such as \"Ah...\".
- If a line is only recognition noise with no meaning, return an empty string.";

pub fn api_base() -> String {
    std::env::var("SUBLY_OPENAI_BASE_URL").unwrap_or_else(|_| "https://api.openai.com/v1".into())
}

pub struct Translator<'a> {
    base: String,
    key: String,
    models: &'static [TranslationModel],
    model: usize,
    /// Not every model takes this setting. Dropped if OpenAI objects to it.
    send_effort: bool,
    notes: &'a str,
    /// Recent lines, Japanese and English.
    recent: VecDeque<(String, String)>,
    pub cost_usd: f64,
    /// Lines that had to be left in Japanese.
    pub untranslated: usize,
    /// Whether anything has been translated yet.
    worked: bool,
    failures: usize,
    stop: &'a Stop,
    notice: &'a (dyn Fn(String) + Sync),
}

struct HttpAnswer {
    status: u16,
    /// Seconds OpenAI asks us to wait.
    retry_after: Option<f64>,
    text: String,
}

/// Why one request didn't produce translations.
enum Problem {
    /// This batch didn't work out. A smaller one might.
    Batch(String),
    /// Nothing will work until the user does something.
    Fatal(UserError),
}

#[derive(Deserialize)]
struct Reply {
    lines: Vec<ReplyLine>,
}

#[derive(Deserialize)]
struct ReplyLine {
    id: usize,
    en: String,
}

impl<'a> Translator<'a> {
    pub fn new(
        key: String,
        choice: Choice,
        notes: &'a str,
        stop: &'a Stop,
        notice: &'a (dyn Fn(String) + Sync),
    ) -> Self {
        Self {
            base: api_base(),
            key,
            models: choice.spec().models,
            model: 0,
            send_effort: true,
            notes: notes.trim(),
            recent: VecDeque::new(),
            cost_usd: 0.0,
            untranslated: 0,
            worked: false,
            failures: 0,
            stop,
            notice,
        }
    }

    /// Take finished lines into account as context for the next ones.
    pub fn remember(&mut self, ja: &str, en: &str) {
        self.recent.push_back((ja.into(), en.into()));
        while self.recent.len() > REMEMBER {
            self.recent.pop_front();
        }
    }

    /// Translate a chunk. `on_lines` gets (position of the first line, lines)
    /// as each batch arrives.
    pub fn translate(
        &mut self,
        cues: &[Cue],
        mut on_lines: impl FnMut(&Self, usize, &[String]),
    ) -> Result<Vec<String>, UserError> {
        let mut done: Vec<String> = Vec::with_capacity(cues.len());
        while done.len() < cues.len() {
            let from = done.len();
            let to = batch_end(cues, from);
            let english = self.batch(cues, from, to)?;
            for (cue, en) in cues[from..to].iter().zip(&english) {
                if !en.is_empty() {
                    self.remember(&cue.ja, en);
                }
            }
            on_lines(self, from, &english);
            done.extend(english);
        }
        Ok(done)
    }

    /// Translate `cues[from..to]`, halving the batch when it doesn't work.
    fn batch(&mut self, cues: &[Cue], from: usize, to: usize) -> Result<Vec<String>, UserError> {
        let mut found = match self.request(cues, from, to) {
            Ok(found) => {
                self.worked |= !found.is_empty();
                found
            }
            Err(Problem::Fatal(e)) => return Err(e),
            Err(Problem::Batch(detail)) => {
                // One awkward line is normal. Nothing working at all means the
                // requests themselves are refused, and going on would only
                // produce a file full of Japanese.
                self.failures += 1;
                if !self.worked && self.failures >= 12 {
                    return Err(UserError::new(
                        ErrorKind::Internal,
                        "OpenAI refused to translate this video.",
                        "Try the other translator in Settings. Everything heard so far is kept.",
                    )
                    .with_detail(detail));
                }
                BTreeMap::new()
            }
        };
        let missing: Vec<usize> = (from..to).filter(|i| !found.contains_key(i)).collect();
        if missing.is_empty() {
            return Ok(found.into_values().collect());
        }
        if missing.len() == to - from {
            if to - from == 1 {
                // Better the original than a hole where someone is talking.
                self.untranslated += 1;
                return Ok(vec![cues[from].ja.clone()]);
            }
            let middle = from + (to - from) / 2;
            let mut lines = self.batch(cues, from, middle)?;
            lines.extend(self.batch(cues, middle, to)?);
            return Ok(lines);
        }
        for i in missing {
            let line = self.batch(cues, i, i + 1)?.remove(0);
            found.insert(i, line);
        }
        Ok(found.into_values().collect())
    }

    fn request(
        &mut self,
        cues: &[Cue],
        from: usize,
        to: usize,
    ) -> Result<BTreeMap<usize, String>, Problem> {
        let content = self.send(&self.prompt(cues, from, to))?;
        let reply: Reply =
            serde_json::from_str(&content).map_err(|e| Problem::Batch(e.to_string()))?;
        Ok(reply
            .lines
            .into_iter()
            .filter(|l| (1..=to - from).contains(&l.id))
            .map(|l| (from + l.id - 1, l.en.trim().to_string()))
            .collect())
    }

    fn prompt(&self, cues: &[Cue], from: usize, to: usize) -> String {
        let mut content = serde_json::Map::new();
        if !self.notes.is_empty() {
            content.insert("about_this_video".into(), self.notes.into());
        }
        if !self.recent.is_empty() {
            let recent: Vec<_> =
                self.recent.iter().map(|(ja, en)| json!({ "ja": ja, "en": en })).collect();
            content.insert("already_translated".into(), recent.into());
        }
        let lines: Vec<_> = cues[from..to]
            .iter()
            .enumerate()
            .map(|(i, c)| json!({ "id": i + 1, "ja": c.ja }))
            .collect();
        content.insert("translate".into(), lines.into());
        let next: Vec<_> = cues[to..].iter().take(LOOK_AHEAD).map(|c| c.ja.as_str()).collect();
        if !next.is_empty() {
            content.insert("coming_next".into(), next.into());
        }
        Value::Object(content).to_string()
    }

    fn body(&self, prompt: &str) -> Value {
        let model = &self.models[self.model];
        let mut body = json!({
            "model": model.api_name,
            "max_completion_tokens": 12_000,
            "messages": [
                { "role": "system", "content": INSTRUCTIONS },
                { "role": "user", "content": prompt },
            ],
            // Makes malformed output impossible instead of unlikely.
            "response_format": { "type": "json_schema", "json_schema": {
                "name": "subtitles",
                "strict": true,
                "schema": {
                    "type": "object",
                    "properties": { "lines": { "type": "array", "items": {
                        "type": "object",
                        "properties": { "id": { "type": "integer" }, "en": { "type": "string" } },
                        "required": ["id", "en"],
                        "additionalProperties": false,
                    }}},
                    "required": ["lines"],
                    "additionalProperties": false,
                },
            }},
        });
        if self.send_effort {
            body["reasoning_effort"] = model.effort.into();
        }
        body
    }

    /// Post to OpenAI from a thread of its own, so that Pause doesn't have to
    /// wait for the answer. `None` means it was told to stop.
    fn post(&self, body: Value) -> Option<Result<HttpAnswer, String>> {
        let url = format!("{}/chat/completions", self.base);
        let authorization = format!("Bearer {}", self.key);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let answer = crate::net::agent()
                .post(&url)
                .config()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(240)))
                .build()
                .header("Authorization", authorization)
                .send_json(body)
                .and_then(|mut r| {
                    let retry_after =
                        r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
                    Ok(HttpAnswer {
                        status: r.status().as_u16(),
                        retry_after,
                        text: r.body_mut().read_to_string()?,
                    })
                });
            let _ = tx.send(answer.map_err(|e| e.to_string()));
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(answer) => return Some(answer),
                Err(RecvTimeoutError::Timeout) if self.stop.is_set() => return None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Some(Err("the request stopped unexpectedly".into()))
                }
            }
        }
    }

    /// Send one request, waiting out whatever is likely to pass.
    fn send(&mut self, prompt: &str) -> Result<String, Problem> {
        let mut attempt = 0;
        loop {
            if self.stop.is_set() {
                return Err(Problem::Fatal(UserError::cancelled()));
            }
            let Some(outcome) = self.post(self.body(prompt)) else {
                return Err(Problem::Fatal(UserError::cancelled()));
            };

            let (problem, wait) = match outcome {
                Ok(HttpAnswer { status: 200, text, .. }) => return self.read_reply(&text),
                Ok(HttpAnswer { status, retry_after: wait, text }) => {
                    let error: Value = serde_json::from_str(&text).unwrap_or_default();
                    let error = &error["error"];
                    let code = error["code"].as_str().unwrap_or_default();
                    let message = error["message"].as_str().unwrap_or(&text).to_string();
                    let detail = format!("HTTP {status}: {message}");
                    let param = error["param"].as_str().unwrap_or_default();
                    match status {
                        400 if self.send_effort
                            && (param == "reasoning_effort"
                                || message.contains("reasoning_effort")) =>
                        {
                            self.send_effort = false;
                            continue;
                        }
                        400 | 403 | 404
                            if matches!(code, "model_not_found" | "unsupported_model")
                                || (status != 400 && message.contains("model")) =>
                        {
                            if self.model + 1 < self.models.len() {
                                let old = self.models[self.model].api_name;
                                self.model += 1;
                                let new = self.models[self.model].api_name;
                                self.send_effort = true;
                                (self.notice)(format!(
                                    "Your OpenAI account can't use {old}, so {new} is translating instead."
                                ));
                                continue;
                            }
                            return Err(Problem::Fatal(
                                UserError::new(
                                    ErrorKind::Key,
                                    "Your OpenAI key can't use the translation models.",
                                    "Allow model access for this key on platform.openai.com, or use another key.",
                                )
                                .with_detail(detail),
                            ));
                        }
                        400 => return Err(Problem::Batch(detail)),
                        401 | 403 => {
                            return Err(Problem::Fatal(
                                UserError::new(
                                    ErrorKind::Key,
                                    "OpenAI didn't accept the key.",
                                    "It may have been revoked. Add a new key and press Try again. Everything heard so far is kept.",
                                )
                                .with_detail(detail),
                            ));
                        }
                        429 if code == "insufficient_quota" => {
                            return Err(Problem::Fatal(
                                UserError::new(
                                    ErrorKind::Billing,
                                    "Your OpenAI account is out of credit.",
                                    "Add credit at platform.openai.com/settings/organization/billing, then press Try again. Everything heard so far is kept.",
                                )
                                .with_detail(detail),
                            ));
                        }
                        408 | 409 | 429 | 500.. => (detail, wait),
                        _ => return Err(Problem::Batch(detail)),
                    }
                }
                Err(e) => (e, None),
            };

            attempt += 1;
            if attempt > 6 {
                return Err(Problem::Fatal(
                    UserError::new(
                        ErrorKind::Network,
                        "Couldn't reach OpenAI to translate.",
                        "Check your internet connection and press Try again. Everything heard so far is kept.",
                    )
                    .with_detail(problem),
                ));
            }
            if attempt == 2 {
                (self.notice)("OpenAI isn't answering right now. Still trying.".into());
            }
            // 1, 2, 4, 8, 16, 32 seconds, unless OpenAI says how long.
            let wait = wait.unwrap_or((1u64 << (attempt - 1)) as f64).clamp(0.2, 60.0);
            if !self.stop.sleep(Duration::from_secs_f64(wait)) {
                return Err(Problem::Fatal(UserError::cancelled()));
            }
        }
    }

    fn read_reply(&mut self, text: &str) -> Result<String, Problem> {
        let reply: Value = serde_json::from_str(text).map_err(|e| Problem::Batch(e.to_string()))?;
        let model = &self.models[self.model];
        let tokens = |name: &str| reply["usage"][name].as_f64().unwrap_or(0.0);
        self.cost_usd += (tokens("prompt_tokens") * model.input_price
            + tokens("completion_tokens") * model.output_price)
            / 1e6;
        let choice = &reply["choices"][0];
        if choice["finish_reason"] == "length" {
            return Err(Problem::Batch("the answer was cut off".into()));
        }
        match choice["message"]["content"].as_str() {
            Some(content) if !content.is_empty() => Ok(content.to_string()),
            _ => Err(Problem::Batch("the answer was empty".into())),
        }
    }
}

/// End a batch at the longest pause near its limit, which is most likely
/// between two sentences rather than inside one.
fn batch_end(cues: &[Cue], from: usize) -> usize {
    let left = cues.len() - from;
    if left <= BATCH + BATCH / 4 {
        return cues.len();
    }
    (from + BATCH * 3 / 5..from + BATCH)
        .max_by(|a, b| {
            let pause = |i: usize| cues[i + 1].start - cues[i].end;
            pause(*a).total_cmp(&pause(*b))
        })
        .map_or(from + BATCH, |i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(n: usize, pause_after: usize) -> Vec<Cue> {
        (0..n)
            .map(|i| {
                let start = i as f64 * 2.0 + if i > pause_after { 10.0 } else { 0.0 };
                Cue { start, end: start + 1.5, ja: format!("行{i}"), en: None }
            })
            .collect()
    }

    #[test]
    fn batches_break_at_the_longest_pause() {
        assert_eq!(batch_end(&cues(100, 30), 0), 31);
        assert_eq!(batch_end(&cues(45, 30), 0), 45, "no tiny leftover batch");
        assert_eq!(batch_end(&cues(3, 1), 0), 3);
    }

    #[test]
    fn batches_cover_every_line_once() {
        let cues = cues(333, 7);
        let mut at = 0;
        while at < cues.len() {
            let end = batch_end(&cues, at);
            assert!(end > at && end - at <= BATCH + BATCH / 4);
            at = end;
        }
        assert_eq!(at, 333);
    }

    use crate::net::test_server::{serve, Reply, Request, Server};

    /// What OpenAI would send back for `lines`.
    fn answer(lines: &[(usize, &str)]) -> Reply {
        let lines: Vec<_> = lines.iter().map(|(id, en)| json!({ "id": id, "en": en })).collect();
        let content = json!({ "lines": lines }).to_string();
        Reply::ok(
            json!({
                "choices": [{ "finish_reason": "stop", "message": { "content": content } }],
                "usage": { "prompt_tokens": 1000, "completion_tokens": 100 },
            })
            .to_string(),
        )
    }

    fn error(status: u16, code: &str, message: &str) -> Reply {
        Reply::status(status, &json!({ "error": { "code": code, "message": message } }).to_string())
    }

    fn asked(request: &Request) -> (Value, Value) {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let prompt =
            serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        (body, prompt)
    }

    /// Echo every requested line as "EN 行3".
    fn echo(request: &Request) -> Reply {
        let (_, prompt) = asked(request);
        let lines: Vec<(usize, String)> = prompt["translate"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                (l["id"].as_u64().unwrap() as usize, format!("EN {}", l["ja"].as_str().unwrap()))
            })
            .collect();
        answer(&lines.iter().map(|(i, s)| (*i, s.as_str())).collect::<Vec<_>>())
    }

    struct Outcome {
        lines: Result<Vec<String>, UserError>,
        notices: Vec<String>,
        cost: f64,
        untranslated: usize,
    }

    fn translate(server: &Server, n: usize) -> Outcome {
        let notices = std::sync::Mutex::new(vec![]);
        let notice = |s: String| notices.lock().unwrap().push(s);
        let stop = Stop::default();
        let mut t = Translator::new(
            "sk-test".into(),
            Choice::Best,
            "Two friends in a café",
            &stop,
            &notice,
        );
        t.base = server.url.clone();
        let lines = t.translate(&cues(n, 0), |_, _, _| {});
        let (cost, untranslated) = (t.cost_usd, t.untranslated);
        Outcome { lines, notices: notices.into_inner().unwrap(), cost, untranslated }
    }

    #[test]
    fn every_line_comes_back_in_place_with_context_along() {
        let server = serve(|r, _| echo(r));
        let out = translate(&server, 90);
        let lines = out.lines.unwrap();
        assert_eq!(lines.len(), 90);
        assert!(lines.iter().enumerate().all(|(i, l)| *l == format!("EN 行{i}")));

        let requests = server.requests();
        assert_eq!(requests[0].header("authorization"), Some("Bearer sk-test"));
        let (body, first) = asked(&requests[0]);
        assert_eq!(body["model"], "gpt-6.2-sol");
        assert_eq!(first["about_this_video"], "Two friends in a café");
        assert_eq!(first["coming_next"].as_array().unwrap().len(), LOOK_AHEAD);
        let (_, second) = asked(&requests[1]);
        assert_eq!(second["already_translated"].as_array().unwrap().len(), REMEMBER);
        assert!((out.cost - requests.len() as f64 * 0.003).abs() < 1e-9);
    }

    #[test]
    fn a_skipped_line_is_asked_for_again() {
        let server =
            serve(|r, n| if n == 0 { answer(&[(1, "one"), (3, "three")]) } else { echo(r) });
        assert_eq!(translate(&server, 3).lines.unwrap(), ["one", "EN 行1", "three"]);
    }

    #[test]
    fn a_batch_that_fails_is_halved_until_it_works() {
        // Refuses anything that contains line 5, like a content filter would.
        let server = serve(|r, _| {
            if asked(r).1["translate"].to_string().contains("行5") {
                error(400, "invalid_prompt", "flagged")
            } else {
                echo(r)
            }
        });
        let out = translate(&server, 8);
        let lines = out.lines.unwrap();
        assert_eq!(lines[5], "行5", "stays in Japanese");
        assert_eq!(lines[4], "EN 行4");
        assert_eq!(lines[7], "EN 行7");
        assert_eq!(out.untranslated, 1);
    }

    #[test]
    fn nothing_working_at_all_is_an_error_not_a_japanese_file() {
        let server = serve(|_, _| error(400, "invalid_request_error", "bad schema"));
        let problem = translate(&server, 60).lines.unwrap_err();
        assert!(problem.detail.contains("bad schema"));
        assert!(server.requests().len() <= 12);
    }

    #[test]
    fn an_unavailable_model_falls_back_to_the_next() {
        let server = serve(|r, _| {
            if asked(r).0["model"] == "gpt-6.2-sol" {
                error(404, "model_not_found", "no such model")
            } else {
                echo(r)
            }
        });
        let out = translate(&server, 2);
        assert_eq!(out.lines.unwrap().len(), 2);
        assert_eq!(out.notices.len(), 1);
        assert!(out.notices[0].contains("gpt-6-luna"), "{:?}", out.notices);
    }

    #[test]
    fn an_unsupported_setting_is_dropped() {
        let server = serve(|r, _| {
            if asked(r).0.get("reasoning_effort").is_some() {
                error(400, "unsupported_parameter", "Unsupported parameter: 'reasoning_effort'")
            } else {
                echo(r)
            }
        });
        assert_eq!(translate(&server, 2).lines.unwrap().len(), 2);
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn a_hiccup_is_waited_out() {
        let server = serve(|r, n| match n {
            0 => Reply {
                headers: vec![("Retry-After", "0".into())],
                ..error(429, "rate_limit_exceeded", "slow down")
            },
            _ => echo(r),
        });
        assert_eq!(translate(&server, 2).lines.unwrap().len(), 2);
    }

    #[test]
    fn pausing_does_not_wait_for_openai() {
        let server = serve(|r, _| {
            std::thread::sleep(Duration::from_secs(5));
            echo(r)
        });
        let stop = Stop::default();
        let notice = |_| {};
        let mut t = Translator::new("sk-test".into(), Choice::Best, "", &stop, &notice);
        t.base = server.url.clone();
        let (begun, later) = (std::time::Instant::now(), stop.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            later.set();
        });
        let error = t.translate(&cues(2, 0), |_, _, _| {}).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Cancelled);
        assert!(begun.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn account_problems_stop_at_once_and_say_what_to_do() {
        for (status, code, kind) in [
            (401, "invalid_api_key", ErrorKind::Key),
            (429, "insufficient_quota", ErrorKind::Billing),
        ] {
            let server = serve(move |_, _| error(status, code, "no"));
            assert_eq!(translate(&server, 60).lines.unwrap_err().kind, kind);
            assert_eq!(server.requests().len(), 1, "no pointless retries");
        }
    }
}
