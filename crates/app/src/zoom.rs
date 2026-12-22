//! Making everything on screen larger or smaller.

use dioxus::desktop::LogicalSize;
use dioxus::prelude::*;

use crate::state::App;

/// In percent. Beyond these the window has no room left, or nothing is legible.
pub const LEVELS: [u16; 6] = [80, 90, 100, 110, 125, 150];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    Normal,
}

pub fn step(current: u16, change: Zoom) -> u16 {
    match change {
        Zoom::In => LEVELS.into_iter().find(|l| *l > current).unwrap_or(LEVELS[LEVELS.len() - 1]),
        Zoom::Out => LEVELS.into_iter().rev().find(|l| *l < current).unwrap_or(LEVELS[0]),
        Zoom::Normal => 100,
    }
}

/// Reports zoom keys wherever the focus is. The menu shows the same shortcuts,
/// but only knows "=", while people press "+" with or without Shift. Keys that
/// are handled here never reach the menu, so nothing happens twice.
const KEYS: &str = r#"
    const steps = { "+": 1, "=": 1, "-": -1, "_": -1, "0": 0 };
    document.addEventListener("keydown", (e) => {
        if (!e[MODIFIER] || e.altKey || !(e.key in steps)) return;
        e.preventDefault();
        dioxus.send(steps[e.key]);
    });
    await new Promise(() => {});
"#;

/// The smallest window everything still fits in. Zooming in needs more room.
pub fn smallest_window(zoom: f64) -> LogicalSize<f64> {
    LogicalSize::new((700.0 * zoom).max(860.0), (500.0 * zoom).max(600.0))
}

/// Draw at the chosen size, and listen for the keys.
pub fn use_zoom(app: App) {
    let percent =
        use_memo(move || app.settings.read().zoom.clamp(LEVELS[0], LEVELS[LEVELS.len() - 1]));
    use_effect(move || {
        let zoom = f64::from(percent()) / 100.0;
        let window = dioxus::desktop::window();
        window.set_zoom_level(zoom);
        let smallest = smallest_window(zoom);
        window.set_min_inner_size(Some(smallest));
        let now = window.inner_size().to_logical::<f64>(window.scale_factor());
        if now.width < smallest.width || now.height < smallest.height {
            window.set_inner_size(LogicalSize::new(
                now.width.max(smallest.width),
                now.height.max(smallest.height),
            ));
        }
    });
    use_future(move || async move {
        let modifier = if cfg!(target_os = "macos") { r#""metaKey""# } else { r#""ctrlKey""# };
        let mut keys = document::eval(&KEYS.replace("MODIFIER", modifier));
        while let Ok(key) = keys.recv::<i8>().await {
            app.zoom(match key {
                1 => Zoom::In,
                -1 => Zoom::Out,
                _ => Zoom::Normal,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_zoom_still_fits_a_small_laptop() {
        assert_eq!(smallest_window(1.0), LogicalSize::new(860.0, 600.0));
        let largest = smallest_window(1.5);
        assert!(largest.width <= 1280.0 && largest.height <= 760.0, "{largest:?}");
    }

    #[test]
    fn steps_through_the_levels_and_stops_at_the_ends() {
        assert_eq!(step(100, Zoom::In), 110);
        assert_eq!(step(100, Zoom::Out), 90);
        assert_eq!(step(150, Zoom::In), 150);
        assert_eq!(step(80, Zoom::Out), 80);
        assert_eq!(step(125, Zoom::Normal), 100);
        // A number from a hand-edited settings file.
        assert_eq!(step(117, Zoom::In), 125);
        assert_eq!(step(117, Zoom::Out), 110);
        assert_eq!(step(900, Zoom::Out), 150);
    }
}
