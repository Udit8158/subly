//! The chunk timeline: the whole video as one waveform, cut into chunks.
//!
//! Grey bars turn indigo as a chunk is listened to, brightest where someone
//! is talking. The band underneath fills green as its lines are translated.

use dioxus::prelude::*;
use subly_core::job::{clock, ChunkStage, ChunkState, JobState};

use crate::model::JobId;
use crate::state::use_app;
use crate::timeline_shape::{numbered, split, ticks, unsplit, ChunkShape};
use crate::words;

#[component]
pub fn Timeline(
    id: JobId,
    /// The chunk the user picked, if any.
    selected: Option<usize>,
    onselect: EventHandler<usize>,
) -> Element {
    let app = use_app();
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let state = &job.state;
    let count = state.chunks.len();
    let shown = selected.or_else(|| state.current_chunk());
    let duration = state.duration;

    rsx! {
        section { class: "timeline", aria_label: "Timeline",
            if count == 0 {
                Unsplit { state: state.waveform.clone(), scanned: state.scanned }
            } else {
                div {
                    class: "chunks",
                    "data-many": count > 40,
                    "data-one": count == 1,
                    role: "listbox",
                    tabindex: "0",
                    aria_label: "Chunks. Use the arrow keys to look at one.",
                    aria_activedescendant: shown.map(|i| format!("chunk-{i}")),
                    onkeydown: move |e: KeyboardEvent| {
                        let at = shown.unwrap_or(0);
                        let to = match e.key() {
                            Key::ArrowLeft => at.saturating_sub(1),
                            Key::ArrowRight => (at + 1).min(count - 1),
                            Key::Home => 0,
                            Key::End => count - 1,
                            _ => return,
                        };
                        e.prevent_default();
                        onselect.call(to);
                    },
                    for (i, (chunk, shape)) in state
                        .chunks
                        .iter()
                        .zip(split(&state.waveform, &state.chunks))
                        .enumerate()
                    {
                        Chunk {
                            key: "{i}",
                            index: i,
                            number: count > 1 && (numbered(i, count) || selected == Some(i)),
                            shape,
                            stage: chunk.stage,
                            silent: chunk.is_silent(),
                            listened: chunk.listened,
                            translated: chunk.translated,
                            selected: selected == Some(i),
                            label: describe(state, i),
                            onselect,
                        }
                    }
                }
            }
            div { class: "axis tabular", "aria-hidden": "true",
                for t in ticks(duration) {
                    span { key: "{t}", style: "left: {t / duration * 100.0}%", {clock(t)} }
                }
                if duration > 0.0 {
                    span { class: "axis-end", {clock(duration)} }
                }
            }
        }
    }
}

fn describe(state: &JobState, i: usize) -> String {
    let c = &state.chunks[i];
    format!(
        "Chunk {}, {} to {}: {}",
        i + 1,
        clock(c.span.start),
        clock(c.span.end),
        words::chunk_stage(c),
    )
}

#[component]
fn Chunk(
    index: usize,
    number: bool,
    shape: ChunkShape,
    stage: ChunkStage,
    silent: bool,
    listened: f32,
    translated: f32,
    selected: bool,
    label: String,
    onselect: EventHandler<usize>,
) -> Element {
    let stage = match stage {
        _ if silent => "silent",
        ChunkStage::Waiting => "waiting",
        ChunkStage::Listening => "listening",
        ChunkStage::Heard => "heard",
        ChunkStage::Translating => "translating",
        ChunkStage::Done => "done",
    };
    let unheard = (1.0 - listened) * 100.0;
    rsx! {
        div {
            id: "chunk-{index}",
            class: "chunk {stage}",
            role: "option",
            aria_selected: selected,
            aria_label: "{label}",
            title: "{label}",
            style: "left: {shape.left}%; width: {shape.width}%",
            onclick: move |_| onselect.call(index),
            span { class: "chunk-number tabular", if number { "{index + 1}" } }
            div { class: "wave",
                svg { view_box: "0 0 {shape.bars} 100", preserve_aspect_ratio: "none",
                    path { class: "bars-unheard", d: "{shape.all}" }
                }
                div { class: "ink", style: "clip-path: inset(0 {unheard}% 0 0)",
                    svg { view_box: "0 0 {shape.bars} 100", preserve_aspect_ratio: "none",
                        path { class: "bars-heard", d: "{shape.all}" }
                        path { class: "bars-voiced", d: "{shape.voiced}" }
                    }
                }
                span { class: "playhead", style: "left: {listened * 100.0}%" }
            }
            div { class: "band",
                span { style: "transform: scaleX({translated})" }
            }
        }
    }
}

#[component]
fn Unsplit(state: Vec<f32>, scanned: f32) -> Element {
    let shape = unsplit(&state);
    rsx! {
        div { class: "chunks", role: "img", aria_label: "Reading the audio, {words::percent(scanned)}",
            div { class: "chunk waiting whole", style: "left: 0; width: 100%",
                span { class: "chunk-number" }
                div { class: "wave",
                    if scanned > 0.0 {
                        svg { view_box: "0 0 {shape.bars} 100", preserve_aspect_ratio: "none",
                            path { class: "bars-unheard", d: "{shape.all}" }
                        }
                    }
                }
                div { class: "band" }
            }
        }
    }
}

/// What the colours mean.
#[component]
pub fn Legend() -> Element {
    rsx! {
        ul { class: "legend",
            li { i { class: "key-unheard" } "Not heard yet" }
            li { i { class: "key-heard" } "Heard in Japanese" }
            li { i { class: "key-translated" } "Translated to English" }
        }
    }
}

/// One chunk up close: where someone talks, and where each subtitle goes.
#[component]
pub fn CloseUp(chunk: ChunkState) -> Element {
    let (start, length) = (chunk.span.start, chunk.span.seconds().max(0.001));
    let block = |from: f64, to: f64, y: u32, h: u32| {
        let (x, w) = ((from - start) / length * 1000.0, (to - from) / length * 1000.0);
        format!("M{x:.1} {y}h{:.1}v{h}h-{:.1}z", (w - 1.2).max(1.5), (w - 1.2).max(1.5))
    };
    let speech: String =
        chunk.speech.iter().flatten().map(|s| block(s.start, s.end, 0, 100)).collect();
    let lines = |translated: bool| -> String {
        chunk
            .cues
            .iter()
            .filter(|c| c.en.is_some() == translated)
            .map(|c| block(c.start, c.end, 34, 32))
            .collect()
    };
    rsx! {
        div { class: "close-up", role: "img", aria_label: "Where the subtitles fall in this chunk",
            svg { view_box: "0 0 1000 100", preserve_aspect_ratio: "none",
                path { class: "close-speech", d: "{speech}" }
                path { class: "close-ja", d: "{lines(false)}" }
                path { class: "close-en", d: "{lines(true)}" }
            }
        }
    }
}
