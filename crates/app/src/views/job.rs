//! One video: how far along it is, what is happening, and how it ended.

use std::time::Duration;

use dioxus::prelude::*;
use subly_core::event::{ErrorKind, UserError};
use subly_core::job::{human_duration, JobState, Phase, Step, StepStatus};

use super::parts::{Bar, DragStrip, Glyph, Icon};
use super::setup::DownloadProgress;
use super::timeline::{Legend, Timeline};
use super::transcript::{Activity, ChunkPanel, FullTranscript, Live};
use crate::model::{JobId, Screen};
use crate::state::use_app;
use crate::{platform, words};

const BILLING_PAGE: &str = "https://platform.openai.com/settings/organization/billing/overview";

#[component]
pub fn JobScreen(id: JobId) -> Element {
    let app = use_app();
    let mut selected = use_signal(|| None::<usize>);
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let state = &job.state;
    let planned = !state.chunks.is_empty();
    let reading = planned || (state.phase.is_active() && state.duration > 0.0);
    let heard_any = state.line_count() > 0;

    rsx! {
        main { class: "job",
            DragStrip {}
            Header { id }
            if state.phase != Phase::Waiting && (state.phase.is_active() || planned) {
                Steps { steps: state.steps().to_vec() }
            }
            if let Some(notice) = state.notice.as_ref() {
                p { class: "notice", role: "status",
                    Icon { glyph: Glyph::Alert }
                    span { "{notice}" }
                }
            }
            if let Phase::Failed(error) = &state.phase {
                Failed { id, error: error.clone() }
            }
            if state.phase == Phase::Waiting {
                Waiting { id }
            }
            if reading && state.phase != Phase::Waiting {
                Timeline {
                    id,
                    selected: selected(),
                    onselect: move |i| selected.set(Some(i)),
                }
                Legend {}
            }
            div { class: "job-body",
                if let Some(d) = state.download.filter(|_| state.phase.is_active()) {
                    section { class: "pane download",
                        h2 { "Downloading the speech model" }
                        p { "Only needed once. After this it stays on your Mac." }
                        DownloadProgress { done: d.done, total: d.total, bytes_per_second: d.bytes_per_second }
                    }
                } else if planned {
                    match (selected(), &state.phase) {
                        (Some(index), _) => rsx! {
                            ChunkPanel { key: "{index}", id, index, onclose: move |()| selected.set(None) }
                        },
                        (None, Phase::Finished) => rsx! { FullTranscript { id } },
                        (None, Phase::Paused | Phase::Failed(_)) => rsx! {
                            if let Some(index) = state.current_chunk().filter(|_| heard_any) {
                                ChunkPanel { key: "{index}", id, index, onclose: None }
                            }
                        },
                        _ => rsx! { Live { id } },
                    }
                } else if state.phase == Phase::Reading {
                    p { class: "quiet",
                        "Looking for quiet moments to split the audio at, so no word is cut in half."
                    }
                }
            }
            if state.phase != Phase::Waiting {
                Activity { id }
            }
        }
    }
}

