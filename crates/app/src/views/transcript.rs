//! Subtitle lines: live while they arrive, and in full afterwards.

use dioxus::prelude::*;
use subly_core::event::Cue;
use subly_core::job::{clock, ChunkStage};

use super::parts::{Glyph, Icon};
use super::timeline::CloseUp;
use crate::model::JobId;
use crate::state::use_app;
use crate::words;

/// Rows added at a time while scrolling through a long transcript, so opening
/// a two-hour video doesn't build thousands of rows at once.
const PAGE: usize = 150;

/// Time, Japanese, English.
#[component]
fn Line(cue: Cue, live: bool) -> Element {
    rsx! {
        li { class: "line",
            time { class: "tabular", {clock(cue.start)} }
            span { class: "ja", lang: "ja", "{cue.ja}" }
            match &cue.en {
                Some(en) => rsx! { span { class: "en", "{en}" } },
                None if live => rsx! { span { class: "en pending", aria_label: "Not translated yet", "…" } },
                None => rsx! { span { class: "en" } },
            }
        }
    }
}

#[component]
fn Columns() -> Element {
    rsx! {
        div { class: "line line-head", "aria-hidden": "true",
            span { "Time" }
            span { "Japanese" }
            span { "English" }
        }
    }
}

/// Both halves of the work, side by side: what is being heard, and what is
/// being translated from the chunk before it.
#[component]
pub fn Live(id: JobId) -> Element {
    let app = use_app();
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let chunks = &job.state.chunks;
    let at = |stage| chunks.iter().position(|c| c.stage == stage);

    let listening = at(ChunkStage::Listening);
    let translating = at(ChunkStage::Translating);
    // Between two chunks, keep showing the last one instead of going blank.
    let translated = translating.or_else(|| {
        chunks.iter().rposition(|c| c.stage == ChunkStage::Done && !c.cues.is_empty())
    });
    let all_heard = !chunks.is_empty() && chunks.iter().all(|c| c.listened >= 1.0);
    let several = chunks.len() > 1;
    let chunk_name = |i: usize| if several { format!("Chunk {}", i + 1) } else { String::new() };

    rsx! {
        div { class: "live",
            section { class: "pane pane-ja", aria_label: "Listening",
                header {
                    h2 { if listening.is_some() { "Listening" } else if all_heard { "All heard" } else { "Listening" } }
                    if let Some(i) = listening {
                        span { class: "pane-chunk", {chunk_name(i)} }
                    }
                }
                match listening {
                    Some(i) if !chunks[i].cues.is_empty() => rsx! {
                        div { class: "feed", key: "heard-{i}",
                            ol {
                                for (n, cue) in chunks[i].cues.iter().enumerate() {
                                    li { key: "{n}", class: "said",
                                        time { class: "tabular", {clock(cue.start)} }
                                        span { class: "ja", lang: "ja", "{cue.ja}" }
                                    }
                                }
                            }
                        }
                    },
                    Some(_) => rsx! { p { class: "pane-empty", "Lines appear here as they're heard." } },
                    None if all_heard => rsx! {
                        p { class: "pane-empty",
                            "Heard "
                            {words::count(job.state.line_count(), "line", "lines")}
                            ". Finishing the translation."
                        }
                    },
                    None => rsx! { p { class: "pane-empty", "Getting ready to listen." } },
                }
            }
            section { class: "pane pane-en", aria_label: "Translating",
                header {
                    h2 { if translating.is_some() || translated.is_none() { "Translating" } else { "Translated" } }
                    if let Some(i) = translated {
                        span { class: "pane-chunk", {chunk_name(i)} }
                    }
                }
                match translated.filter(|i| chunks[*i].cues.iter().any(|c| c.en.is_some())) {
                    Some(i) => rsx! {
                        div { class: "feed", key: "translated-{i}",
                            ol {
                                for (n, cue) in chunks[i].cues.iter().enumerate() {
                                    if let Some(en) = cue.en.as_ref() {
                                        li { key: "{n}", class: "said",
                                            time { class: "tabular", {clock(cue.start)} }
                                            span { class: "said-both",
                                                span { class: "en", "{en}" }
                                                span { class: "ja", lang: "ja", "{cue.ja}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    None if translated.is_some() => rsx! { p { class: "pane-empty", "Sent to OpenAI, waiting for the first lines." } },
                    None if several => rsx! { p { class: "pane-empty", "Starts as soon as the first chunk has been heard." } },
                    None => rsx! { p { class: "pane-empty", "Starts as soon as everything has been heard." } },
                }
            }
        }
    }
}

/// Everything about one chunk.
#[component]
pub fn ChunkPanel(id: JobId, index: usize, onclose: Option<EventHandler<()>>) -> Element {
    let app = use_app();
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let Some(chunk) = job.state.chunks.get(index) else { return rsx! {} };
    let active = job.state.phase.is_active();

    let mut facts = vec![format!("{}–{}", clock(chunk.span.start), clock(chunk.span.end))];
    if chunk.speech.is_some() && !chunk.is_silent() {
        facts.push(format!("{} of talking", clock(chunk.speech_seconds())));
    }
    if !chunk.cues.is_empty() {
        facts.push(words::count(chunk.cues.len(), "line", "lines"));
    }
    if chunk.cached {
        facts.push("reused from last time".into());
    } else {
        if let Some(s) = chunk.listen_seconds.filter(|_| !chunk.is_silent()) {
            facts.push(format!("heard in {s:.0} s"));
        }
        if let Some(s) = chunk.translate_seconds.filter(|_| !chunk.is_silent()) {
            facts.push(format!("translated in {s:.0} s"));
        }
    }
    let stage = match chunk.stage {
        ChunkStage::Listening => "ja",
        ChunkStage::Translating | ChunkStage::Done => "en",
        _ => "plain",
    };

    rsx! {
        section { class: "pane chunk-panel", aria_label: "Chunk {index + 1}",
            header {
                h2 { "Chunk {index + 1}" }
                span { class: "stage stage-{stage}", {words::chunk_stage(chunk)} }
                if let Some(onclose) = onclose {
                    button {
                        class: "button small",
                        r#type: "button",
                        onclick: move |_| onclose.call(()),
                        if active { "Back to live" } else { "Show everything" }
                    }
                }
            }
            p { class: "facts tabular", {facts.join(" · ")} }
            if chunk.speech.is_some() && !chunk.is_silent() {
                CloseUp { chunk: chunk.clone() }
            }
            if chunk.cues.is_empty() {
                p { class: "pane-empty",
                    if chunk.is_silent() {
                        "Nobody talks in this part, so it was skipped."
                    } else if active {
                        "Its lines appear here once it's being listened to."
                    } else {
                        "Not listened to yet."
                    }
                }
            } else {
                Columns {}
                ol { class: "lines",
                    for (n, cue) in chunk.cues.iter().enumerate() {
                        Line { key: "{n}", cue: cue.clone(), live: active }
                    }
                }
            }
        }
    }
}

/// The finished transcript, built up as it is scrolled.
#[component]
pub fn FullTranscript(id: JobId) -> Element {
    let app = use_app();
    let mut shown = use_signal(|| PAGE);
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let total = job.state.line_count();
    let cues = job.state.chunks.iter().flat_map(|c| &c.cues).take(shown());

    rsx! {
        section { class: "pane chunk-panel", aria_label: "All lines",
            header {
                h2 { "All lines" }
                span { class: "pane-chunk", {words::count(total, "line", "lines")} }
            }
            Columns {}
            ol {
                class: "lines",
                onscroll: move |e| {
                    let below = f64::from(e.scroll_height()) - f64::from(e.client_height()) - e.scroll_top();
                    if below < 900.0 && shown() < total {
                        shown.set((shown() + PAGE).min(total));
                    }
                },
                for (n, cue) in cues.enumerate() {
                    Line { key: "{n}", cue: cue.clone(), live: false }
                }
            }
        }
    }
}

/// Every step in words, for people who want to see all of it.
#[component]
pub fn Activity(id: JobId) -> Element {
    let app = use_app();
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let state = &job.state;
    let mut facts = vec![];
    if let Some(device) = &state.device {
        facts.push(format!("Running on {device}"));
    }
    if state.memory_mb > 0 && state.phase.is_active() {
        facts.push(format!("{} of memory", words::memory(state.memory_mb)));
    }
    if state.cost_usd > 0.0 {
        facts.push(format!("{} for translation", words::cost(state.cost_usd)));
    }

    rsx! {
        details { class: "activity",
            summary {
                Icon { glyph: Glyph::Chevron }
                span { "Activity" }
                span { class: "activity-facts tabular", {facts.join(" · ")} }
            }
            ol {
                for (n, line) in state.log.iter().enumerate().rev() {
                    li { key: "{n}",
                        time { class: "tabular", {clock(line.at)} }
                        span { "{line.text}" }
                    }
                }
            }
        }
    }
}
