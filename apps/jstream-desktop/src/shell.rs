//! The window: a Tauri webview showing the UI from the app's own scheme, with the
//! bootstrap script that hands it the engine, kept on the app's own pages.
//!
//! - The UI is served by [`Ui`] on [`ui::SCHEME`], read from disk at each request.
//! - Navigation is allowed only to pages on that scheme, so no other page is ever
//!   loaded in a webview that runs the bootstrap script. A new window (`window.open`, a
//!   link with a target) opens only for one of the UI's own projector pages
//!   ([`projector`]): a window of the app's own, under the same rules and with the same
//!   script, full screen when the page asks for it, and on the monitor it names
//!   ([`crate::monitors`]). A link to one of the project's own
//!   pages on GitHub, or Cisco's OpenH264 licence ([`links`]), opens in the system
//!   browser instead (through Explorer on Windows, `open` on macOS, `xdg-open` on Linux).
//!   Any other is refused.
//! - It runs on WebView2 on Windows, WKWebView on macOS and WebKitGTK on Linux (the
//!   `webkitgtk` feature).
//! - The page gets the Tauri commands `pick_path` ([`crate::pick`]), `set_network` and
//!   `set_network_announce` ([`crate::network`]), `set_jtunnel`, `set_ptz_controllers`,
//!   `set_ptz_cameras`, `save_screenshot`, `open_saved`, `show_saved`, `set_zoom`,
//!   `list_monitors` and `answer_close`, and no other. `build.rs` declares them to `tauri-build`, and the
//!   capabilities `tauri.conf.json` lists grant them to the main window only, without
//!   `core:default`; a projector is granted none. A test
//!   (`bootstrap::tests::every_invoked_command_is_granted_to_the_page`) fails when a
//!   command the page invokes isn't granted. The UI calls them through the bootstrap
//!   global, and talks to the engine only over the WebSocket API. The scheme's one other
//!   answer is the update check.
//! - Files dragged from the desktop onto the main window are handled by Tauri, not the
//!   page, so the page gets no HTML drop with paths. Each step of the drag (over, drop,
//!   leave) is handed to the page instead as an event with the paths and the pointer's
//!   position in CSS pixels ([`bootstrap::drop_script`]). The app reads no dropped file.
//! - Closing the main window quits the app, closing any projector with it. While the open
//!   project has unsaved changes the close is held and the page asks Save, Don't save or
//!   Cancel first ([`crate::closing`]). When the app exits, the host stops: the server
//!   closes its connections and the engine stops, each step against a deadline and logged
//!   with how long it took (`Host::stop`).
//!
//! Docs: apps/jstream-desktop/README.md#map

use crate::bootstrap::{self, DropKind};
use crate::host::Host;
use crate::links;
use crate::ui::{self, Ui};
use crate::updates;
use anyhow::Context;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::http::{Response, StatusCode};
use tauri::webview::{NewWindowFeatures, NewWindowResponse};
use tauri::{
    AppHandle, DragDropEvent, Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder,
    WindowEvent, Wry,
};

/// The window's label.
const MAIN: &str = "main";

/// The query key of the UI's projector pages (`jstream-ui`'s `projector.rs`).
const PROJECTOR: &str = "projector";

/// The URL the window opens: the UI's index on the app's scheme.
fn start_url() -> anyhow::Result<Url> {
    let url = if cfg!(windows) {
        format!("http://{}.localhost/", ui::SCHEME)
    } else {
        format!("{}://localhost/", ui::SCHEME)
    };
    Url::parse(&url).context("the start URL")
}

/// Whether `url` is one of the app's own pages, the only ones the window may show.
fn is_app_page(url: &Url) -> bool {
    match start_url() {
        Ok(start) => {
            url.scheme() == start.scheme()
                && url.host_str() == start.host_str()
                && url.port_or_known_default() == start.port_or_known_default()
        }
        Err(_) => false,
    }
}

/// What a new window for `url` is: `None` when it isn't one of the UI's projector
/// pages, and refused; otherwise whether the page asks to fill the screen, and the
/// monitor it asks for by its place in `list_monitors`' list ([`crate::monitors`]).
fn projector(url: &Url) -> Option<(bool, Option<usize>)> {
    if !is_app_page(url) {
        return None;
    }
    let mut pairs = url.query_pairs();
    pairs.clone().any(|(key, _)| key == PROJECTOR).then(|| {
        let monitor = crate::monitors::asked(pairs);
        (
            pairs.any(|(key, value)| key == "full" && value == "1"),
            monitor,
        )
    })
}

/// Whether a webview may navigate to `url`: the UI's own pages, and, for a projector
/// window, the blank page it starts on before the page it was opened for.
fn allowed(url: &Url, blank: bool) -> bool {
    let allowed = is_app_page(url) || (blank && url.as_str() == "about:blank");
    if !allowed {
        tracing::warn!(scheme = url.scheme(), "navigation away from the UI refused");
    }
    allowed
}

