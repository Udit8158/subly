//! The one-time "get your Mac ready" checklist, and the model picker and key
//! form it shares with the settings screen.

use dioxus::prelude::*;
use subly_core::key::KeySource;
use subly_core::models::{self, ModelSpec};

use super::parts::{Bar, DragStrip, Glyph, Icon, Meter};
use crate::state::{use_app, KeyState};
use crate::{platform, words};

const KEYS_PAGE: &str = "https://platform.openai.com/api-keys";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    Looking,
    Ready,
    ToDo,
    Problem,
}

#[component]
pub fn Setup() -> Element {
    let app = use_app();
    let mut set_up = app.set_up;
    let system = app.system.read();
    let reader = system.as_ref().map(|s| s.audio_reader);
    let has_model = app.settings.read().model.is_some_and(|m| app.installed.read().contains(&m));
    let key_state = app.key.read();
    let has_key = matches!(*key_state, KeyState::Ready { .. });
    let ready = has_model && has_key;

    let left = match (has_model, has_key) {
        (true, true) => "Everything is ready.",
        (false, true) => "Download a speech model to continue.",
        (true, false) => "Add your OpenAI key to continue.",
        (false, false) => "Two things left: a speech model and your OpenAI key.",
    };

    rsx! {
        main { class: "setup",
            DragStrip {}
            div { class: "setup-column",
                h1 { "Get your Mac ready" }
                p { class: "lede",
                    "You only do this once. Listening happens on this Mac, and your video never leaves it. Only the text goes to OpenAI to be translated."
                }
                ol { class: "checks",
                    CheckRow {
                        state: if system.is_some() { Check::Ready } else { Check::Looking },
                        title: "This Mac",
                        detail: match system.as_ref() {
                            Some(s) => format!(
                                "{} · {:.0} GB memory · {:.0} GB free",
                                s.chip, s.ram_gb, s.free_disk_gb,
                            ),
                            None => "Checking…".into(),
                        },
                    }
                    CheckRow {
                        state: match reader {
                            Some(true) => Check::Ready,
                            Some(false) => Check::Problem,
                            None => Check::Looking,
                        },
                        title: "Audio reader",
                        detail: match reader {
                            Some(true) => "Built in. Opens almost any video or audio file.",
                            Some(false) => "It didn't start. Please download Subly again.",
                            None => "Checking…",
                        },
                    }
                    CheckRow {
                        state: Check::Ready,
                        title: "Speech engine",
                        detail: "Built in. Runs on this Mac's graphics chip.",
                    }
                    CheckRow {
                        state: if has_model { Check::Ready } else { Check::ToDo },
                        title: "Speech model",
                        detail: "Understands the Japanese. Pick one, and change it whenever you like.",
                        ModelPicker { can_delete: false }
                    }
                    CheckRow {
                        state: match *key_state {
                            KeyState::Ready { .. } => Check::Ready,
                            KeyState::Checking => Check::Looking,
                            _ => Check::ToDo,
                        },
                        title: "OpenAI key",
                        detail: "Pays for the translation, usually a few cents per video.",
                        KeyForm {}
                    }
                }
            }
            footer { class: "setup-footer",
                p { role: "status", "{left}" }
                button {
                    class: "button primary",
                    disabled: !ready,
                    onclick: move |_| set_up.set(true),
                    "Continue"
                }
            }
        }
    }
}

#[component]
fn CheckRow(
    state: Check,
    title: &'static str,
    #[props(into)] detail: String,
    children: Element,
) -> Element {
    let (class, says) = match state {
        Check::Looking => ("looking", "Checking"),
        Check::Ready => ("ready", "Ready"),
        Check::ToDo => ("todo", "To do"),
        Check::Problem => ("problem", "Problem"),
    };
    let plain = children == Ok(VNode::placeholder());
    rsx! {
        li { class: "check {class}", "data-plain": plain,
            span { class: "check-mark", role: "img", aria_label: says,
                if state == Check::Ready {
                    Icon { glyph: Glyph::Check }
                }
                if state == Check::Problem {
                    Icon { glyph: Glyph::Alert }
                }
            }
            div { class: "check-body",
                h2 { "{title}" }
                p { "{detail}" }
                {children}
            }
        }
    }
}

