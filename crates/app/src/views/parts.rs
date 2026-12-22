//! Small pieces shared by several screens.

use dioxus::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Alert,
    Check,
    Chevron,
    Cross,
    Download,
    Pause,
    Play,
    Plus,
    Retry,
    Sliders,
    Trash,
    Video,
}

impl Glyph {
    fn path(self) -> &'static str {
        match self {
            Self::Alert => "M8 6.2v3M8 11.4v.1M8 2.2 14.2 13H1.8z",
            Self::Check => "m3.5 8.4 3 3 6-6.6",
            Self::Chevron => "m6 3.8 4.2 4.2L6 12.2",
            Self::Cross => "m4.2 4.2 7.6 7.6M11.8 4.2l-7.6 7.6",
            Self::Download => "M8 2.5v7.6M4.8 7.2 8 10.4l3.2-3.2M3 13.3h10",
            Self::Pause => "M5.6 3.6v8.8M10.4 3.6v8.8",
            Self::Play => "M5.2 3.3v9.4L12.6 8z",
            Self::Plus => "M8 3.2v9.6M3.2 8h9.6",
            Self::Retry => "M12.9 8.2A4.9 4.9 0 1 1 11.3 4.4M13 2.6v2.9h-2.9",
            Self::Sliders => "M2.5 5h5.6M11.9 5h1.6M2.5 11h1.6M7.9 11h5.6M10 3.1a1.9 1.9 0 1 1 0 3.8 1.9 1.9 0 0 1 0-3.8zM6 9.1a1.9 1.9 0 1 1 0 3.8 1.9 1.9 0 0 1 0-3.8z",
            Self::Trash => "M3 4.6h10M6.3 4.4V3h3.4v1.4M4.4 4.8l.5 8.2h6.2l.5-8.2",
            Self::Video => "M2.2 4.6c0-.6.4-1 1-1h9.6c.6 0 1 .4 1 1v6.8c0 .6-.4 1-1 1H3.2c-.6 0-1-.4-1-1zM6.7 6.1v3.8L10 8z",
        }
    }
}

#[component]
pub fn Icon(glyph: Glyph) -> Element {
    rsx! {
        svg { class: "icon", view_box: "0 0 16 16", "aria-hidden": "true",
            path { d: glyph.path() }
        }
    }
}

/// The empty strip along the top that moves the window, like a title bar.
#[component]
pub fn DragStrip() -> Element {
    rsx! {
        div {
            class: "drag-strip",
            onmousedown: move |_| dioxus::desktop::window().drag(),
            ondoubleclick: move |_| dioxus::desktop::window().toggle_maximized(),
        }
    }
}

/// A plain progress bar. `tone` is "ja", "en" or "plain".
#[component]
pub fn Bar(fraction: f32, tone: &'static str, label: String) -> Element {
    let percent = (fraction.clamp(0.0, 1.0) * 100.0).round();
    rsx! {
        div {
            class: "bar bar-{tone}",
            role: "progressbar",
            aria_label: label,
            aria_valuemin: "0",
            aria_valuemax: "100",
            aria_valuenow: "{percent}",
            span { style: "transform: scaleX({fraction.clamp(0.0, 1.0)})" }
        }
    }
}

/// Five little blocks, filled up to `value`.
#[component]
pub fn Meter(label: &'static str, value: u8) -> Element {
    rsx! {
        span { class: "meter", role: "img", aria_label: "{label}: {value} out of 5",
            span { class: "meter-label", "{label}" }
            span { class: "meter-dots",
                for i in 1..=5u8 {
                    i { class: if i <= value { "on" } }
                }
            }
        }
    }
}

/// One choice out of a few, side by side.
#[component]
pub fn Segments(
    label: String,
    options: Vec<&'static str>,
    selected: Option<usize>,
    onselect: EventHandler<usize>,
) -> Element {
    rsx! {
        div { class: "segments", role: "radiogroup", aria_label: label,
            for (i, option) in options.into_iter().enumerate() {
                button {
                    r#type: "button",
                    role: "radio",
                    aria_checked: selected == Some(i),
                    onclick: move |_| onselect.call(i),
                    "{option}"
                }
            }
        }
    }
}