/// Whether `url` is a projector page asking for its window to close
/// ([`ui::CLOSE_PROJECTOR`]).
fn closes_projector(url: &Url) -> bool {
    is_app_page(url) && url.path() == ui::CLOSE_PROJECTOR
}

/// Opens `url`, one [`links::opens_in_browser`] accepts, in the system browser:
/// Explorer hands an `https` URL to the default browser on Windows, and `xdg-open` (the
/// desktop's handler, found on `PATH`) on Linux. The URL is one argument, never parsed
/// by a shell.
fn open_in_browser(url: &Url) {
    #[cfg(windows)]
    let opener = std::env::var_os("SystemRoot")
        .map(|root| std::path::Path::new(&root).join("explorer.exe"))
        .unwrap_or_else(|| "explorer.exe".into());
    #[cfg(target_os = "macos")]
    let opener = std::path::PathBuf::from("/usr/bin/open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let opener = std::path::PathBuf::from("xdg-open");
    match std::process::Command::new(opener).arg(url.as_str()).spawn() {
        // Waited for on a thread of its own, so the opener doesn't linger as a zombie
        // (`xdg-open` and Explorer exit once they have handed the URL over).
        Ok(mut child) => {
            let reaped = std::thread::Builder::new()
                .name("jstream-link-opener".into())
                .spawn(move || {
                    let _ = child.wait();
                });
            if let Err(error) = reaped {
                tracing::warn!(%error, "could not wait for the link opener");
            }
        }
        Err(error) => tracing::warn!(%error, "could not open a link in the browser"),
    }
}

/// Opens the projector window `window.open` asked for (`url`, `features`), opens a link
/// to one of the project's pages in the system browser, or refuses it. A projector
/// starts blank, as a window handed to the opener must, then shows `url`. It keeps
/// its profile in `profile` as the main window does, so both share one. Its page closes
/// it by navigating to [`ui::CLOSE_PROJECTOR`], which closes the native window instead
/// (#2044): a page's own `window.close()` ends only the page on WebView2.
fn open_projector(
    app: &AppHandle<Wry>,
    script: Option<&str>,
    profile: Option<&std::path::Path>,
    url: &Url,
    features: NewWindowFeatures,
) -> NewWindowResponse<Wry> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if url.scheme() == "https" && links::opens_in_browser(url.as_str()) {
        open_in_browser(url);
        return NewWindowResponse::Deny;
    }
    let Some((full, monitor)) = projector(url) else {
        tracing::warn!(scheme = url.scheme(), "a new window refused");
        return NewWindowResponse::Deny;
    };
    let label = format!("projector-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let Ok(blank) = Url::parse("about:blank") else {
        return NewWindowResponse::Deny;
    };
    // The monitor the page asks for: on Windows and macOS the window opens on its top
    // left corner and fills it once there, since a window built full screen fills the
    // monitor it opens on; on Linux GTK fills that monitor ([`place`]).
    let on = monitor.and_then(|n| Some((n, app.available_monitors().ok()?.into_iter().nth(n)?)));
    let closer = app.clone();
    let own = label.clone();
    let mut window = WebviewWindowBuilder::new(app, label, WebviewUrl::External(blank))
        .window_features(features)
        .title("JStream projector")
        .min_inner_size(160.0, 90.0)
        .fullscreen(full && on.is_none())
        .on_navigation(move |url| {
            if closes_projector(url) {
                // Closed from another thread, so the close is posted to the event loop
                // rather than run inside the webview's own navigation callback.
                let closer = closer.clone();
                let own = own.clone();
                tauri::async_runtime::spawn(async move {
                    let closed = closer.get_webview_window(&own).map(|window| window.close());
                    if !matches!(closed, Some(Ok(()))) {
                        tracing::warn!(window = %own, "a projector asked to close but did not");
                    }
                });
                return false;
            }
            allowed(url, true)
        })
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .on_document_title_changed(|window, title| {
            let _set = window.set_title(&title);
        });
    if let Some(script) = script {
        window = window.initialization_script(script);
    }
    if let Some(profile) = profile {
        window = window.data_directory(profile.to_path_buf());
    }
    match window.build() {
        Ok(window) => {
            if let Some((index, monitor)) = on {
                place(&window, index, &monitor, full);
            }
            NewWindowResponse::Create { window }
        }
        Err(error) => {
            tracing::warn!(%error, "could not open a projector window");
            NewWindowResponse::Deny
        }
    }
}