/// The four speech models as cards. Choosing one that isn't on this Mac
/// offers its download.
#[component]
pub fn ModelPicker(can_delete: bool) -> Element {
    let app = use_app();
    let recommended = app.system.read().as_ref().map(models::recommended);
    rsx! {
        div { class: "models", role: "radiogroup", aria_label: "Speech model",
            for spec in models::catalog() {
                ModelCard {
                    key: "{spec.file}",
                    spec: *spec,
                    recommended: recommended == Some(spec.id),
                    can_delete,
                }
            }
        }
    }
}

#[component]
fn ModelCard(spec: ModelSpec, recommended: bool, can_delete: bool) -> Element {
    let app = use_app();
    let id = spec.id;
    let chosen = app.settings.read().model == Some(id);
    let installed = app.installed.read().contains(&id);
    let download = app.download.read().clone();
    let busy = download.as_ref().is_some_and(|d| d.is_running()) || app.engine_is_downloading();
    let mine = download.filter(|d| d.model == id);
    let size = words::file_size(spec.bytes);
    // Downloading a model again takes a while, so one click isn't enough.
    let mut sure = use_signal(|| false);
    let in_use = app.queue.read().running().is_some_and(|j| j.model() == Some(id));

    rsx! {
        div { class: "model", "data-chosen": chosen,
            button {
                class: "model-pick",
                r#type: "button",
                role: "radio",
                aria_checked: chosen,
                onclick: move |_| app.change_settings(|s| s.model = Some(id)),
                span { class: "radio-dot" }
                span { class: "model-words",
                    span { class: "model-name",
                        "{spec.name}"
                        if recommended {
                            span { class: "tag", "Recommended for this Mac" }
                        }
                    }
                    span { class: "model-tagline", "{spec.tagline}" }
                }
                span { class: "model-meters",
                    Meter { label: "Accuracy", value: spec.accuracy }
                    Meter { label: "Speed", value: spec.speed }
                }
            }
            div { class: "model-side",
                if installed {
                    if !sure() {
                        span { class: "on-mac",
                            Icon { glyph: Glyph::Check }
                            "On this Mac"
                        }
                    }
                    if can_delete && sure() && !in_use {
                        button {
                            class: "button small",
                            r#type: "button",
                            aria_label: "Yes, delete {spec.name}, {size}",
                            onclick: move |_| {
                                sure.set(false);
                                app.delete_model(id);
                            },
                            "Delete {size}"
                        }
                    } else if can_delete {
                        button {
                            class: "icon-button",
                            r#type: "button",
                            title: if in_use { "In use right now" } else { "Delete this download" },
                            aria_label: "Delete {spec.name}, {size}",
                            disabled: in_use,
                            onclick: move |_| async move {
                                sure.set(true);
                                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                                sure.set(false);
                            },
                            Icon { glyph: Glyph::Trash }
                        }
                    }
                } else if mine.as_ref().is_some_and(|d| d.is_running()) {
                    button {
                        class: "button small",
                        r#type: "button",
                        onclick: move |_| app.cancel_download(),
                        "Stop"
                    }
                } else {
                    button {
                        class: if chosen { "button small primary" } else { "button small" },
                        r#type: "button",
                        disabled: busy,
                        aria_label: "Download {spec.name}, {size}",
                        onclick: move |_| {
                            app.change_settings(|s| s.model = Some(id));
                            app.download_model(id);
                        },
                        Icon { glyph: Glyph::Download }
                        "{size}"
                    }
                }
            }
            if let Some(d) = mine {
                if let Some(error) = d.error {
                    p { class: "inline-error", role: "alert",
                        Icon { glyph: Glyph::Alert }
                        span { "{error.title} {error.hint}" }
                    }
                } else {
                    div { class: "model-progress",
                        DownloadProgress {
                            done: d.progress.map_or(0, |p| p.done),
                            total: d.progress.map_or(spec.bytes, |p| p.total),
                            bytes_per_second: d.progress.map_or(0.0, |p| p.bytes_per_second),
                        }
                    }
                }
            }
        }
    }
}

