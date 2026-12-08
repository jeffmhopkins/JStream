//! A page granted the page API runs alone in its renderer process (#2079).
//!
//! A compromised renderer holds whatever every page in it was granted, so a granted
//! page gets a request context of its own, and Chromium never puts pages of two request
//! contexts in one renderer. This shows it on the real helper, started with
//! `--renderer-process-limit=1` so Chromium shares one renderer among every page it may:
//! each page paints a new frame every frame, and the helper's renderers are killed one
//! at a time until the first page stops. Two pages from one origin stop together, so
//! the check sees a shared renderer; with the second page granted, it keeps painting.
//!
//! The renderers are found in `/proc`: the processes the sandboxed zygote's own zygote
//! forked, below the helper, which carries a switch of the test's own. Linux only.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jstream_browser::{
    BrowserBackend, BrowserPage, CefBackend, CefConfig, DEFAULT_CSS, PageApi, PageLocation,
    PageSpec,
};
use jstream_media::{FrameSize, Timebase};
use jstream_platform::fake::FakeClock;

/// How long a page has to paint, and the renderers to settle.
const TIMEOUT: Duration = Duration::from_secs(60);
/// How long a page must go without a new frame before it counts as stopped for good.
const SETTLE: Duration = Duration::from_secs(3);

/// A page that paints a slightly different red every frame, so a page still painting
/// is told from one whose renderer is gone.
const RED: &str = r##"<!doctype html><html><body style="background:#ff0000"><script>
let on = false;
(function tick() {
  on = !on;
  document.body.style.background = on ? "#ff0000" : "#fe0000";
  requestAnimationFrame(tick);
})();
</script></body></html>"##;

/// A process's parent and command line, from `/proc`.
fn process(pid: u32) -> Option<(u32, Vec<String>)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name, in parentheses, may hold spaces: the fields after it are plain.
    let after = &stat[stat.rfind(')')? + 2..];
    let parent = after.split(' ').nth(1)?.parse().ok()?;
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args = cmdline
        .split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    Some((parent, args))
}

/// Every process on the machine, as pid, parent and command line.
type Processes = Vec<(u32, u32, Vec<String>)>;

/// The machine's processes, and the pids from the one whose command line holds `tag`
/// down (the helper and everything it started).
fn helper_processes(tag: &str) -> (Processes, Vec<u32>) {
    let all: Processes = std::fs::read_dir("/proc")
        .expect("/proc")
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .filter_map(|pid| process(pid).map(|(parent, args)| (pid, parent, args)))
        .collect();
    let roots = all
        .iter()
        .filter(|(_, _, args)| args.iter().any(|a| a == tag))
        .map(|(pid, _, _)| *pid)
        .collect();
    let below = descendants(&all, roots);
    (all, below)
}

/// `roots` and every process below them.
fn descendants(all: &Processes, roots: Vec<u32>) -> Vec<u32> {
    let mut below = roots;
    let mut at = 0;
    while at < below.len() {
        let parent = below[at];
        below.extend(
            all.iter()
                .filter(|(_, p, _)| *p == parent)
                .map(|(pid, _, _)| *pid),
        );
        at += 1;
    }
    below
}

/// Every process from the one whose command line holds `tag` down, as `pid<parent
/// type`, for a failure message.
fn tree(tag: &str) -> String {
    let (all, below) = helper_processes(tag);
    all.iter()
        .filter(|(pid, _, _)| below.contains(pid))
        .map(|(pid, parent, args)| {
            let kind = args
                .iter()
                .find_map(|a| a.strip_prefix("--type="))
                .unwrap_or("browser");
            let sandboxed = if args.iter().any(|a| a == "--no-zygote-sandbox") {
                "-unsandboxed"
            } else {
                ""
            };
            format!("{pid}<{parent} {kind}{sandboxed}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The renderer processes below the process whose command line holds `tag`.
fn renderers(tag: &str) -> Vec<u32> {
    let (all, below) = helper_processes(tag);
    // The sandboxed zygote (the one without `--no-zygote-sandbox`) starts one or more
    // zygotes inside the sandbox (how many depends on the sandbox the machine gives it),
    // and the innermost forks the renderers. They all keep the zygote's command line, so
    // the renderers are told apart as the processes below it with none of their own.
    let zygote = |pid: &u32, args: &[String]| {
        below.contains(pid)
            && args.iter().any(|a| a == "--type=zygote")
            && !args.iter().any(|a| a == "--no-zygote-sandbox")
    };
    let outer: Vec<u32> = all
        .iter()
        .filter(|(pid, parent, args)| {
            zygote(pid, args) && !all.iter().any(|(p, _, a)| p == parent && zygote(p, a))
        })
        .map(|(pid, _, _)| *pid)
        .collect();
    let inside = descendants(&all, outer.clone());
    inside
        .into_iter()
        .filter(|pid| !outer.contains(pid) && !all.iter().any(|(_, p, _)| p == pid))
        .collect()
}

/// A script in `dir` that starts the real helper with one renderer process wanted, and
/// `tag` on its command line.
fn wrapper(dir: &Path, tag: &str) -> PathBuf {
    let helper = std::env::var("JSTREAM_BROWSER_HELPER").expect("JSTREAM_BROWSER_HELPER is set");
    let script = dir.join("helper.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nexec '{helper}' \"$@\" --renderer-process-limit=1 '{tag}'\n"),
    )
    .expect("the wrapper");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("an executable wrapper");
    script
}

/// Serves [`RED`] on `127.0.0.1` until the test ends, and returns its URL.
fn serve_red() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("the stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{RED}",
                RED.len()
            );
        }
    });
    format!("http://127.0.0.1:{port}/")
}

