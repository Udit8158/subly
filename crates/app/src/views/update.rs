//! Telling the user about a new version, and installing it.

use dioxus::prelude::*;
use subly_core::update::{current_version, DOWNLOAD_PAGE};

use super::parts::Bar;
use crate::platform;
use crate::state::{use_app, UpdateState};
use crate::words;

/// Sits above Settings in the sidebar, only when there is something to say.
#[component]
pub fn UpdateCard() -> Element {
    let app = use_app();
    let state = app.update.read().clone();
    let working = app.queue.read().running().is_some();

    let (title, detail) = match &state {
        UpdateState::Unknown
        | UpdateState::Checking
        | UpdateState::Newest
        | UpdateState::CheckFailed(_) => return rsx! {},
        UpdateState::Available(u) => ("Update available".into(), format!("Subly {}", u.version)),
        UpdateState::Downloading(u, done) => {
            (format!("Downloading… {}", words::percent(*done)), format!("Subly {}", u.version))
        }
        UpdateState::Ready(u, _) if working => {
            (format!("Subly {} is ready", u.version), "Restart once this video is done.".into())
        }
        UpdateState::Ready(u, _) => (
            format!("Subly {} is ready", u.version),
            "Restarting clears the list. Finished work is kept.".into(),
        ),
        UpdateState::Installing(u) => ("Installing…".into(), format!("Subly {}", u.version)),
        UpdateState::Failed(_, error, _) => (error.title.clone(), error.hint.clone()),
    };

    rsx! {
        div { class: "update-card", role: "status",
            span { class: "update-title tabular", "{title}" }
            span { class: "update-detail", "{detail}" }
            match state {
                UpdateState::Available(_) => rsx! {
                    button {
                        class: "button primary small",
                        r#type: "button",
                        onclick: move |_| app.start_update(),
                        "Update"
                    }
                },
                UpdateState::Downloading(_, done) => rsx! {
                    Bar { fraction: done, tone: "plain", label: "Update download" }
                },
                UpdateState::Ready(..) => rsx! {
                    button {
                        class: "button primary small",
                        r#type: "button",
                        disabled: working,
                        onclick: move |_| app.install_update(),
                        "Restart to update"
                    }
                },
                UpdateState::Failed(_, _, Some(file)) => rsx! {
                    button {
                        class: "button small",
                        r#type: "button",
                        onclick: move |_| platform::open(&file),
                        "Open the download"
                    }
                },
                UpdateState::Failed(..) => rsx! {
                    button {
                        class: "button small",
                        r#type: "button",
                        onclick: move |_| app.start_update(),
                        "Try again"
                    }
                },
                _ => rsx! {},
            }
        }
    }
}

/// The version and a way to ask by hand, at the end of Settings.
#[component]
pub fn VersionRow() -> Element {
    let app = use_app();
    let state = app.update.read();
    let answer = match &*state {
        UpdateState::Unknown => "Subly looks for a new version once a day.".into(),
        UpdateState::Checking => "Checking…".into(),
        UpdateState::Newest => "You have the newest version.".into(),
        UpdateState::CheckFailed(error) => format!("{} {}", error.title, error.hint),
        UpdateState::Available(u) => format!("Subly {} is available.", u.version),
        UpdateState::Downloading(u, _) => format!("Downloading Subly {}.", u.version),
        UpdateState::Ready(u, _) => format!("Subly {} is downloaded.", u.version),
        UpdateState::Installing(u) => format!("Installing Subly {}.", u.version),
        UpdateState::Failed(_, error, _) => format!("{} {}", error.title, error.hint),
    };
    rsx! {
        div { class: "version-row",
            span { class: "toggle-words",
                span { class: "toggle-title", "Subly {current_version()}" }
                span { class: "toggle-detail", role: "status", "{answer}" }
            }
            match &*state {
                UpdateState::Available(_) => rsx! {
                    button {
                        class: "button primary",
                        r#type: "button",
                        onclick: move |_| app.start_update(),
                        "Update"
                    }
                },
                UpdateState::Unknown | UpdateState::Checking | UpdateState::Newest | UpdateState::CheckFailed(_) => rsx! {
                    button {
                        class: "button",
                        r#type: "button",
                        disabled: *state == UpdateState::Checking,
                        onclick: move |_| app.check_for_update(false),
                        "Check for updates"
                    }
                },
                _ => rsx! {},
            }
        }
        button {
            class: "link small-print",
            r#type: "button",
            onclick: move |_| platform::open(DOWNLOAD_PAGE),
            "See what's in the newest version"
        }
    }
}
