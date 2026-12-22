//! The list of videos down the left side.

use dioxus::prelude::*;
use subly_core::job::Phase;

use super::parts::{Bar, DragStrip, Glyph, Icon};
use super::update::UpdateCard;
use crate::model::{JobId, Screen};
use crate::state::use_app;
use crate::words;

#[component]
pub fn Sidebar() -> Element {
    let app = use_app();
    let mut screen = app.screen;
    let queue = app.queue.read();
    rsx! {
        aside { class: "sidebar",
            DragStrip {}
            nav { aria_label: "Your videos",
                button {
                    class: "side-button",
                    r#type: "button",
                    aria_current: screen() == Screen::Home,
                    onclick: move |_| screen.set(Screen::Home),
                    Icon { glyph: Glyph::Plus }
                    "Add videos"
                }
                if !queue.jobs.is_empty() {
                    ul { class: "side-list",
                        for job in queue.jobs.iter() {
                            SideRow { key: "{job.id.0}", id: job.id }
                        }
                    }
                }
            }
            UpdateCard {}
            button {
                class: "side-button",
                r#type: "button",
                aria_current: screen() == Screen::Settings,
                onclick: move |_| screen.set(Screen::Settings),
                Icon { glyph: Glyph::Sliders }
                "Settings"
            }
        }
    }
}

#[component]
fn SideRow(id: JobId) -> Element {
    let app = use_app();
    let mut screen = app.screen;
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let state = &job.state;
    let name = state.file_name();
    let pausing = *app.pausing.read();
    let tone = match state.phase {
        Phase::Finished => "finished",
        Phase::Failed(_) => "failed",
        Phase::Paused => "paused",
        Phase::Waiting => "waiting",
        _ => "running",
    };

    rsx! {
        li { class: "side-row {tone}", "data-current": screen() == Screen::Job(id),
            button {
                class: "side-pick",
                r#type: "button",
                aria_current: screen() == Screen::Job(id),
                title: "{name}",
                onclick: move |_| screen.set(Screen::Job(id)),
                span { class: "side-name", "{name}" }
                span { class: "side-status tabular",
                    if state.phase == Phase::Finished {
                        Icon { glyph: Glyph::Check }
                    }
                    if matches!(state.phase, Phase::Failed(_)) {
                        Icon { glyph: Glyph::Alert }
                    }
                    if state.phase.is_active() && pausing {
                        "Pausing…"
                    } else {
                        {words::row_status(state, *app.now.read())}
                    }
                }
                if state.phase.is_active() || state.phase == Phase::Paused {
                    Bar { fraction: state.progress(), tone: "plain", label: "Progress" }
                }
            }
            span { class: "side-actions",
                match state.phase {
                    Phase::Paused => rsx! {
                        button {
                            class: "icon-button",
                            r#type: "button",
                            title: "Resume",
                            aria_label: "Resume {name}",
                            onclick: move |_| app.run_now(id),
                            Icon { glyph: Glyph::Play }
                        }
                    },
                    Phase::Failed(_) => rsx! {
                        button {
                            class: "icon-button",
                            r#type: "button",
                            title: "Try again",
                            aria_label: "Try {name} again",
                            onclick: move |_| app.run_now(id),
                            Icon { glyph: Glyph::Retry }
                        }
                    },
                    _ => rsx! {},
                }
                if state.phase.is_active() {
                    button {
                        class: "icon-button",
                        r#type: "button",
                        title: "Pause",
                        aria_label: "Pause {name}",
                        disabled: pausing,
                        onclick: move |_| app.pause(),
                        Icon { glyph: Glyph::Pause }
                    }
                } else {
                    button {
                        class: "icon-button",
                        r#type: "button",
                        title: "Remove from the list",
                        aria_label: "Remove {name} from the list",
                        onclick: move |_| app.remove(id),
                        Icon { glyph: Glyph::Cross }
                    }
                }
            }
        }
    }
}