/// Whether `page` is still painting: its frame changes within half a second.
fn painting(page: &dyn BrowserPage) -> bool {
    painting_within(page, Duration::from_millis(500))
}

/// Whether `page`'s frame changes within `window`. A live page on a loaded machine (the
/// suite runs its tests in parallel) can go half a second without a new frame, so a
/// page is called stopped for good only after a longer look.
fn painting_within(page: &dyn BrowserPage, window: Duration) -> bool {
    let pixel = || {
        page.cpu_frame()
            .map(|frame| frame.planes()[0].data()[..4].to_vec())
    };
    let before = pixel();
    let until = Instant::now() + window;
    while Instant::now() < until {
        if pixel() != before {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Opens `url` in two pages, the second granted the page API when `grant`, then kills
/// renderers one at a time until a page stops painting, and returns whether both
/// stopped together (whether they shared that renderer), with what it saw on the way.
fn share_a_renderer(url: &str, grant: bool) -> (bool, String) {
    let name = if grant { "granted" } else { "plain" };
    let dir = std::env::temp_dir().join(format!("jstream-isolation-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp folder");
    let tag = format!("--jstream-isolation-test={}", dir.display());
    let backend = CefBackend::new(
        CefConfig {
            helper: wrapper(&dir, &tag),
            cache_root: dir.join("cef"),
            log_file: Some(dir.join("cef.log")),
        },
        Arc::new(FakeClock::new(Timebase::MILLIS)),
    );
    backend.use_device(None);
    let open = |page_api| {
        backend
            .open(&PageSpec {
                location: PageLocation::web(url).expect("a web location"),
                size: FrameSize::new(32, 32).expect("a size"),
                fps: 30,
                css: DEFAULT_CSS.into(),
                script: String::new(),
                local_network: false,
                page_api,
            })
            .unwrap_or_else(|error| {
                let log = std::fs::read_to_string(dir.join("cef.log")).unwrap_or_default();
                panic!("the page didn't open: {error}\nCEF's log:\n{log}");
            })
    };
    let first = open(None);
    let second = open(grant.then_some(PageApi {
        scenes: true,
        values: true,
        levels: false,
        midi: false,
        data: true,
    }));
    let deadline = Instant::now() + TIMEOUT;
    while !(painting(&*first) && painting(&*second)) {
        assert!(Instant::now() < deadline, "the pages didn't paint");
    }
    // Renderers come in no particular order, so the second page's may go first. Whichever
    // page stops first answers it: the other painting on means they were apart; the
    // other stopping with it means they shared.
    let mut killed = 0;
    let mut shared = None;
    let listed = renderers(&tag);
    // What the test saw, for the failure message, so a failure in CI (where the run can't
    // be watched) says which processes went and what stopped.
    let mut trace = format!("helper processes [{}]; renderers {listed:?}", tree(&tag));
    for pid in listed {
        // A renderer with neither page in it (a spare) goes harmlessly.
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
        killed += 1;
        trace.push_str(&format!("; killed {pid}"));
        // A quick look finds the page that seems to have stopped, and a long look at it
        // confirms it did: a live page starved of CPU for a moment as a spare went would
        // otherwise read as stopped while the other painted on, and answer "apart". A
        // long look at the other one then decides. The long looks also outlast a frame
        // in flight from the killed renderer.
        let pages: [(&dyn BrowserPage, &dyn BrowserPage, &str); 2] =
            [(&*first, &*second, "first"), (&*second, &*first, "second")];
        let stopped = pages.into_iter().find(|(page, _, _)| !painting(*page));
        let Some((page, other, which)) = stopped else {
            continue;
        };
        if painting_within(page, SETTLE) {
            trace.push_str(&format!(": the {which} page paused, then painted again"));
            continue;
        }
        trace.push_str(&format!(": the {which} page stopped"));
        shared = Some(!painting_within(other, SETTLE));
        break;
    }
    let shared =
        shared.unwrap_or_else(|| panic!("killing {killed} renderers stopped neither page"));
    if grant && shared {
        let log = std::fs::read_to_string(dir.join("cef.log")).unwrap_or_default();
        trace.push_str(&format!(", and the other with it\nCEF's log:\n{log}"));
    }
    drop((first, second));
    drop(backend);
    let _ = std::fs::remove_dir_all(&dir);
    (shared, trace)
}

/// #2079: two pages from one origin share a renderer when Chromium may put them
/// together; when one of them is granted the page API, they never do.
#[test]
#[ignore = "needs the helper (JSTREAM_BROWSER_HELPER) and CEF's runtime beside it"]
fn a_granted_page_runs_alone_in_its_renderer() {
    let url = serve_red();
    let (shared, trace) = share_a_renderer(&url, false);
    assert!(
        shared,
        "ungranted pages from one origin share the one renderer allowed: {trace}"
    );
    let (shared, trace) = share_a_renderer(&url, true);
    assert!(
        !shared,
        "a granted page gets a renderer of its own even so: {trace}"
    );
}
