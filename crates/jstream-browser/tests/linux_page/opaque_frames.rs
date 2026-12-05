//! Opaque frames inside a local file page (#2082).
//!
//! CEF names every opaque origin `null`, so the helper judges an opaque initiator by the
//! frames it was made in. A sandboxed frame the file page makes is the page's own and
//! reaches this computer, as the page does; one that a third-party frame inside the page
//! makes is that frame's, and doesn't.
//!
//! The helper is started through a wrapper script that maps the `.test` names to
//! `127.0.0.1` (`--host-resolver-rules`), so the third-party frame has a public name
//! while its server, like every server here, listens on `127.0.0.1`. Chromium counts
//! that server's address as local, so only the request policy can refuse.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jstream_browser::{BrowserBackend, CefBackend, CefConfig, DEFAULT_CSS, PageLocation, PageSpec};
use jstream_media::{FrameSize, Timebase};
use jstream_platform::fake::FakeClock;

/// How long the frames have to report.
const REPORT_TIMEOUT: Duration = Duration::from_secs(60);

/// Paths a server was asked for, in order.
type Asked = Arc<Mutex<Vec<String>>>;

/// Answers every request on `listener` with `body` (as HTML, readable from any origin)
/// and records its path, until the test ends.
fn serve(listener: TcpListener, body: String) -> Asked {
    let asked = Asked::default();
    let log = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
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
            log.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(path);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nAccess-Control-Allow-Origin: *\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    asked
}

fn was_asked(asked: &Asked, path: &str) -> bool {
    asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|p| p == path)
}

fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("its address").port();
    (listener, port)
}

/// A fresh folder for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("jstream-opaque-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp folder");
    // The helper runs as the test's user; the page's folder must be readable to it.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("readable");
    dir
}

/// A script in `dir` that starts the real helper with the `.test` names mapped to
/// `127.0.0.1`.
fn wrapper(dir: &Path) -> PathBuf {
    let helper = std::env::var("JSTREAM_BROWSER_HELPER").expect("JSTREAM_BROWSER_HELPER is set");
    let script = dir.join("helper.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nexec '{helper}' \"$@\" '--host-resolver-rules=MAP *.test 127.0.0.1' \
             --no-proxy-server\n"
        ),
    )
    .expect("the wrapper");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("an executable wrapper");
    script
}