#[component]
fn Header(id: JobId) -> Element {
    let app = use_app();
    let mut screen = app.screen;
    let queue = app.queue.read();
    let Some(job) = queue.get(id) else { return rsx! {} };
    let state = &job.state;
    let now = *app.now.read();
    let pausing = *app.pausing.read();
    let running = state.phase.is_active();

    rsx! {
        header { class: "job-header",
            div { class: "job-title",
                h1 { title: "{state.input.display()}", "{state.file_name()}" }
                p { class: "job-headline", role: "status",
                    if state.phase == Phase::Finished {
                        Icon { glyph: Glyph::Check }
                    }
                    if running && pausing {
                        "Pausing after this bit"
                    } else {
                        {headline(state)}
                    }
                }
                if running || state.phase == Phase::Finished {
                    p { class: "job-facts tabular", {facts(state, now).join(" · ")} }
                }
            }
            if running {
                span { class: "job-percent tabular", "aria-hidden": "true", {words::percent(state.progress())} }
                button {
                    class: "button",
                    r#type: "button",
                    disabled: pausing,
                    onclick: move |_| app.pause(),
                    Icon { glyph: Glyph::Pause }
                    if pausing { "Pausing…" } else { "Pause" }
                }
            }
            if state.phase == Phase::Paused {
                span { class: "job-percent tabular", "aria-hidden": "true", {words::percent(state.progress())} }
                button {
                    class: "button primary",
                    r#type: "button",
                    onclick: move |_| app.run_now(id),
                    Icon { glyph: Glyph::Play }
                    "Resume"
                }
            }
            if state.phase == Phase::Finished {
                div { class: "job-actions",
                    if let Some(file) = state.files.first().cloned() {
                        button {
                            class: "button primary",
                            r#type: "button",
                            onclick: move |_| platform::show_in_finder(&file),
                            "Show in Finder"
                        }
                    }
                    button {
                        class: "button",
                        r#type: "button",
                        onclick: {
                            let video = state.input.clone();
                            move |_| platform::open(&video)
                        },
                        "Play video"
                    }
                    button {
                        class: "button",
                        r#type: "button",
                        onclick: move |_| screen.set(Screen::Home),
                        "Add another"
                    }
                }
            }
        }
        if running {
            Bar { fraction: state.progress(), tone: "plain", label: "Overall progress" }
        }
    }
}

fn headline(state: &JobState) -> String {
    match &state.phase {
        Phase::Finished => {
            let names: Vec<String> = state
                .files
                .iter()
                .filter_map(|f| Some(f.file_name()?.to_string_lossy().into_owned()))
                .collect();
            format!("Saved {} next to the video", names.join(" and "))
        }
        Phase::Paused => match (state.chunks_done(), state.chunks.len()) {
            (0, _) => "Paused.".into(),
            (done, all) => format!("Paused. {done} of {all} chunks are finished and kept."),
        },
        // The reason has a panel of its own.
        Phase::Failed(_) if state.progress() < 0.01 => "Couldn't start".into(),
        Phase::Failed(_) => format!("Stopped at {}", words::percent(state.progress())),
        _ => words::headline(state),
    }
}

fn facts(state: &JobState, now: std::time::Instant) -> Vec<String> {
    if state.phase == Phase::Finished {
        let mut facts = vec![words::count(state.line_count(), "line", "lines")];
        if let Some(s) = state.seconds {
            facts.push(format!("took {}", human_duration(Duration::from_secs_f64(s))));
        }
        if state.cost_usd > 0.0 {
            facts.push(format!("{} for translation", words::cost(state.cost_usd)));
        }
        return facts;
    }
    let mut facts = vec![];
    if let Some(left) = state.eta(now) {
        facts.push(words::time_left_sentence(left));
    }
    let elapsed = state.elapsed(now);
    if elapsed.as_secs() > 0 {
        facts.push(format!("{} so far", human_duration(elapsed)));
    }
    if let Some(speed) = state.speed(now) {
        facts.push(if speed < 10.0 {
            format!("{speed:.1}× real time")
        } else {
            format!("{speed:.0}× real time")
        });
    }
    if facts.is_empty() {
        facts.push("Just started".into());
    }
    facts
}

#[component]
fn Steps(steps: Vec<Step>) -> Element {
    rsx! {
        ol { class: "steps", aria_label: "Steps",
            for step in steps {
                StepItem { key: "{step.kind:?}", step }
            }
        }
    }
}

