//! Settings: what setup asked for, plus how the subtitles should come out.

use dioxus::prelude::*;
use subly_core::settings::{translators, ChunkLength};

use super::parts::{DragStrip, Segments};
use super::setup::{KeyForm, ModelPicker};
use super::update::VersionRow;
use crate::state::use_app;
use crate::zoom::LEVELS;

const CHUNK_LENGTHS: [(&str, ChunkLength); 4] = [
    ("Automatic", ChunkLength::Auto),
    ("2 min", ChunkLength::Minutes(2)),
    ("5 min", ChunkLength::Minutes(5)),
    ("10 min", ChunkLength::Minutes(10)),
];

const ZOOM_KEYS: &str = if cfg!(target_os = "macos") {
    "Or press ⌘+ and ⌘− anywhere in the app. ⌘0 goes back to normal."
} else {
    "Or press Ctrl+Plus and Ctrl+Minus. Ctrl+0 goes back to normal."
};
const ZOOM: [&str; LEVELS.len()] = ["80%", "90%", "100%", "110%", "125%", "150%"];

#[component]
pub fn SettingsScreen() -> Element {
    let app = use_app();
    let settings = app.settings.read().clone();
    let system = app.system.read();
    let chunk = CHUNK_LENGTHS.iter().position(|(_, l)| *l == settings.chunk_length);

    rsx! {
        main { class: "page",
            DragStrip {}
            div { class: "page-column",
                h1 { "Settings" }

                section {
                    h2 { "Speech model" }
                    p { class: "section-note",
                        "Listens to the Japanese on this Mac."
                        if let Some(s) = system.as_ref() {
                            " {s.chip}, {s.ram_gb:.0} GB memory, {s.free_disk_gb:.0} GB free."
                        }
                    }
                    ModelPicker { can_delete: true }
                }

                section {
                    h2 { "Translation" }
                    p { class: "section-note", "Turns the Japanese text into English with OpenAI." }
                    div { class: "models", role: "radiogroup", aria_label: "Translation",
                        for spec in translators() {
                            div { class: "model", "data-chosen": settings.translator == spec.id,
                                button {
                                    class: "model-pick",
                                    r#type: "button",
                                    role: "radio",
                                    aria_checked: settings.translator == spec.id,
                                    onclick: move |_| app.change_settings(|s| s.translator = spec.id),
                                    span { class: "radio-dot" }
                                    span { class: "model-words",
                                        span { class: "model-name", "{spec.name}" }
                                        span { class: "model-tagline", "{spec.tagline}" }
                                    }
                                }
                            }
                        }
                    }
                    h3 { "OpenAI key" }
                    KeyForm {}
                }

                section {
                    h2 { "Subtitles" }
                    Toggle {
                        title: "Save the Japanese too",
                        detail: "Adds a second subtitle file, ending in .ja.srt.",
                        on: settings.save_japanese,
                        onchange: move |on| app.change_settings(|s| s.save_japanese = on),
                    }
                    Toggle {
                        title: "Keep sounds that aren't words",
                        detail: "Sighs, gasps and moans. Usually just clutter.",
                        on: settings.keep_sounds,
                        onchange: move |on| app.change_settings(|s| s.keep_sounds = on),
                    }
                }

                section {
                    h2 { "Chunk length" }
                    p { class: "section-note",
                        "Long videos are done in chunks to save memory and so a pause never loses much work. Automatic suits nearly everything."
                    }
                    Segments {
                        label: "Chunk length",
                        options: CHUNK_LENGTHS.iter().map(|c| c.0).collect::<Vec<_>>(),
                        selected: chunk,
                        onselect: move |i: usize| {
                            app.change_settings(|s| s.chunk_length = CHUNK_LENGTHS[i].1)
                        },
                    }
                }
                p { class: "small-print", "These apply to videos you add from now on." }

                section {
                    h2 { "Zoom" }
                    p { class: "section-note", "{ZOOM_KEYS}" }
                    Segments {
                        label: "Zoom",
                        options: ZOOM.to_vec(),
                        selected: LEVELS.iter().position(|l| *l == settings.zoom),
                        onselect: move |i: usize| app.change_settings(|s| s.zoom = LEVELS[i]),
                    }
                }

                section {
                    h2 { "Version" }
                    VersionRow {}
                }
            }
        }
    }
}

#[component]
fn Toggle(
    title: &'static str,
    detail: &'static str,
    on: bool,
    onchange: EventHandler<bool>,
) -> Element {
    rsx! {
        button {
            class: "toggle",
            r#type: "button",
            role: "switch",
            aria_checked: on,
            onclick: move |_| onchange.call(!on),
            span { class: "toggle-words",
                span { class: "toggle-title", "{title}" }
                span { class: "toggle-detail", "{detail}" }
            }
            span { class: "toggle-track" }
        }
    }
}