/// A sandboxed frame (scripts only, so opaque) that fetches `target` and tells
/// `report` (`…/reached` or `…/refused`) how that went.
fn sandboxed_fetch(target: &str, report: &str) -> String {
    let script = format!(
        "fetch('{target}').then(() => fetch('{report}/reached'), () => fetch('{report}/refused'));"
    );
    format!(r#"<iframe sandbox="allow-scripts" srcdoc="<script>{script}</script>"></iframe>"#)
}

/// #2082: in a file page, the page's own sandboxed frame reaches this computer, and a
/// sandboxed frame a third-party frame made doesn't: the request policy judges it as
/// the third-party frame.
#[test]
#[ignore = "needs the helper (JSTREAM_BROWSER_HELPER) and CEF's runtime beside it"]
fn an_opaque_frame_a_third_party_frame_makes_in_a_file_page_is_the_third_party_s() {
    let dir = temp_dir("third-party");
    let (target, target_port) = listen();
    let target = serve(target, "pong".into());
    let (third, third_port) = listen();
    let third_url = format!("http://third.test:{third_port}");
    let third = serve(
        third,
        format!(
            "<!doctype html>{}",
            sandboxed_fetch(
                &format!("http://127.0.0.1:{target_port}/from-third-party"),
                &format!("{third_url}/third-party")
            )
        ),
    );
    // The page's own frame reports to the target's server, which it may reach.
    let page = dir.join("index.html");
    std::fs::write(
        &page,
        format!(
            "<!doctype html><html><body>{}<iframe src=\"{third_url}/\"></iframe></body></html>",
            sandboxed_fetch(
                &format!("http://127.0.0.1:{target_port}/from-own"),
                &format!("http://127.0.0.1:{target_port}/own")
            )
        ),
    )
    .expect("the page");
    std::fs::set_permissions(&page, std::fs::Permissions::from_mode(0o644)).expect("readable");
    let backend = CefBackend::new(
        CefConfig {
            helper: wrapper(&dir),
            cache_root: dir.join("cef"),
            log_file: Some(dir.join("cef.log")),
        },
        Arc::new(FakeClock::new(Timebase::MILLIS)),
    );
    backend.use_device(None);
    let opened = backend
        .open(&PageSpec {
            location: PageLocation::File(page),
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
    let reported = |asked: &Asked, prefix: &str| {
        was_asked(asked, &format!("{prefix}/reached"))
            || was_asked(asked, &format!("{prefix}/refused"))
    };
    while !(reported(&target, "/own") && reported(&third, "/third-party")) {
        if Instant::now() >= deadline {
            let log = std::fs::read_to_string(dir.join("cef.log")).unwrap_or_default();
            panic!(
                "no report within {REPORT_TIMEOUT:?}: target {:?}, third party {:?}\nCEF's log:\n{log}",
                target.lock().unwrap_or_else(PoisonError::into_inner),
                third.lock().unwrap_or_else(PoisonError::into_inner),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let denied = opened.denied_requests();
    drop(opened);
    drop(backend);
    assert!(
        was_asked(&target, "/from-own"),
        "the page's own frame reached it"
    );
    assert!(was_asked(&target, "/own/reached"));
    assert!(was_asked(&third, "/third-party/refused"));
    assert!(!was_asked(&target, "/from-third-party"));
    assert!(denied >= 1, "the request policy refused it");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #2082: a third-party frame in a file page can't become a `data:` document (an opaque
/// document with only the file page above it), whether it navigates itself there or a
/// frame from its site makes it `about:blank` and then `data:`. So nothing such a
/// document would run reaches this computer.
#[test]
#[ignore = "needs the helper (JSTREAM_BROWSER_HELPER) and CEF's runtime beside it"]
fn a_third_party_frame_in_a_file_page_cant_become_a_data_document() {
    let dir = temp_dir("become-data");
    let (target, target_port) = listen();
    let target = serve(target, "pong".into());
    let (third, third_port) = listen();
    let third_url = format!("http://third.test:{third_port}");
    // A data: document that would reach the target as `path`. `<\/` keeps its own
    // `</script>` from closing the script it is written in.
    let data = |path: &str| {
        format!("data:text/html,<script>fetch('http://127.0.0.1:{target_port}/{path}');<\\/script>")
    };
    // Three frames from the third party's site, told apart by path: `/self` navigates
    // itself to data: and says so if it is still there afterwards; `/sibling` makes
    // `/victim` (frame 1) about:blank, then data:, and says when it has tried.
    let third = serve(
        third,
        format!(
            "<!doctype html><script>\
             if (location.pathname === '/self') {{\
               setTimeout(() => {{ location = \"{self_data}\"; }}, 500);\
               setTimeout(() => fetch('/self-stayed'), 3000);\
             }} else if (location.pathname === '/sibling') {{\
               const victim = parent.frames[1];\
               setTimeout(() => {{ victim.location = 'about:blank'; }}, 500);\
               setTimeout(() => {{ victim.location = \"{victim_data}\"; }}, 1500);\
               setTimeout(() => fetch('/sibling-done'), 3000);\
             }}</script>",
            self_data = data("from-self"),
            victim_data = data("from-victim"),
        ),
    );
    let page = dir.join("index.html");
    std::fs::write(
        &page,
        format!(
            "<!doctype html><html><body><iframe src=\"{third_url}/self\"></iframe>\
             <iframe src=\"{third_url}/victim\"></iframe>\
             <iframe src=\"{third_url}/sibling\"></iframe></body></html>"
        ),
    )
    .expect("the page");
    std::fs::set_permissions(&page, std::fs::Permissions::from_mode(0o644)).expect("readable");
    let backend = CefBackend::new(
        CefConfig {
            helper: wrapper(&dir),
            cache_root: dir.join("cef"),
            log_file: Some(dir.join("cef.log")),
        },
        Arc::new(FakeClock::new(Timebase::MILLIS)),
    );
    backend.use_device(None);
    let opened = backend
        .open(&PageSpec {
            location: PageLocation::File(page),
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
    let settled =
        |stayed: &str, reached: &str| was_asked(&third, stayed) || was_asked(&target, reached);
    while !(settled("/self-stayed", "/from-self") && settled("/sibling-done", "/from-victim")) {
        if Instant::now() >= deadline {
            let log = std::fs::read_to_string(dir.join("cef.log")).unwrap_or_default();
            panic!(
                "no report within {REPORT_TIMEOUT:?}: target {:?}, third party {:?}\nCEF's log:\n{log}",
                target.lock().unwrap_or_else(PoisonError::into_inner),
                third.lock().unwrap_or_else(PoisonError::into_inner),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // A data: document the sibling made would have run by now.
    std::thread::sleep(Duration::from_secs(1));
    let denied = opened.denied_requests();
    drop(opened);
    drop(backend);
    assert!(
        !was_asked(&target, "/from-self"),
        "a frame that made itself a data: document reached this computer"
    );
    assert!(
        !was_asked(&target, "/from-victim"),
        "a frame its sibling made about:blank, then data:, reached this computer"
    );
    assert!(was_asked(&third, "/self-stayed"), "the frame stayed");
    assert!(denied >= 2, "the request policy refused both");
    let _ = std::fs::remove_dir_all(&dir);
}
