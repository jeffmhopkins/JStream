//! Browser sources in the app: the CEF
//! backend the engine opens `browser` sources' pages in, through the sandboxed browser
//! helper, on the engine's media clock, with pages' frames on a GPU device of the media
//! adapter on Windows and in CPU memory on macOS and 64-bit Linux. With the `cef`
//! feature only; on macOS the helper is in the app bundle's `Contents/MacOS`, beside the
//! app, and on Linux beside the app's executable.
//!
//! Docs: apps/jstream-desktop/README.md#map, docs/DECISIONS.md#D-021, docs/DECISIONS.md#D-055, docs/DECISIONS.md#D-014, docs/DECISIONS.md#D-009

use jstream_browser::{BrowserBackend, CefBackend, CefConfig};
use jstream_platform::MediaClock;
use std::path::Path;
use std::sync::Arc;

/// The browser backend for an engine on `clock`, with CEF's cache under `data` (`cef`)
/// and its log in `data`'s `logs` folder (`cef.log`). The browser helper starts when the
/// first page opens, so a missing helper or missing CEF files fail that source, not the
/// app, which doesn't link CEF.
///
/// `None`, logged, when the helper's folder (the exe's) is unknown: the engine then runs
/// without one and `browser` sources draw nothing. Without the engine's GPU context pages
/// still play their audio, but deliver no frames.
pub fn backend(data: &Path, clock: Arc<dyn MediaClock>) -> Option<Arc<dyn BrowserBackend>> {
    let mut config = match CefConfig::beside_exe(data) {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(%error, "browser sources are off");
            return None;
        }
    };
    config.log_file = Some(data.join("logs").join("cef.log"));
    // The engine hands it its GPU context, on the media adapter,
    // when the host gives it to the engine (`Engine::with_browser`).
    let backend = CefBackend::new(config, clock);
    Some(Arc::new(backend))
}
