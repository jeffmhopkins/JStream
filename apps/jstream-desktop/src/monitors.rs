//! The screens a projector can fill: `list_monitors` answers the machine's monitors, in
//! the order the system lists them, and a projector page that asks for one by its place
//! in that list (`monitor=N` in its query, `jstream-ui`'s `projector.rs`) opens on it.
//!
//! The page reaches the list through `monitors` on `__JSTREAM_DESKTOP__`
//! (`bootstrap.rs`), and the `monitors` capability grants it to the main window only. A
//! projector page's own query is all `shell.rs` reads to place its window. On Windows
//! and macOS it opens on the monitor's top left corner, then fills it when the page asks
//! for full screen. On Linux, where the app runs on Wayland and a client can't place its
//! own window, it is made full screen on that monitor through GTK ([`fill`]), which
//! Wayland honours, because a full-screen request names its output.
//!
//! Docs: apps/jstream-desktop/README.md#map

use serde::Serialize;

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

/// Makes `window` full screen on the monitor at `index` in `list_monitors`' list, on
/// Linux. Tao lists GDK's monitors in GDK's own order, the order GTK's
/// `fullscreen_on_monitor` counts them in, and on Wayland GTK asks the compositor to fill
/// that output (`xdg_toplevel.set_fullscreen`), which it honours where a move would be
/// ignored. Done on the main thread, as every GTK call must be.
#[cfg(all(webview, target_os = "linux"))]
pub(crate) fn fill(window: &tauri::WebviewWindow, index: usize) {
    use gtk::prelude::{GtkWindowExt, WidgetExt};
    let Ok(monitor) = i32::try_from(index) else {
        return;
    };
    let on_main = window.clone();
    let asked = window.run_on_main_thread(move || {
        let filled = on_main.gtk_window().map(|gtk_window| {
            let screen = WidgetExt::screen(&gtk_window);
            match screen {
                Some(screen) => gtk_window.fullscreen_on_monitor(&screen, monitor),
                // No screen yet: full screen on whichever monitor it opens on.
                None => gtk_window.fullscreen(),
            }
        });
        if let Err(error) = filled {
            tracing::warn!(%error, "could not fill a projector's monitor");
        }
    });
    if let Err(error) = asked {
        tracing::warn!(%error, "could not fill a projector's monitor");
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
