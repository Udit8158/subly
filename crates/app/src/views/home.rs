//! Adding videos: the drop target, then the few choices before starting.

use std::path::PathBuf;

use dioxus::prelude::*;
use subly_core::models::{self, ModelId};
use subly_core::settings::translators;

use super::parts::{DragStrip, Glyph, Icon, Segments};
use crate::model::{Draft, MEDIA_EXTENSIONS};
use crate::state::use_app;
use crate::words;

#[component]
pub fn Home() -> Element {
    let app = use_app();
    rsx! {
        main { class: "page home",
            DragStrip {}
            if app.draft.read().files.is_empty() {
                DropTarget {}
            } else {
                BeforeYouStart {}
            }
        }
    }
}

async fn choose_videos() -> Vec<PathBuf> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Choose Japanese videos")
        .add_filter("Video and audio", &MEDIA_EXTENSIONS)
        .pick_files()
        .await;
    picked.into_iter().flatten().map(|f| f.path().to_path_buf()).collect()
}

async fn choose_folder() -> Vec<PathBuf> {
    let picked =
        rfd::AsyncFileDialog::new().set_title("Choose a folder of videos").pick_folder().await;
    picked.into_iter().map(|f| f.path().to_path_buf()).collect()
}

#[component]
fn DropTarget() -> Element {
    let app = use_app();
    rsx! {
        div { class: "drop",
            div { class: "drop-picture", "aria-hidden": "true",
                span { class: "drop-ja", lang: "ja", "お待たせしました。" }
                span { class: "drop-en", "Sorry to keep you waiting." }
            }
            h1 { "Drop a Japanese video here" }
            p { "You'll get English subtitles next to it. A whole folder works too." }
            div { class: "drop-buttons",
                button {
                    class: "button primary large",
                    r#type: "button",
                    onclick: move |_| async move { app.add_files(choose_videos().await) },
                    "Choose videos…"
                }
                button {
                    class: "button large",
                    r#type: "button",
                    onclick: move |_| async move { app.add_files(choose_folder().await) },
                    "Choose folder…"
                }
            }
            if let Some(message) = app.draft.read().message.as_ref() {
                p { class: "drop-message", role: "status", "{message}" }
            }
        }
    }
}

#[component]
fn BeforeYouStart() -> Element {
    let app = use_app();
    let mut draft = app.draft;
    let settings = app.settings.read().clone();
    let files = draft.read().files.clone();
    let catalog = models::catalog();
    let model = settings.model.map(ModelId::spec);
    let missing = model.filter(|m| !app.installed.read().contains(&m.id));
    let translator = settings.translator.spec();
    let busy = app.queue.read().running().is_some();
    let first_notes = use_hook(|| draft.peek().notes.clone());

    rsx! {
        div { class: "page-column draft",
            h1 {
                if files.len() == 1 { "Before you start" } else { "{files.len()} videos to subtitle" }
            }
            ul { class: "draft-files",
                for (i, file) in files.iter().enumerate() {
                    li { key: "{file.display()}",
                        Icon { glyph: Glyph::Video }
                        span { class: "draft-name", title: "{file.display()}",
                            {file.file_name().unwrap_or_default().to_string_lossy().into_owned()}
                        }
                        span { class: "draft-size tabular",
                            {std::fs::metadata(file).map(|m| words::file_size(m.len())).unwrap_or_default()}
                        }
                        button {
                            class: "icon-button",
                            r#type: "button",
                            title: "Leave out",
                            aria_label: "Leave out this video",
                            onclick: move |_| {
                                draft.write().files.remove(i);
                            },
                            Icon { glyph: Glyph::Cross }
                        }
                    }
                }
            }
            if let Some(message) = draft.read().message.as_ref() {
                p { class: "small-print", role: "status", "{message}" }
            }

            label { class: "field",
                span { class: "field-label",
                    "What is it about? "
                    span { class: "optional", "Optional" }
                }
                textarea {
                    rows: "2",
                    placeholder: "Cooking show. Host: Tanaka (田中). Guest: Yuki (ユキ).",
                    // Only the starting text. Writing it back on every
                    // keystroke loses letters when someone types fast.
                    initial_value: "{first_notes}",
                    oninput: move |e| draft.write().notes = e.value(),
                }
                span { class: "field-help",
                    "Names help the most. Add the Japanese spelling if you know it, and they come out right in every line."
                }
            }

            div { class: "choice",
                span { class: "field-label", "Speech model" }
                Segments {
                    label: "Speech model",
                    options: catalog.iter().map(|m| m.name).collect::<Vec<_>>(),
                    selected: catalog.iter().position(|m| Some(m.id) == settings.model),
                    onselect: move |i: usize| {
                        app.change_settings(|s| s.model = Some(models::catalog()[i].id))
                    },
                }
                if let Some(m) = missing {
                    span { class: "field-help",
                        "{m.tagline}"
                        br {}
                        "Not on this Mac yet, so its {words::file_size(m.bytes)} are downloaded first."
                    }
                } else if let Some(m) = model {
                    span { class: "field-help", "{m.tagline}" }
                }
            }
            div { class: "choice",
                span { class: "field-label", "Translation" }
                Segments {
                    label: "Translation",
                    options: translators().iter().map(|t| t.name).collect::<Vec<_>>(),
                    selected: translators().iter().position(|t| t.id == settings.translator),
                    onselect: move |i: usize| {
                        app.change_settings(|s| s.translator = translators()[i].id)
                    },
                }
                span { class: "field-help", "{translator.tagline}" }
            }

            div { class: "draft-actions",
                button {
                    class: "button large",
                    r#type: "button",
                    onclick: move |_| draft.set(Draft::default()),
                    "Cancel"
                }
                button {
                    class: "button primary large",
                    r#type: "button",
                    onclick: move |_| app.start_draft(),
                    if busy { "Add to the list" } else { "Make subtitles" }
                }
            }
        }
    }
}