/// Puts a projector on the monitor at `index` in `list_monitors`' list, `monitor`, and
/// fills it when `full`: moved to its top left corner, then made full screen there.
#[cfg(not(target_os = "linux"))]
fn place(window: &tauri::WebviewWindow, index: usize, monitor: &tauri::Monitor, full: bool) {
    let _ = index;
    let placed = window
        .set_position(*monitor.position())
        .and_then(|()| window.set_fullscreen(full));
    if let Err(error) = placed {
        tracing::warn!(%error, "could not move a projector to its monitor");
    }
}

/// On Linux a Wayland client can't move its own window, so a projector is only made
/// full screen on the monitor ([`crate::monitors::fill`]); one that isn't full screen
/// opens where the compositor puts it.
#[cfg(target_os = "linux")]
fn place(window: &tauri::WebviewWindow, index: usize, monitor: &tauri::Monitor, full: bool) {
    let _ = monitor;
    if full {
        crate::monitors::fill(window, index);
    }
}

/// The dragged paths the page can hold: a path that isn't UTF-8 is left out, as a
/// picked one is (`pick.rs`).
fn utf8_paths(paths: Vec<PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .filter_map(|path| {
            path.into_os_string()
                .into_string()
                .inspect_err(|_| tracing::warn!("a dragged path is not UTF-8, so it is left out"))
                .ok()
        })
        .collect()
}

/// Tells the page in window `label` a step of a drag of files over it
/// ([`bootstrap::drop_script`]). Tauri's native drag handling means the webview gets no
/// HTML drop with paths, so this is how a panel learns of one. `dragged` keeps the
/// paths from the drag's start, as Tauri names them only then and at the drop.
fn forward_drag(app: &AppHandle<Wry>, label: &str, drag: DragDropEvent, dragged: &mut Vec<String>) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    // Only WebView2 reports physical pixels (`bootstrap::css_position`).
    let scale = if cfg!(windows) {
        window.scale_factor().unwrap_or(1.0)
    } else {
        1.0
    };
    let (kind, position) = match drag {
        DragDropEvent::Enter { paths, position } => {
            *dragged = utf8_paths(paths);
            (DropKind::Over, Some(position))
        }
        DragDropEvent::Over { position } => (DropKind::Over, Some(position)),
        DragDropEvent::Drop { paths, position } => {
            *dragged = utf8_paths(paths);
            (DropKind::Drop, Some(position))
        }
        DragDropEvent::Leave => (DropKind::Leave, None),
        _ => return,
    };
    let (x, y) = position.map_or((0.0, 0.0), |p| bootstrap::css_position(p.x, p.y, scale));
    let script = bootstrap::drop_script(kind, dragged, x, y);
    if kind != DropKind::Over {
        dragged.clear();
    }
    if let Err(error) = window.eval(script) {
        tracing::warn!(%error, "could not tell the page about a file drag");
    }
}

/// A scheme reply as the response the webview takes. A builder failure is an empty 500.
fn http_response(reply: ui::Reply) -> Response<Vec<u8>> {
    let mut response =
        Response::builder().status(StatusCode::from_u16(reply.status).unwrap_or(StatusCode::OK));
    for (name, value) in reply.headers {
        response = response.header(name, value);
    }
    response.body(reply.body).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not build a UI response");
        let mut empty = Response::new(Vec::new());
        *empty.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        empty
    })
}