#[component]
fn StepItem(step: Step) -> Element {
    use subly_core::job::StepKind;
    let (name, explained) = words::step_name(step.kind);
    // "3 of 12 chunks" is just "3 of 12" when there is little room.
    let (count, unit) = match step.detail.strip_suffix(" chunks") {
        Some(count) if count.contains(" of ") => (count, " chunks"),
        _ => (step.detail.as_str(), ""),
    };
    let (class, says) = match step.status {
        StepStatus::Pending => ("pending", "not started"),
        StepStatus::Active => ("active", "in progress"),
        StepStatus::Done => ("done", "done"),
    };
    let tone = match step.kind {
        StepKind::Listen => "ja",
        StepKind::Translate => "en",
        _ => "plain",
    };
    // Circumference of the ring is 2π × 7.
    let gap = 43.98 * (1.0 - step.fraction.clamp(0.0, 1.0));
    rsx! {
        li {
            class: "step {class} step-{tone}",
            title: "{explained}",
            aria_label: "{name}: {says}. {step.detail}",
            span { class: "step-mark", "aria-hidden": "true",
                if step.status == StepStatus::Done {
                    Icon { glyph: Glyph::Check }
                } else {
                    svg { view_box: "0 0 18 18",
                        circle { class: "ring-track", cx: "9", cy: "9", r: "7" }
                        if step.status == StepStatus::Active {
                            circle {
                                class: "ring-fill",
                                cx: "9",
                                cy: "9",
                                r: "7",
                                stroke_dasharray: "43.98",
                                stroke_dashoffset: "{gap}",
                            }
                        }
                    }
                }
            }
            span { class: "step-words", "aria-hidden": "true",
                span { class: "step-name", "{name}" }
                span { class: "step-detail tabular",
                    "{count}"
                    span { class: "step-unit", "{unit}" }
                }
            }
        }
    }
}

#[component]
fn Waiting(id: JobId) -> Element {
    let app = use_app();
    let queue = app.queue.read();
    let running = queue.running().map(|j| j.state.file_name());
    let ahead = queue.ahead_of(id);
    let downloading = app.download.read().as_ref().is_some_and(|d| d.is_running());
    rsx! {
        section { class: "pane outcome",
            p {
                match (&running, ahead) {
                    (Some(name), 1) => format!("Starts by itself when {name} is done."),
                    (Some(_), n) => format!("Starts by itself. {n} videos are ahead of it."),
                    (None, _) if downloading => "Starts as soon as the speech model has been downloaded.".into(),
                    (None, _) => "Ready when you are.".into(),
                }
            }
            div { class: "outcome-actions",
                if running.is_none() && !downloading {
                    button {
                        class: "button primary",
                        r#type: "button",
                        onclick: move |_| app.run_now(id),
                        "Start now"
                    }
                }
                button {
                    class: "button",
                    r#type: "button",
                    onclick: move |_| app.remove(id),
                    "Remove"
                }
            }
        }
    }
}

#[component]
fn Failed(id: JobId, error: UserError) -> Element {
    let app = use_app();
    let mut screen = app.screen;
    let detail = error.detail.clone();
    rsx! {
        section { class: "pane outcome failed", role: "alert",
            h2 {
                Icon { glyph: Glyph::Alert }
                "{error.title}"
            }
            p { "{error.hint}" }
            div { class: "outcome-actions",
                match error.kind {
                    ErrorKind::Key => rsx! {
                        button {
                            class: "button primary",
                            r#type: "button",
                            onclick: move |_| screen.set(Screen::Settings),
                            "Update your key"
                        }
                    },
                    ErrorKind::Billing => rsx! {
                        button {
                            class: "button primary",
                            r#type: "button",
                            onclick: move |_| platform::open(BILLING_PAGE),
                            "Open OpenAI billing"
                        }
                    },
                    _ => rsx! {},
                }
                button {
                    class: if matches!(error.kind, ErrorKind::Key | ErrorKind::Billing) { "button" } else { "button primary" },
                    r#type: "button",
                    onclick: move |_| app.run_now(id),
                    "Try again"
                }
            }
            if !error.detail.is_empty() {
                details { class: "error-detail",
                    summary {
                        Icon { glyph: Glyph::Chevron }
                        "Technical details"
                    }
                    pre { "{error.detail}" }
                    button {
                        class: "button small",
                        r#type: "button",
                        onclick: move |_| platform::copy(&detail),
                        "Copy"
                    }
                }
            }
        }
    }
}
