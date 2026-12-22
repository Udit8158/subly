//! The Subly app: a window around the engine in `subly-core`.

mod model;
mod platform;
mod state;
mod timeline_shape;
mod views;
mod words;
mod zoom;

use dioxus::desktop::tao::window::Theme;
use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::html::HasFileData;
use dioxus::prelude::*;

use model::Screen;
use state::{use_app_provider, KeyState};
use views::{home::Home, job::JobScreen, settings::SettingsScreen, setup::Setup, sidebar::Sidebar};
use zoom::{use_zoom, Zoom};

const STYLE: &str = include_str!("style.css");

fn main() {
    let config = Config::new()
        .with_window(window())
        .with_menu(menu())
        .with_disable_context_menu(true)
        // In the head rather than the page, so the first frame is styled.
        .with_custom_head(format!("<style>{STYLE}</style>"));
    LaunchBuilder::desktop().with_cfg(config).launch(Root);
}

fn window() -> WindowBuilder {
    // Follows the system unless a developer wants to see the other one.
    let theme = match std::env::var("SUBLY_THEME").as_deref() {
        Ok("dark") => Some(Theme::Dark),
        Ok("light") => Some(Theme::Light),
        _ => None,
    };
    let window = WindowBuilder::new()
        .with_title("Subly")
        .with_theme(theme)
        .with_inner_size(LogicalSize::new(1120.0, 780.0))
        .with_min_inner_size(zoom::smallest_window(1.0));

    #[cfg(target_os = "macos")]
    let window = {
        use dioxus::desktop::tao::platform::macos::WindowBuilderExtMacOS;
        window
            .with_title_hidden(true)
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_traffic_light_inset(dioxus::desktop::LogicalPosition::new(18.0, 20.0))
    };
    window
}

/// The menus a Mac app is expected to have. Edit matters most: without it
/// ⌘V doesn't reach the key field.
#[cfg(target_os = "macos")]
fn menu() -> Option<dioxus::desktop::muda::Menu> {
    use dioxus::desktop::muda::accelerator::{Accelerator, Code, Modifiers};
    use dioxus::desktop::muda::{
        AboutMetadata, Menu, MenuItem, PredefinedMenuItem as Item, Submenu,
    };
    let command = |key| Some(Accelerator::new(Some(Modifiers::SUPER), key));
    let about = AboutMetadata {
        name: Some("Subly".into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    };
    let app = Submenu::with_items(
        "Subly",
        true,
        &[
            &Item::about(None, Some(about)),
            &MenuItem::with_id("check-for-updates", "Check for Updates…", true, None),
            &Item::separator(),
            &Item::hide(None),
            &Item::hide_others(None),
            &Item::show_all(None),
            &Item::separator(),
            &Item::quit(None),
        ],
    )
    .ok()?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &Item::undo(None),
            &Item::redo(None),
            &Item::separator(),
            &Item::cut(None),
            &Item::copy(None),
            &Item::paste(None),
            &Item::select_all(None),
        ],
    )
    .ok()?;
    let view = Submenu::with_items(
        "View",
        true,
        &[
            &MenuItem::with_id("zoom-normal", "Actual Size", true, command(Code::Digit0)),
            &MenuItem::with_id("zoom-in", "Zoom In", true, command(Code::Equal)),
            &MenuItem::with_id("zoom-out", "Zoom Out", true, command(Code::Minus)),
            &Item::separator(),
            &Item::fullscreen(None),
        ],
    )
    .ok()?;
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &Item::minimize(None),
            &Item::maximize(None),
            &Item::separator(),
            &Item::close_window(None),
        ],
    )
    .ok()?;
    window.set_as_windows_menu_for_nsapp();
    Menu::with_items(&[&app, &edit, &view, &window]).ok()
}

#[cfg(not(target_os = "macos"))]
fn menu() -> Option<dioxus::desktop::muda::Menu> {
    None
}

#[component]
fn Root() -> Element {
    let app = use_app_provider();
    use_zoom(app);
    dioxus::desktop::use_muda_event_handler(move |event| match event.id().as_ref() {
        "zoom-in" => app.zoom(Zoom::In),
        "zoom-out" => app.zoom(Zoom::Out),
        "zoom-normal" => app.zoom(Zoom::Normal),
        "check-for-updates" => {
            let mut screen = app.screen;
            screen.set(Screen::Settings);
            app.check_for_update(false);
        }
        _ => {}
    });
    let mut dragging = use_signal(|| false);
    let screen = app.screen.read();

    // The Keychain answers in a moment. Showing the setup screen before then
    // would make it flash by for everyone who is already set up.
    if *app.key.read() == KeyState::Checking && !*app.set_up.read() {
        return rsx! { div { class: "app" } };
    }

    rsx! {
        div {
            class: "app",
            // Both have to be accepted or the drop is refused: "enter" for the
            // moment the veil appears under the pointer, "over" from then on.
            ondragenter: move |e| {
                e.prevent_default();
                dragging.set(true);
            },
            ondragover: move |e| e.prevent_default(),
            ondrop: move |e| {
                e.prevent_default();
                dragging.set(false);
                // Real paths, from the system rather than the page. Empty when
                // something other than files was dropped.
                app.add_files(e.files().iter().map(|f| f.path()).collect());
            },
            if !*app.set_up.read() {
                Setup {}
            } else {
                Sidebar {}
                match *screen {
                    Screen::Home => rsx! { Home {} },
                    Screen::Settings => rsx! { SettingsScreen {} },
                    Screen::Job(id) => rsx! { JobScreen { key: "{id.0}", id } },
                }
            }
            // Always there, shown only during a drag. If it came and went, a
            // drop could land on it just as it is removed, and be lost.
            div {
                class: "drop-veil",
                "data-on": dragging(),
                aria_hidden: !dragging(),
                ondragleave: move |_| dragging.set(false),
                // Never sent during a drag, so one that ended elsewhere.
                onmousemove: move |_| dragging.set(false),
                p { "Drop to add" }
            }
        }
    }
}