/// Bar plus "312 MB of 574 MB · 24 MB/s · 11 s left".
#[component]
pub fn DownloadProgress(done: u64, total: u64, bytes_per_second: f64) -> Element {
    let fraction = done as f32 / total.max(1) as f32;
    let mut facts = vec![format!("{} of {}", words::file_size(done), words::file_size(total))];
    if done == 0 {
        facts = vec!["Connecting…".into()];
    } else if done >= total {
        facts = vec!["Checking the download…".into()];
    } else if bytes_per_second > 1.0 {
        let left = std::time::Duration::from_secs_f64((total - done) as f64 / bytes_per_second);
        facts.push(format!("{}/s", words::file_size(bytes_per_second as u64)));
        facts.push(words::time_left(left));
    }
    rsx! {
        Bar { fraction, tone: "plain", label: "Download" }
        p { class: "small-print tabular", {facts.join(" · ")} }
    }
}

#[component]
pub fn KeyForm() -> Element {
    let app = use_app();
    let mut typed = use_signal(String::new);
    let mut replacing = use_signal(|| false);
    let state = app.key.read().clone();
    let saving = state == KeyState::Saving;

    // A replacement that was refused stays open, so the reason can be read.
    let mut key_error = app.key_error;
    let editing = replacing() || key_error.read().is_some();
    if let (KeyState::Ready { masked, source }, false) = (&state, editing) {
        let origin = match source {
            KeySource::Keychain => "Kept in your Keychain",
            KeySource::BuiltIn => "Built into this copy of Subly",
            KeySource::Environment => "Set by OPENAI_API_KEY",
        };
        return rsx! {
            div { class: "key-ready",
                code { "{masked}" }
                span { "{origin}" }
                button {
                    class: "button small",
                    r#type: "button",
                    onclick: move |_| {
                        typed.set(String::new());
                        replacing.set(true);
                    },
                    if *source == KeySource::Keychain { "Replace" } else { "Use my own" }
                }
            }
        };
    }

    rsx! {
        form {
            class: "key-form",
            onsubmit: move |e| {
                e.prevent_default();
                replacing.set(false);
                app.save_key(typed());
            },
            div { class: "key-row",
                input {
                    r#type: "password",
                    autocomplete: "off",
                    spellcheck: "false",
                    placeholder: "sk-…",
                    aria_label: "OpenAI key",
                    disabled: saving,
                    // Not bound to `typed`: writing it back on every
                    // keystroke loses letters when someone types fast.
                    oninput: move |e| typed.set(e.value()),
                }
                button {
                    class: "button primary",
                    r#type: "submit",
                    disabled: saving || typed.read().trim().is_empty(),
                    if saving { "Checking…" } else { "Save key" }
                }
                if matches!(state, KeyState::Ready { .. }) {
                    button {
                        class: "button",
                        r#type: "button",
                        onclick: move |_| {
                            replacing.set(false);
                            key_error.set(None);
                        },
                        "Cancel"
                    }
                }
            }
            if let Some(error) = key_error.read().as_ref() {
                p { class: "inline-error", role: "alert",
                    Icon { glyph: Glyph::Alert }
                    span { "{error.title} {error.hint}" }
                }
            }
            p { class: "small-print",
                "It's stored in your Mac's Keychain. "
                button {
                    class: "link",
                    r#type: "button",
                    onclick: move |_| platform::open(KEYS_PAGE),
                    "Get a key from OpenAI"
                }
            }
        }
    }
}