/// Runs the app until its window closes: `ui` serves the pages, `script` (if the
/// engine started) hands them the engine, `host` is stopped on exit, and
/// `network_file` is where `set_network` saves "Allow devices on my network" (and
/// `set_network_announce` "Let devices find JStream on my network"),
/// `jtunnel_file` where `set_jtunnel` saves "Receive from JTunnel senders", and
/// `ptz_file` where `set_ptz_controllers` saves "Accept a PTZ controller", whose open
/// endpoints `ptz_controllers` holds until exit, and `ptz_cameras_file` where
/// `set_ptz_cameras` saves "Control PTZ cameras" and applies it to the engine.
/// `profile`, when set, is the folder every window's webview keeps its profile in
/// (`folders::webview_profile`); otherwise the platform's default.
#[allow(
    clippy::too_many_arguments,
    reason = "one per setting the window saves, and the controllers it holds"
)]
pub fn run(
    ui: Ui,
    script: Option<String>,
    host: Option<Host>,
    network_file: Option<PathBuf>,
    jtunnel_file: Option<PathBuf>,
    ptz_file: Option<PathBuf>,
    ptz_controllers: Option<jstream_core::PtzControllers>,
    ptz_cameras_file: Option<PathBuf>,
    profile: Option<PathBuf>,
) -> anyhow::Result<()> {
    if let Some(profile) = &profile {
        tracing::info!(
            profile = %profile.display(),
            "the webview keeps its profile in the data folder"
        );
    }
    let start = start_url()?;
    let mut builder = tauri::Builder::default()
        .manage(crate::folders::Saved::default())
        .manage(crate::closing::Guard::new(
            host.as_ref().map(Host::engine).unwrap_or_default(),
        ));
    if let Some(file) = network_file {
        let live = host.as_ref().map(|host| {
            let (switch, runtime) = host.network_switch();
            crate::network::Live {
                switch,
                runtime,
                token_file: file.parent().unwrap_or(&file).join(crate::host::TOKEN_FILE),
            }
        });
        builder = builder.manage(crate::network::Setting { file, live });
    }
    if let Some(path) = jtunnel_file {
        let engine = host.as_ref().map(Host::engine).unwrap_or_default();
        builder = builder.manage(crate::jtunnel::File { path, engine });
    }
    if let Some(file) = ptz_file {
        builder = builder.manage(crate::ptz::File(file));
    }
    if let Some(path) = ptz_cameras_file {
        let engine = host.as_ref().map(Host::engine).unwrap_or_default();
        builder = builder.manage(crate::ptz_cameras::File { path, engine });
    }
    let app = builder
        .invoke_handler(tauri::generate_handler![
            crate::pick::pick_path,
            crate::network::set_network,
            crate::network::set_network_announce,
            crate::jtunnel::set_jtunnel,
            crate::ptz::set_ptz_controllers,
            crate::ptz_cameras::set_ptz_cameras,
            crate::screenshots::save_screenshot,
            crate::screenshots::open_saved,
            crate::screenshots::show_saved,
            crate::zoom::set_zoom,
            crate::monitors::list_monitors,
            crate::closing::answer_close
        ])
        // Asynchronous so the update check's request to GitHub doesn't block the
        // window. File requests are answered on this call, as they were before.
        .register_asynchronous_uri_scheme_protocol(
            ui::SCHEME,
            move |_context, request, responder| {
                let method = request.method().as_str().to_owned();
                let path = request.uri().path().to_owned();
                if updates::handles(&method, &path) {
                    std::thread::spawn(move || responder.respond(http_response(updates::reply())));
                    return;
                }
                let reply = ui.respond(&method, &path, ui::new_nonce);
                responder.respond(http_response(reply));
            },
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let projector_script = script.clone();
            let projector_profile = profile.clone();
            let mut window =
                WebviewWindowBuilder::new(app, MAIN, WebviewUrl::CustomProtocol(start))
                    .title("JStream")
                    .inner_size(1280.0, 800.0)
                    .min_inner_size(640.0, 400.0)
                    .on_navigation(|url| allowed(url, false))
                    .on_new_window(move |url, features| {
                        open_projector(
                            &handle,
                            projector_script.as_deref(),
                            projector_profile.as_deref(),
                            &url,
                            features,
                        )
                    });
            if let Some(script) = &script {
                window = window.initialization_script(script);
            }
            if let Some(profile) = &profile {
                window = window.data_directory(profile.clone());
            }
            window.build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .context(if cfg!(windows) {
            "could not create the window (is WebView2 installed?)"
        } else {
            "could not create the window (is there a display, and WebKitGTK 4.1?)"
        })?;
    let mut host = host;
    let mut ptz_controllers = ptz_controllers;
    // The paths of the drag over the main window: Tauri names them only when it enters.
    let mut dragged: Vec<String> = Vec::new();
    app.run(move |app, event| match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::DragDrop(drag),
            ..
        } if label == MAIN => forward_drag(app, &label, drag, &mut dragged),
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } => {
            tracing::info!(window = %label, "shutdown: a window was asked to close");
            // Unsaved changes: the window stays, and the page asks what to do with them.
            if label == MAIN && app.state::<crate::closing::Guard>().hold() {
                api.prevent_close();
                let asked = app
                    .get_webview_window(&label)
                    .map(|window| window.eval(bootstrap::close_script()));
                if !matches!(asked, Some(Ok(()))) {
                    tracing::warn!(
                        "could not ask the page about unsaved changes; the next close goes ahead"
                    );
                }
            }
        }
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::Destroyed,
            ..
        } => {
            tracing::info!(window = %label, "a window closed");
            // Closing the main window quits the app, projectors and all: a projector
            // left open would otherwise keep it running with no way back to the
            // controls (#1564).
            if label == MAIN {
                app.exit(0);
            }
        }
        RunEvent::ExitRequested { .. } => tracing::info!("shutdown: the app is exiting"),
        RunEvent::Exit => {
            let started = std::time::Instant::now();
            // The endpoints close first, ending their sessions and so their drives.
            if ptz_controllers.take().is_some() {
                tracing::info!(
                    ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    "shutdown: the PTZ controller endpoints closed"
                );
            }
            if let Some(host) = host.take() {
                host.stop();
            }
            tracing::info!("shutdown: done; the process ends");
        }
        _ => {}
    });
    Ok(())
}
