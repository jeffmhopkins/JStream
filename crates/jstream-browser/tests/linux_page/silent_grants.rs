//! What Chromium grants a page without asking the helper (#2108).
//!
//! The helper's permission handler refuses every prompt but local network access, but
//! Chromium answers some permissions itself and never asks it. These tests pin, on the
//! real helper, what a page sees: every permission `navigator.permissions` knows reads
//! `prompt` or `denied` except the ones in [`GRANTED`], Background Fetch is gone, and a
//! page can't write or read the clipboard. A CEF update that grants something new fails
//! here.
//!
//! The page is served over `http` from `127.0.0.1`, a secure context, so the powerful
//! features are on offer at all, and it reports to its own server.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jstream_browser::{BrowserBackend, CefBackend, CefConfig, DEFAULT_CSS, PageLocation, PageSpec};
use jstream_media::{FrameSize, Timebase};
use jstream_platform::fake::FakeClock;

/// How long a page has to report.
const REPORT_TIMEOUT: Duration = Duration::from_secs(60);

/// The permissions a page may read as `granted`, and why each reaches nothing outside
/// the page. Chromium grants these without asking, and the helper can't block them.
const GRANTED: &[&str] = &[
    // The API is gone (`--disable-blink-features=BackgroundFetch`): only the state is left.
    "background-fetch",
    // Writes are refused all the same: a page is never focused (the clipboard test).
    "clipboard-write",
    // Both need input the helper never sends a page.
    "keyboard-lock",
    "pointer-lock",
    // Keeps the display awake while the source is open, nothing more.
    "screen-wake-lock",
    // Cookies between a page's own frames, in a profile kept in memory.
    "storage-access",
];

/// Every permission name the page asks `navigator.permissions` about. A name this
/// Chromium doesn't know is reported as `unsupported` and passes.
const NAMES: &[&str] = &[
    "accelerometer",
    "ambient-light-sensor",
    "background-fetch",
    "background-sync",
    "bluetooth",
    "camera",
    "captured-surface-control",
    "clipboard-read",
    "clipboard-write",
    "display-capture",
    "fullscreen",
    "geolocation",
    "gyroscope",
    "idle-detection",
    "keyboard-lock",
    "local-fonts",
    "local-network",
    "local-network-access",
    "loopback-network",
    "magnetometer",
    "microphone",
    "midi",
    "nfc",
    "notifications",
    "payment-handler",
    "periodic-background-sync",
    "persistent-storage",
    "pointer-lock",
    "push",
    "screen-wake-lock",
    "speaker-selection",
    "storage-access",
    "system-wake-lock",
    "top-level-storage-access",
    "web-app-installation",
    "window-management",
];

/// Serves `body` for `/` and records every other request's path and query, until the
/// test ends.
fn serve(listener: TcpListener, body: String) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            let mut reader = BufReader::new(&mut stream);
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            loop {
                let mut header = String::new();
                match reader.read_line(&mut header) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if header == "\r\n" => break,
                    Ok(_) => {}
                }
            }
            let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
            let reply = if path == "/" { body.as_str() } else { "" };
            if path != "/" {
                log.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(path);
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    asked
}

/// A fresh folder for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("jstream-grants-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp folder");
    dir
}

/// Opens a page running `script` through the real helper, and returns the first
/// report it sends to `/report?…`, decoded.
fn report(name: &str, script: &str) -> String {
    let dir = temp_dir(name);
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("its address").port();
    let asked = serve(
        listener,
        format!(
            "<!doctype html><html><body><script>\
             const report = r => fetch('/report?' + encodeURIComponent(r));\n{script}\
             </script></body></html>"
        ),
    );
    let helper = std::env::var("JSTREAM_BROWSER_HELPER").expect("JSTREAM_BROWSER_HELPER is set");
    let backend = CefBackend::new(
        CefConfig {
            helper: helper.into(),
            cache_root: dir.join("cef"),
            log_file: Some(dir.join("cef.log")),
        },
        Arc::new(FakeClock::new(Timebase::MILLIS)),
    );
    backend.use_device(None);
    let page = backend
        .open(&PageSpec {
            location: PageLocation::Web(format!("http://127.0.0.1:{port}/")),
            size: FrameSize::new(32, 32).expect("a size"),
            fps: 30,
            css: DEFAULT_CSS.into(),
            script: String::new(),
            local_network: false,
            page_api: None,
        })
        .unwrap_or_else(|error| {
            let log = std::fs::read_to_string(dir.join("cef.log")).unwrap_or_default();
            panic!("the page didn't open: {error}\nCEF's log:\n{log}");
        });
    let deadline = Instant::now() + REPORT_TIMEOUT;
    let found = loop {
        let found = asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find_map(|path| path.strip_prefix("/report?").map(decode));
        if let Some(found) = found {
            break found;
        }
        if Instant::now() >= deadline {
            let log = std::fs::read_to_string(dir.join("cef.log")).unwrap_or_default();
            panic!("no report within {REPORT_TIMEOUT:?}\nCEF's log:\n{log}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(page);
    drop(backend);
    let _ = std::fs::remove_dir_all(&dir);
    found
}

/// `text` with its `%XX` escapes undone.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// #2108: no permission reads `granted` to a page but the ones in [`GRANTED`].
#[test]
#[ignore = "needs the helper (JSTREAM_BROWSER_HELPER) and CEF's runtime beside it"]
fn a_page_is_granted_nothing_chromium_doesn_t_ask_about() {
    let names = NAMES
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(",");
    let found = report(
        "permissions",
        &format!(
            "const descriptor = name => name === 'push' ? {{name, userVisibleOnly: true}}\n\
               : name === 'midi' ? {{name, sysex: true}} : {{name}};\n\
             Promise.all([{names}].map(name => navigator.permissions.query(descriptor(name))\n\
               .then(s => name + '=' + s.state, () => name + '=unsupported')))\n\
               .then(states => report(states.join(',') + ',background-fetch-api=' + ('BackgroundFetchManager' in self)));"
        ),
    );
    let mut granted: Vec<&str> = found
        .split(',')
        .filter_map(|entry| entry.strip_suffix("=granted"))
        .collect();
    granted.sort_unstable();
    assert_eq!(granted, GRANTED, "every state: {found}");
    assert!(found.ends_with(",background-fetch-api=false"), "{found}");
}

/// #2108: a page can't write the clipboard, through the async API or `copy`, or read it.
#[test]
#[ignore = "needs the helper (JSTREAM_BROWSER_HELPER) and CEF's runtime beside it"]
fn a_page_can_t_use_the_clipboard() {
    let found = report(
        "clipboard",
        "const settle = p => p.then(() => 'ok', e => 'refused ' + e.name);\n\
         const area = document.createElement('textarea');\n\
         area.value = 'jstream';\n\
         document.body.appendChild(area);\n\
         area.select();\n\
         const copied = document.execCommand('copy');\n\
         Promise.all([\n\
           settle(navigator.clipboard.writeText('jstream')),\n\
           settle(navigator.clipboard.write([new ClipboardItem(\n\
             {'text/plain': new Blob(['jstream'], {type: 'text/plain'})})])),\n\
           settle(navigator.clipboard.readText()),\n\
         ]).then(([text, item, read]) =>\n\
           report('copy=' + copied + ';writeText=' + text + ';write=' + item + ';read=' + read));",
    );
    let mut parts = found.split(';');
    assert_eq!(parts.next(), Some("copy=false"), "{found}");
    for (part, name) in parts.zip(["writeText", "write", "read"]) {
        assert!(
            part.starts_with(&format!("{name}=refused")),
            "{name}: {found}"
        );
    }
}
