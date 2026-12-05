//! The screens a projector can fill: `list_monitors` answers the machine's monitors, in
//! the order the system lists them (none on Linux, see [`PLACES_WINDOWS`]), and a projector page that asks for one by its place
//! in that list (`monitor=N` in its query, `jstream-ui`'s `projector.rs`) opens on it.
//!
//! The page reaches the list through `monitors` on `__JSTREAM_DESKTOP__`
//! (`bootstrap.rs`), and the `monitors` capability grants it to the main window only. A
//! projector page's own query is all `shell.rs` reads to place its window: it opens on
//! the monitor's top left corner, then fills it when the page asks for full screen.
//!
//! Docs: apps/jstream-desktop/README.md#map

use serde::Serialize;

/// Whether the app can open a window on a monitor of its choosing: not on Linux, where
/// it runs on Wayland and the compositor places windows. There `list_monitors` answers
/// no monitors, so the page offers no choice.
pub const PLACES_WINDOWS: bool = cfg!(not(target_os = "linux"));

/// One monitor, as the page reads it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonitorInfo {
    /// Its name as the system gives it, or `Screen N` when it gives none.
    pub name: String,
    /// Its width and height, in physical pixels.
    pub width: u32,
    /// See `width`.
    pub height: u32,
    /// Whether the system calls it the primary one.
    pub primary: bool,
}

/// The name the page shows for the monitor at `index` (from 0), whose system name is
/// `name`: the name, or `Screen N` (from 1) when it has none.
pub fn name_of(name: Option<&str>, index: usize) -> String {
    match name.map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => format!("Screen {}", index + 1),
    }
}

/// The monitor a projector page's query asks for: `monitor=N`'s `N`, its place in the
/// list `list_monitors` answers. `None` when it names none, or names it badly.
pub fn asked<'a>(
    mut pairs: impl Iterator<Item = (std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>)>,
) -> Option<usize> {
    pairs.find_map(|(key, value)| (key == "monitor").then(|| value.parse().ok()).flatten())
}

/// `list_monitors`: the machine's monitors, in the system's order; empty when it can't
/// list them.
#[cfg(webview)]
#[tauri::command]
pub(crate) fn list_monitors(window: tauri::WebviewWindow) -> Vec<MonitorInfo> {
    // A Wayland client can't place its own window, so the projector would fill the
    // monitor the compositor picks whichever one the menu named: offer none.
    if !PLACES_WINDOWS {
        return Vec::new();
    }
    let primary = window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| *m.position());
    match window.available_monitors() {
        Ok(monitors) => monitors
            .iter()
            .enumerate()
            .map(|(index, monitor)| MonitorInfo {
                name: name_of(monitor.name().map(String::as_str), index),
                width: monitor.size().width,
                height: monitor.size().height,
                primary: primary == Some(*monitor.position()),
            })
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "could not list the monitors");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{asked, name_of};
    use std::borrow::Cow;

    /// `key=value` pairs, as `Url::query_pairs` gives them.
    fn pairs(query: &str) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
        query.split('&').map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (Cow::Borrowed(key), Cow::Borrowed(value))
        })
    }

    #[test]
    fn a_projector_asks_for_a_monitor_by_its_place() {
        assert_eq!(asked(pairs("projector=program&full=1&monitor=1")), Some(1));
        assert_eq!(asked(pairs("projector=program&full=1")), None);
        assert_eq!(asked(pairs("projector=program&monitor=left")), None);
        assert_eq!(asked(pairs("monitor=-1")), None);
    }

    #[test]
    fn a_monitor_without_a_name_is_numbered_from_one() {
        assert_eq!(name_of(Some("DELL U2720Q"), 0), "DELL U2720Q");
        assert_eq!(name_of(Some("  "), 1), "Screen 2");
        assert_eq!(name_of(None, 0), "Screen 1");
    }
}
