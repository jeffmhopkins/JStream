//! Which requests a page may make: a browser source has no file access
//! outside its own local file's folder. Every request a page makes (navigations,
//! subresources, fetches) goes through [`RequestPolicy::check`] before it starts; the CEF
//! backend cancels the ones it refuses.
//!
//! - `http`, `https`, `ws` and `wss` are allowed for every page: overlays load fonts,
//!   scripts and data from the web. Except (#347): a page from the internet may not
//!   reach this computer or the local network. A target is local when its host is a
//!   loopback, private, link-local, shared (CGNAT) or unspecified address, `localhost`
//!   or a name under it, a single-label name (`nas`, `router`), or a name under
//!   `.local`, `.lan`, `.home.arpa` or `.internal`. The check reads the URL, whose host
//!   Chromium has already canonicalised (an address such as `0x7f.1` arrives as
//!   `127.0.0.1`). It can't see a public name that resolves to a local address, whether
//!   fixed (`*.nip.io`) or by DNS rebinding, nor a request the resource handler never
//!   sees. Chromium's own Local Network Access checks do, at the network layer (#347):
//!   in the pinned CEF's windowless pages they refuse a request from a public origin to a
//!   more private address without asking the permission handler, and they refuse every
//!   such request from a page that isn't a secure context (a plain `http` page). So the
//!   helper tells them about an opt-in: for the source's own origin, as the top-level
//!   origin, it allows them ([`local_network_grant`](RequestPolicy::local_network_grant)).
//!   The Linux helper's end-to-end tests check both (`tests/linux_page/local_network.rs`).
//!
//!   Who may is decided by the origin that makes the request (#721), as CEF names it:
//!   - a document whose own origin is local (a `localhost` dev server, a LAN widget) is
//!     the user's own and may;
//!   - a document from the source's own origin may when the source's location is itself
//!     local or its source opts in ([`PageSpec::local_network`]). The opt-in covers that
//!     origin exactly (scheme, host and port), never a third-party frame inside it nor a
//!     page it navigates or redirects to;
//!   - a document from a local file or a blank page has an opaque origin (`null`), which
//!     may only in a file or blank source whose main frame is still on a file or blank
//!     page: once the main frame navigates to the web
//!     ([`main_frame_to`](RequestPolicy::main_frame_to)), an opaque frame inside it is
//!     the web's;
//!   - an inline HTML source loads from an origin of its own, a host under the reserved
//!     [`HTML_PAGE_DOMAIN`](crate::HTML_PAGE_DOMAIN) ([`html_url`](RequestPolicy::html_url),
//!     #1035), which its opt-in covers as a web page's covers its own. Nothing else loads
//!     from those names: only the page's own main frame may load its URL, which the helper
//!     answers with the HTML, and every other request to a name under the domain is
//!     refused;
//!   - a request CEF names no origin for was started by the browser itself (the
//!     source's own load, a reload) and is judged as the source's own. CEF on Linux names
//!     `null` instead for the source's own first load (#1069), so a main-frame load the
//!     helper started (a `GET` of the URL it marked: the location, the page's URL on a
//!     reload, or a redirect's target of that load), to the source's own web origin with
//!     an opaque initiator before the main frame has left it, counts as one the browser
//!     started
//!     ([`check_main_frame_from`](RequestPolicy::check_main_frame_from)). Any other
//!     opaque main-frame load, such as a sandboxed frame navigating the top, stays
//!     opaque and is refused local access.
//!
//!   Every other origin from the internet is refused. CEF names every opaque origin
//!   alike, so the helper judges an opaque initiator by the frames it was made in: one
//!   inside a frame from the web, such as a sandboxed or `data:` frame that a
//!   third-party frame inside a file page made, is judged as that frame's origin
//!   ([`initiator_in`](RequestPolicy::initiator_in)), not the file page's. A frame from
//!   the web there may not become a `data:` or `about:` document, nor make another frame
//!   one ([`check_subframe_from`](RequestPolicy::check_subframe_from)), which would leave
//!   no web frame above it.
//! - `data:` and `blob:` are allowed: they hold only what the page itself made.
//! - `about:blank` and `about:srcdoc` are allowed; other `about:` pages are not.
//! - `file:` is allowed only for a page loaded from a local file, and only for files in
//!   that file's folder or below it, never for a document from the web inside it. The
//!   path is first compared by name, with `..` resolved, and only a path inside the
//!   folder is ever opened: a URL naming another server, a drive-relative path or a
//!   device (a reserved name such as `COM1` included) is refused without touching it.
//!   Then both sides are compared again after resolving symbolic links, so a link inside
//!   the folder can't reach out of it. A file that doesn't exist is refused.
//! - Every other scheme (Chromium's internal pages, `filesystem:`, extensions) is
//!   refused.
//!
//! The folder is the user's own choice of trusted content, as an asset root is
//! (`jstream-sources`): something that can write inside it can also swap a file for a
//! link between the check and Chromium opening it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::{PageLocation, PageSpec};

/// A page's request rules, and how many requests it refused.
#[derive(Debug)]
pub struct RequestPolicy {
    /// The folder a file page may read below. `None` for a web or blank page, and for a
    /// file page whose folder could not be resolved: then no file is allowed.
    folder: Option<Folder>,
    /// Where the source's own content comes from.
    home: Home,
    /// Whether the source's own content may reach this computer and the local network:
    /// its location is local, a file or blank, or its source opted in.
    home_local: bool,
    /// Whether the main frame has navigated away from the source's own location, so an
    /// opaque origin is no longer the file or blank page's
    /// ([`main_frame_to`](Self::main_frame_to)).
    left_home: AtomicBool,
    /// The URL of the main-frame load the helper started and CEF hasn't yet asked about:
    /// the page's location when it opens, the page's URL when the helper reloads it, or a
    /// redirect's target of that load ([`expect_own_load`](Self::expect_own_load)).
    own_load: Mutex<Option<String>>,
    denied: AtomicU64,
}

/// Where a page's own content comes from, which its local-network access covers.
#[derive(Debug, PartialEq, Eq)]
enum Home {
    /// A web page from this origin; `None` when its URL's origin can't be read.
    Web(Option<Origin>),
    /// A local file.
    File,
    /// A blank page.
    Blank,
    /// A page given as its HTML, served from this origin, a host of its own under
    /// [`HTML_PAGE_DOMAIN`](crate::HTML_PAGE_DOMAIN) (#1035).
    Html(Origin),
}

/// A web origin, as [`Origin::parse`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    /// Lower case.
    scheme: String,
    /// As [`url_host`] gives it.
    host: String,
    /// The port, or `None` for the scheme's default (named or not).
    port: Option<u16>,
}

/// A file page's folder, both ways the policy compares it.
#[derive(Debug)]
struct Folder {
    /// By name ([`lexical`]): checked before anything is opened.
    named: Vec<String>,
    /// With links resolved: checked after.
    resolved: PathBuf,
}

/// How many refused requests a page keeps described ([`RefusedRequest`]): the first
/// ones. Later refusals are still counted.
pub const MAX_REFUSED_REQUESTS: usize = 16;

/// Why the policy refuses a request ([`Verdict::Deny`]): fixed text that names no path.
/// The engine keeps a [`RefusedRequest`]'s reason only when it is one of these.
pub(crate) const DENY_REASONS: [&str; 11] = [
    NO_SCHEME,
    HTML_NAME,
    URL_KIND,
    LOCAL_NETWORK,
    NO_HOST,
    NOT_A_FILE_PAGE,
    MALFORMED_FILE,
    OUTSIDE_FOLDER,
    RESOLVES_OUTSIDE,
    UNREADABLE,
    WEB_DATA_FRAME,
];
const NO_SCHEME: &str = "the URL has no scheme";
const HTML_NAME: &str = "nothing loads from the name reserved for pages given as HTML";
const URL_KIND: &str = "the page may not load this kind of URL";
const LOCAL_NETWORK: &str = "a page from the internet may not reach this computer or the local network \
     unless it is the source's own page and its source allows it";
const NO_HOST: &str = "the URL has no host";
const NOT_A_FILE_PAGE: &str = "only a page loaded from a local file may load local files";
const MALFORMED_FILE: &str = "the file URL is malformed";
const OUTSIDE_FOLDER: &str = "the file is outside the page's folder";
const RESOLVES_OUTSIDE: &str = "the file resolves to outside the page's folder";
const UNREADABLE: &str = "the file does not exist or can't be read";
const WEB_DATA_FRAME: &str =
    "a frame from the internet may not become a data: or about: document in a local page";

/// What a refused request was, in words, as the helper names each of the browser's
/// resource types, in its order ([`RefusedRequest::kind`]). The engine keeps a kind only
/// when it is one of these or [`OTHER_REQUEST`], with or without [`REDIRECT`] after it.
pub(crate) const REQUEST_KINDS: [&str; 20] = [
    "main frame",
    "frame",
    "stylesheet",
    "script",
    "image",
    "font",
    "subresource",
    "object",
    "media",
    "worker",
    "shared worker",
    "prefetch",
    "favicon",
    "fetch",
    "ping",
    "service worker",
    "CSP report",
    "plugin resource",
    "main frame preload",
    "frame preload",
];

/// The kind of a refused request whose resource type the helper doesn't name.
pub(crate) const OTHER_REQUEST: &str = "request";

/// What follows a refused request's kind when it was a redirect's target.
pub(crate) const REDIRECT: &str = " (redirect)";

/// A refused request's kind or reason when the helper sent one that isn't a known text.
pub(crate) const UNKNOWN_REFUSAL: &str = "unknown";

/// One refused request of a page, described without its URL, which may be a local path
/// that the engine and its logs must never name: what kind of request it was,
/// its URL's scheme, and the policy's reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedRequest {
    /// What the page asked for, as the browser classes it: `image`, `favicon`,
    /// `main frame`, `script` and so on, with ` (redirect)` when it was a redirect's
    /// target, or `unknown` when the helper sent a kind that isn't one of these.
    pub kind: String,
    /// The URL's scheme in lower case (`file`, `https`, `chrome`), or `none` when it
    /// has none that can be read.
    pub scheme: String,
    /// Why the policy refused it ([`Verdict::Deny`]'s text, which names no path), or
    /// `unknown` when the helper sent a reason that isn't one of the policy's.
    pub reason: String,
}

impl RefusedRequest {
    /// Describes a refused request for `url`: only its scheme is kept.
    pub fn new(kind: &str, url: &str, reason: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            scheme: scheme_of(url),
            reason: reason.to_owned(),
        }
        .bounded()
    }

    /// The same, with a kind or reason that isn't one of the known texts replaced by
    /// [`UNKNOWN_REFUSAL`], and the scheme checked again: what the engine keeps of a
    /// description the helper sent, which it doesn't trust to name no path (#1852).
    pub(crate) fn bounded(self) -> Self {
        let kind = self.kind.strip_suffix(REDIRECT).unwrap_or(&self.kind);
        let known_kind = kind == OTHER_REQUEST || REQUEST_KINDS.contains(&kind);
        let scheme = if is_scheme(&self.scheme) {
            self.scheme.to_ascii_lowercase()
        } else {
            "none".to_owned()
        };
        Self {
            kind: if known_kind {
                self.kind
            } else {
                UNKNOWN_REFUSAL.to_owned()
            },
            scheme,
            reason: if DENY_REASONS.contains(&self.reason.as_str()) {
                self.reason
            } else {
                UNKNOWN_REFUSAL.to_owned()
            },
        }
    }
}

impl std::fmt::Display for RefusedRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.kind, self.scheme, self.reason)
    }
}

/// `url`'s scheme in lower case, or `none`.
fn scheme_of(url: &str) -> String {
    match url.split_once(':') {
        Some((scheme, _)) if is_scheme(scheme) => scheme.to_ascii_lowercase(),
        _ => "none".to_owned(),
    }
}

/// Whether `text` is a URL scheme (RFC 3986: a letter, then letters, digits, `+`, `-`
/// or `.`) of at most 32 characters, so it can never carry a path.
fn is_scheme(text: &str) -> bool {
    let mut chars = text.chars();
    text.len() <= 32
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// A page's first [`MAX_REFUSED_REQUESTS`] refused requests, for a backend's
/// [`refused_requests`](crate::BrowserPage::refused_requests).
#[derive(Debug, Default)]
pub struct RefusedLog(Mutex<Vec<RefusedRequest>>);

impl RefusedLog {
    /// Keeps `refused` if there is room.
    pub fn push(&self, refused: RefusedRequest) {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if log.len() < MAX_REFUSED_REQUESTS {
            log.push(refused);
        }
    }

    /// The ones kept, oldest first.
    pub fn list(&self) -> Vec<RefusedRequest> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Whether one request may go ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It may.
    Allow,
    /// It is refused, for this reason (fixed text that names no path).
    Deny(&'static str),
}

impl RequestPolicy {
    /// The rules for the page `spec` opens.
    pub fn for_page(spec: &PageSpec) -> Self {
        let mut policy = Self::for_location(&spec.location);
        policy.home_local |= spec.local_network;
        policy
    }

    /// The rules for a page loaded from `location`, with requests to the local network
    /// refused when it is a page from the internet.
    pub fn for_location(location: &PageLocation) -> Self {
        let home = match location {
            PageLocation::Web(url) => Home::Web(Origin::parse(url)),
            PageLocation::File(_) => Home::File,
            PageLocation::Blank => Home::Blank,
            PageLocation::Html(_) => Home::Html(Origin {
                scheme: "https".to_owned(),
                host: format!(
                    "p{}.{}",
                    NEXT_HTML_PAGE.fetch_add(1, Ordering::Relaxed),
                    crate::HTML_PAGE_DOMAIN
                ),
                port: None,
            }),
        };
        let home_local = match &home {
            // A page whose host can't be read counts as one from the internet.
            Home::Web(origin) => origin.as_ref().is_some_and(|o| is_local(&o.host)),
            Home::File | Home::Blank => true,
            // Given as text, by whoever edits the source: like a page from the internet,
            // it reaches the local network only when its spec opts in.
            Home::Html(_) => false,
        };
        let folder = match location {
            PageLocation::File(file) => file.parent().and_then(|dir| {
                Some(Folder {
                    named: lexical(dir)?,
                    resolved: dir.canonicalize().ok()?,
                })
            }),
            PageLocation::Blank | PageLocation::Web(_) | PageLocation::Html(_) => None,
        };
        let own_load = match (location, &home) {
            (_, Home::Html(origin)) => Some(html_url(origin)),
            (PageLocation::Web(url), _) => Some(url.clone()),
            _ => None,
        };
        Self {
            folder,
            home,
            home_local,
            left_home: AtomicBool::new(false),
            own_load: Mutex::new(own_load),
            denied: AtomicU64::new(0),
        }
    }

    /// The URL a page given as HTML loads from, on its own host under
    /// [`HTML_PAGE_DOMAIN`](crate::HTML_PAGE_DOMAIN) (#1035): the helper loads it and
    /// answers it with the page's HTML. `None` for every other page.
    pub fn html_url(&self) -> Option<String> {
        match &self.home {
            Home::Html(origin) => Some(html_url(origin)),
            Home::Web(_) | Home::File | Home::Blank => None,
        }
    }

    /// Whether the page's own content may request `url`: [`check_from`](Self::check_from)
    /// with no initiator.
    pub fn check(&self, url: &str) -> Verdict {
        self.check_from(url, None)
    }

    /// Whether a request for `url` that `initiator` makes may go ahead: CEF's
    /// `request_initiator`, the origin of the document that makes it, or `None` (or
    /// empty) for one the browser itself started. A refusal is counted
    /// ([`denied`](Self::denied)).
    pub fn check_from(&self, url: &str, initiator: Option<&str>) -> Verdict {
        let verdict = self.verdict(url, initiator);
        if verdict != Verdict::Allow {
            self.denied.fetch_add(1, Ordering::Relaxed);
        }
        verdict
    }

    /// Whether a frame inside the page (not the main frame) that holds `current` (the URL
    /// of its document, empty for none) may navigate to `url`: in a page from a file or a
    /// blank page, a frame from the web may not become a `data:` or `about:` document,
    /// whoever navigates it (`initiator` from the web, or `current`). That document's
    /// origin is opaque or can't be seen, as the page's own is, and with no web frame
    /// above it nothing would say who made it ([`initiator_in`](Self::initiator_in)).
    /// CEF names no initiator for most navigations, hence `current`; and a frame made
    /// `about:blank` could have been made so by the web, so it may not go on to `data:`
    /// either. Every other navigation is allowed here; a refusal is counted.
    pub fn check_frame_navigation(
        &self,
        url: &str,
        initiator: Option<&str>,
        current: &str,
    ) -> Verdict {
        let opaque = |url: &str| {
            url.split_once(':').is_some_and(|(scheme, _)| {
                matches!(scheme.to_ascii_lowercase().as_str(), "data" | "about")
            })
        };
        let from_web = |url: &str| {
            let url = url
                .get(..5)
                .filter(|scheme| scheme.eq_ignore_ascii_case("blob:"))
                .map_or(url, |_| &url[5..]);
            Origin::parse(url).is_some()
        };
        if opaque(url)
            && matches!(self.home, Home::File | Home::Blank)
            && (initiator.is_some_and(from_web)
                || from_web(current)
                || current
                    .get(..11)
                    .is_some_and(|blank| blank.eq_ignore_ascii_case("about:blank")))
        {
            self.denied.fetch_add(1, Ordering::Relaxed);
            return Verdict::Deny(WEB_DATA_FRAME);
        }
        Verdict::Allow
    }

    /// Whether a request that navigates a frame inside the page (not the main frame), to
    /// `url`, may go ahead: [`check_frame_navigation`](Self::check_frame_navigation), then
    /// [`check_from`](Self::check_from). A refusal is counted.
    pub fn check_subframe_from(
        &self,
        url: &str,
        initiator: Option<&str>,
        current: &str,
    ) -> Verdict {
        match self.check_frame_navigation(url, initiator, current) {
            Verdict::Allow => self.check_from(url, initiator),
            deny => deny,
        }
    }

    /// The initiator a request is judged as, given CEF's `initiator` and the URLs of the
    /// frames it was made in, nearest first, up to the main frame: for a navigation, the
    /// frames above the one it navigates; for any other request, the frame that makes it
    /// and those above. CEF names every opaque origin alike (`null`), so an opaque or
    /// file initiator inside a frame from the web (a sandboxed or `data:` frame that a
    /// third-party frame made) is judged as that frame's origin, the nearest web frame
    /// above it, and never as the file or blank page's own. Any other initiator, and one
    /// with no web frame above it, is kept.
    #[must_use]
    pub fn initiator_in<'a>(initiator: Option<&'a str>, frames: &'a [String]) -> Option<&'a str> {
        let initiator = initiator?;
        if initiator.is_empty() || Origin::parse(initiator).is_some() {
            return Some(initiator);
        }
        frames
            .iter()
            .map(|url| {
                url.get(..5)
                    .filter(|scheme| scheme.eq_ignore_ascii_case("blob:"))
                    .map_or(url.as_str(), |_| &url[5..])
            })
            .find(|url| Origin::parse(url).is_some())
            .or(Some(initiator))
    }

    /// Marks a load of `url` in the main frame as one the helper started: before a
    /// reload, with the page's URL, and when that load is redirected, with the target, as
    /// CEF follows a redirect with a new request. A new web page starts marked with its
    /// location, for its first load.
    pub fn expect_own_load(&self, url: &str) {
        *self.own_load.lock().unwrap_or_else(PoisonError::into_inner) = Some(url.to_owned());
    }

    /// Whether this main-frame request, for `url` (`get` when its method is `GET`), is the
    /// load the helper started: a `GET` of the marked URL
    /// ([`expect_own_load`](Self::expect_own_load)), compared without its fragment. That
    /// takes the mark; any other request leaves it for the load it is waiting for. So the
    /// most a page's own navigation can win from it is a load of the page the helper is
    /// loading anyway.
    pub fn take_own_load(&self, url: &str, get: bool) -> bool {
        let mut mark = self.own_load.lock().unwrap_or_else(PoisonError::into_inner);
        let own = get && mark.as_deref().is_some_and(|marked| same_load(marked, url));
        if own {
            *mark = None;
        }
        own
    }

    /// [`check_from`](Self::check_from) for a request that loads the main frame, where
    /// `own_load` is what [`take_own_load`](Self::take_own_load) said for it (for a
    /// redirect, for the request it redirects). CEF on Linux
    /// names the opaque origin (`null`) as the initiator of the source's own first load,
    /// which the browser started (#1069). So the load the helper started, to the source's
    /// own web origin with an opaque initiator while the main frame hasn't left that
    /// origin, is judged as one the browser started: still refused when the location is
    /// from the internet and its source didn't opt in. Any other main-frame load with an
    /// opaque initiator, such as a sandboxed frame navigating the top, stays opaque.
    pub fn check_main_frame_from(
        &self,
        url: &str,
        initiator: Option<&str>,
        own_load: bool,
    ) -> Verdict {
        if is_html_host(url) {
            // The helper answers the HTML page's own URL itself: a main frame of the page
            // given as HTML may load it again (a reload, a link to it), and nothing else
            // may load anything from that name.
            return self.html_page(url);
        }
        let browser_started = own_load
            && initiator == Some("null")
            && !self.left_home.load(Ordering::Acquire)
            && self
                .own_origin()
                .is_some_and(|own| Origin::parse(url).as_ref() == Some(&own));
        self.check_from(url, if browser_started { None } else { initiator })
    }

    /// Whether `url` is the page given as HTML, for a main-frame request: the helper
    /// answers it with the page's HTML ([`html_url`](Self::html_url)), its query and
    /// fragment ignored. Refused for every other page, and for every other URL under the
    /// reserved domain.
    pub fn html_page(&self, url: &str) -> Verdict {
        let own = self.html_url();
        if own.is_some_and(|own| same_load(&strip_query(url), &own)) {
            Verdict::Allow
        } else {
            Verdict::Deny(HTML_NAME)
        }
    }

    /// The source's own origin, which its `local_network` opt-in covers: a web page's
    /// own, or the reserved one a page given as HTML loads from. `None` for a file or
    /// blank page, and a web page whose origin can't be read.
    fn own_origin(&self) -> Option<Origin> {
        match &self.home {
            Home::Web(Some(origin)) => Some(origin.clone()),
            Home::Html(origin) => Some(origin.clone()),
            Home::Web(None) | Home::File | Home::Blank => None,
        }
    }

    /// The origin Chromium's Local Network Access checks are told to allow for this page
    /// (as `scheme://host[:port]`), or `None`: the source's own origin, when its source
    /// opted in and its location isn't itself local. Chromium refuses a request from a
    /// public origin to this computer or the local network at the network layer without
    /// asking the permission handler, in the pinned CEF's windowless pages (#347), so the
    /// helper grants the opt-in there too, for this origin as the top-level one only
    /// (`helper/mod.rs`). A page from a local origin needs no grant: its requests are not
    /// checked.
    pub fn local_network_grant(&self) -> Option<String> {
        let own = self.own_origin()?;
        if !self.home_local || is_local(&own.host) {
            return None;
        }
        let host = if own.host.contains(':') {
            format!("[{}]", own.host)
        } else {
            own.host.clone()
        };
        Some(match own.port {
            Some(port) => format!("{}://{host}:{port}", own.scheme),
            None => format!("{}://{host}", own.scheme),
        })
    }

    /// Whether `initiator` (an origin, as for [`check_from`](Self::check_from)) may make
    /// requests to this computer and the local network: it is itself local, it is the
    /// source's own origin and the source's location is local or it opted in, or it is
    /// opaque in a file or blank page whose main frame hasn't left it. Chromium's Local
    /// Network Access prompt, should it ever ask, is answered with this, for the prompt's
    /// requesting origin (`permission.rs`).
    pub fn local_allowed_from(&self, initiator: Option<&str>) -> bool {
        let Some(initiator) = initiator.filter(|origin| !origin.is_empty()) else {
            // The browser started it: the source's own load, or a reload.
            return self.home_local;
        };
        match Origin::parse(initiator) {
            Some(origin) if is_local(&origin.host) => true,
            Some(origin) => self.home_local && self.own_origin() == Some(origin),
            // Opaque (`null`), or a file's.
            None => {
                matches!(self.home, Home::File | Home::Blank)
                    && !self.left_home.load(Ordering::Acquire)
            }
        }
    }

    /// The main frame navigates to `url`, a request [`check_from`](Self::check_from)
    /// allowed: whether it is still on the source's own location decides what an opaque
    /// origin may do from then on. Called before the new document exists, so its requests
    /// are judged by where it is. A navigation that never commits (a download, a `204`)
    /// leaves it as if it had.
    pub fn main_frame_to(&self, url: &str) {
        let scheme = url
            .split_once(':')
            .map(|(scheme, _)| scheme.to_ascii_lowercase());
        let home = match &self.home {
            Home::File => scheme.as_deref() == Some("file"),
            Home::Blank => scheme.as_deref() == Some("about"),
            Home::Html(_) | Home::Web(_) => {
                self.own_origin().is_some() && Origin::parse(url) == self.own_origin()
            }
        };
        self.left_home.store(!home, Ordering::Release);
    }

    /// How many requests the page has had refused.
    pub fn denied(&self) -> u64 {
        self.denied.load(Ordering::Relaxed)
    }

    fn verdict(&self, url: &str, initiator: Option<&str>) -> Verdict {
        let Some((scheme, rest)) = url.split_once(':') else {
            return Verdict::Deny(NO_SCHEME);
        };
        if is_html_host(url) {
            // Only a main frame loads the HTML page ([`check_main_frame_from`]).
            return Verdict::Deny(HTML_NAME);
        }
        match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" | "ws" | "wss" => self.network(rest, initiator),
            "data" | "blob" => Verdict::Allow,
            "about" if matches!(before_query(rest), "blank" | "srcdoc") => Verdict::Allow,
            // A document from the web never loads the folder's files, a web frame inside
            // the file page included ([`initiator_in`](Self::initiator_in)).
            "file" if initiator.is_some_and(|origin| Origin::parse(origin).is_some()) => {
                Verdict::Deny(NOT_A_FILE_PAGE)
            }
            "file" => self.file(rest),
            _ => Verdict::Deny(URL_KIND),
        }
    }

    /// The verdict on an `http`, `https`, `ws` or `wss` URL, given what follows the
    /// scheme's `:`, that `initiator` requests.
    fn network(&self, rest: &str, initiator: Option<&str>) -> Verdict {
        match url_host(rest) {
            Some(host) if !is_local(&host) => Verdict::Allow,
            _ if self.local_allowed_from(initiator) => Verdict::Allow,
            Some(_) => Verdict::Deny(LOCAL_NETWORK),
            None => Verdict::Deny(NO_HOST),
        }
    }

    /// The verdict on a `file:` URL, given what follows `file:`.
    fn file(&self, rest: &str) -> Verdict {
        let Some(folder) = &self.folder else {
            return Verdict::Deny(NOT_A_FILE_PAGE);
        };
        let Some(path) = file_path(rest) else {
            return Verdict::Deny(MALFORMED_FILE);
        };
        // By name first: opening a path outside the folder is itself the access the
        // policy refuses (on Windows, a server's name makes an SMB connection).
        match lexical(&path) {
            Some(named) if named.starts_with(&folder.named) => {}
            _ => return Verdict::Deny(OUTSIDE_FOLDER),
        }
        match path.canonicalize() {
            Ok(path) if path.starts_with(&folder.resolved) => Verdict::Allow,
            Ok(_) => Verdict::Deny(RESOLVES_OUTSIDE),
            Err(_) => Verdict::Deny(UNREADABLE),
        }
    }
}

/// The counter that gives each page given as HTML a host of its own.
static NEXT_HTML_PAGE: AtomicU64 = AtomicU64::new(1);

/// The URL of the page given as HTML whose origin is `origin`.
fn html_url(origin: &Origin) -> String {
    format!("https://{}/", origin.host)
}

/// Whether `url` is on the name reserved for pages given as HTML, or a name under it
/// ([`HTML_PAGE_DOMAIN`](crate::HTML_PAGE_DOMAIN)), in any scheme or port.
fn is_html_host(url: &str) -> bool {
    let domain = crate::HTML_PAGE_DOMAIN;
    url.split_once(':')
        .and_then(|(_, rest)| url_host(rest))
        .is_some_and(|host| {
            host == domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|head| head.ends_with('.'))
        })
}

/// `url` without its query, its fragment kept.
fn strip_query(url: &str) -> String {
    match url.split_once('?') {
        Some((head, tail)) => match tail.split_once('#') {
            Some((_, fragment)) => format!("{head}#{fragment}"),
            None => head.to_owned(),
        },
        None => url.to_owned(),
    }
}

/// The host of a hierarchical URL, given what follows its scheme's `:`
/// (`//user@host:port/path`): lower case, without a trailing dot, and an IPv6 address
/// without its brackets. `None` without a `//` authority or with an empty host.
fn url_host(rest: &str) -> Option<String> {
    host_port(rest).map(|(host, _)| host)
}

/// [`url_host`], and what follows the host's `:` (the port as written), if anything.
/// Whether `a` and `b` load the same document: the same origin, path and query, without
/// a fragment, an empty path read as `/`.
fn same_load(a: &str, b: &str) -> bool {
    fn key(url: &str) -> Option<(Origin, &str, &str)> {
        let origin = Origin::parse(url)?;
        let url = url.split('#').next().unwrap_or_default();
        let after = url.split_once("://")?.1;
        let rest = after.find(['/', '?']).map_or("", |at| &after[at..]);
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        Some((origin, if path.is_empty() { "/" } else { path }, query))
    }
    key(a).is_some_and(|a| key(b) == Some(a))
}

fn host_port(rest: &str) -> Option<(String, Option<&str>)> {
    let authority = rest
        .strip_prefix("//")?
        .split(['/', '?', '#', '\\'])
        .next()
        .unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let (host, port) = match host_port.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']').unwrap_or((v6, ""));
            (host, after.strip_prefix(':'))
        }
        None => match host_port.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        },
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some((host, port))
}

impl Origin {
    /// The origin of an `http`, `https`, `ws` or `wss` URL, or of an origin as CEF
    /// writes one (`https://example.com`, a trailing `/` and path ignored). `None` for
    /// any other scheme, `null`, a URL without a host, or a port that isn't a number.
    fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once(':')?;
        let scheme = scheme.to_ascii_lowercase();
        let default = match scheme.as_str() {
            "http" | "ws" => 80,
            "https" | "wss" => 443,
            _ => return None,
        };
        let (host, port) = host_port(rest)?;
        let port = match port.filter(|port| !port.is_empty()) {
            Some(port) => port.parse::<u16>().ok()?,
            None => default,
        };
        Some(Self {
            scheme,
            host,
            port: Some(port).filter(|&port| port != default),
        })
    }
}

/// Whether `a` and `b` are `http` or `https` URLs of the same origin: scheme, host and
/// port, a default port named or not (the page API's rule for a web page).
#[cfg(any(
    test,
    all(
        any(windows, target_os = "linux", target_os = "macos"),
        feature = "helper"
    )
))]
pub(crate) fn same_web_origin(a: &str, b: &str) -> bool {
    match (Origin::parse(a), Origin::parse(b)) {
        (Some(a), Some(b)) => matches!(a.scheme.as_str(), "http" | "https") && a == b,
        _ => false,
    }
}

/// Whether `host` (as [`url_host`] gives it) names this computer or the local network.
fn is_local(host: &str) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => local_v4(v4),
            IpAddr::V6(v6) => local_v6(v6),
        };
    }
    const LOCAL_SUFFIXES: [&str; 5] = [".localhost", ".local", ".lan", ".home.arpa", ".internal"];
    host == "localhost"
        || !host.contains('.')
        || LOCAL_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
}

fn local_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || a == 0
        // 100.64.0.0/10, shared address space (carrier-grade NAT, VPNs such as Tailscale).
        || (a == 100 && (64..128).contains(&b))
}

fn local_v6(ip: Ipv6Addr) -> bool {
    // `to_ipv4` reads both IPv4-mapped (`::ffff:a.b.c.d`) and the deprecated
    // IPv4-compatible form (`::a.b.c.d`; Chromium writes `[::127.0.0.1]` as `[::7f00:1]`),
    // so each is judged by its IPv4 address. `::` and `::1` are in `::/96` too, and stay
    // local as 0.0.0.0/8.
    if let Some(v4) = ip.to_ipv4() {
        return local_v4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        // fc00::/7, unique local.
        || (first & 0xfe00) == 0xfc00
        // fe80::/10, link-local.
        || (first & 0xffc0) == 0xfe80
}

/// What precedes a URL's query and fragment.
fn before_query(rest: &str) -> &str {
    rest.split(['?', '#']).next().unwrap_or_default()
}

/// An absolute path as names to compare, without touching the file system: `.` dropped
/// and `..` applied by name. On Windows, a drive or server-and-share comes first, in
/// lower case as is every name (Windows compares names without case), with `\\?\`
/// forms the same as plain ones. `None` for a relative path (a drive-relative `C:x`
/// included), a `..` above the root, a device path (`\\.\`, `\\?\` without a drive or
/// share, or a reserved device name such as `COM1` on Windows) or a name that isn't UTF-8.
fn lexical(path: &Path) -> Option<Vec<String>> {
    if !path.has_root() {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => names.push(prefix_name(prefix.kind())?),
            Component::RootDir if names.is_empty() => names.push("/".to_owned()),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if names.len() < 2 {
                    return None;
                }
                names.pop();
            }
            Component::Normal(_) if names.is_empty() => return None,
            Component::Normal(name) => {
                let name = name.to_str()?;
                if device_name(name) {
                    return None;
                }
                names.push(fold(name));
            }
        }
    }
    (!names.is_empty()).then_some(names)
}

#[cfg(windows)]
fn prefix_name(prefix: std::path::Prefix<'_>) -> Option<String> {
    use std::path::Prefix;
    match prefix {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            Some(format!("{}:", char::from(drive).to_ascii_lowercase()))
        }
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some(fold(&format!(
            r"\\{}\{}",
            server.to_str()?,
            share.to_str()?
        ))),
        Prefix::Verbatim(_) | Prefix::DeviceNS(_) => None,
    }
}

#[cfg(not(windows))]
fn prefix_name(_: std::path::Prefix<'_>) -> Option<String> {
    None
}

/// Whether Windows may open the name as a device wherever it appears (`CON`, `NUL`,
/// `COM1`, `LPT1.txt`, ...), whatever follows the first dot.
#[cfg(windows)]
fn device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => {
            let port = upper
                .strip_prefix("COM")
                .or_else(|| upper.strip_prefix("LPT"));
            port.is_some_and(|n| {
                matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
                    || matches!(n, "\u{b9}" | "\u{b2}" | "\u{b3}")
            })
        }
    }
}

#[cfg(not(windows))]
fn device_name(_: &str) -> bool {
    false
}

#[cfg(windows)]
fn fold(name: &str) -> String {
    name.to_lowercase()
}

#[cfg(not(windows))]
fn fold(name: &str) -> String {
    name.to_owned()
}

/// The host path a `file:` URL names, given what follows `file:`: `//host/path` with an
/// empty host (or `localhost`) for a local path, or a server's name for a UNC path on
/// Windows. The query and fragment are ignored. `None` for anything else, or a path
/// that doesn't decode to UTF-8 without NULs.
fn file_path(rest: &str) -> Option<PathBuf> {
    let rest = before_query(rest).strip_prefix("//")?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    let path = percent_decode(path)?;
    let local = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    host_path(if local { "" } else { host }, &path)
}

#[cfg(windows)]
fn host_path(host: &str, path: &str) -> Option<PathBuf> {
    let path = path.replace('/', "\\");
    if host.is_empty() {
        // `/C:/dir/x.html`: a drive path.
        let path = path.strip_prefix('\\')?;
        let drive = path.as_bytes();
        (drive.len() >= 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':')
            .then(|| PathBuf::from(path))
    } else {
        Some(PathBuf::from(format!(r"\\{host}{path}")))
    }
}

#[cfg(not(windows))]
fn host_path(host: &str, path: &str) -> Option<PathBuf> {
    host.is_empty().then(|| PathBuf::from(path))
}

/// `%XX` escapes decoded; `None` for a bad escape, a NUL, or bytes that aren't UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if out.contains(&0) {
        return None;
    }
    String::from_utf8(out).ok()
}

/// The folder a policy allows files below, resolved, for tests.
#[cfg(test)]
fn folder(policy: &RequestPolicy) -> Option<&Path> {
    policy
        .folder
        .as_ref()
        .map(|folder| folder.resolved.as_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::file_url;

    /// A refused request's description keeps its URL's scheme and never its path, host
    /// or query.
    #[test]
    fn a_refused_request_is_described_without_its_url() {
        let refused = RefusedRequest::new(
            "image",
            "file:///C:/Users/someone/page/../outside.svg",
            "the file is outside the page's folder",
        );
        assert_eq!(
            refused,
            RefusedRequest {
                kind: "image".into(),
                scheme: "file".into(),
                reason: "the file is outside the page's folder".into(),
            }
        );
        assert_eq!(
            refused.to_string(),
            "image (file): the file is outside the page's folder"
        );
        assert_eq!(
            RefusedRequest::new("fetch", "HTTPS://192.168.1.2/x?key=1", "r").scheme,
            "https"
        );
        for no_scheme in ["", "no scheme", "/a/b:c", "1abc:x", "a b:c", "C\\Users:x"] {
            assert_eq!(RefusedRequest::new("image", no_scheme, "r").scheme, "none");
        }
    }

    /// A kind or reason that isn't one of the helper's fixed texts, which could carry a
    /// path, becomes `unknown`; a known one is kept whole (#1852).
    #[test]
    fn a_refusal_keeps_only_known_kinds_and_reasons() {
        for kind in REQUEST_KINDS.into_iter().chain([OTHER_REQUEST]) {
            for kind in [kind.to_owned(), format!("{kind}{REDIRECT}")] {
                assert_eq!(RefusedRequest::new(&kind, "x:", OUTSIDE_FOLDER).kind, kind);
            }
        }
        for reason in DENY_REASONS {
            assert_eq!(RefusedRequest::new("image", "x:", reason).reason, reason);
        }
        for kind in [
            "",
            "C:\\Users\\someone\\secret.svg",
            "Image",
            "image ",
            " (redirect)",
            "image (redirect) (redirect)",
            "unknown",
        ] {
            assert_eq!(
                RefusedRequest::new(kind, "x:", NO_HOST).kind,
                UNKNOWN_REFUSAL
            );
        }
        for reason in ["", "/home/someone/secret.txt", "the URL has no host."] {
            assert_eq!(
                RefusedRequest::new("image", "x:", reason).reason,
                UNKNOWN_REFUSAL
            );
        }
    }

    /// Every refusal the policy gives is one the engine keeps: no `Verdict::Deny` outside
    /// the tests names its text in place of one of [`DENY_REASONS`].
    #[test]
    fn every_deny_reason_is_a_known_one() {
        let source = include_str!("request.rs");
        let code = &source[..source.find("#[cfg(test)]").expect("tests")];
        for (at, _) in code.match_indices("Deny(") {
            let rest = code[at + "Deny(".len()..].trim_start();
            assert!(
                !rest.starts_with('"'),
                "a literal reason: {}",
                &code[at..at + 60]
            );
        }
    }

    /// The log keeps the first [`MAX_REFUSED_REQUESTS`] refusals, oldest first.
    #[test]
    fn the_refused_log_keeps_the_first_ones() {
        let log = RefusedLog::default();
        for n in 0..MAX_REFUSED_REQUESTS + 5 {
            log.push(RefusedRequest::new("image", &format!("s{n}:"), NO_HOST));
        }
        let list = log.list();
        assert_eq!(list.len(), MAX_REFUSED_REQUESTS);
        assert_eq!(list[0].scheme, "s0");
        assert_eq!(
            list[MAX_REFUSED_REQUESTS - 1].scheme,
            format!("s{}", MAX_REFUSED_REQUESTS - 1)
        );
    }

    /// A fresh folder under the temp dir, with `page/index.html`, `page/img/a.png`,
    /// `page/a b%.css` and `secret.txt` beside `page`.
    fn tree(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "jstream-browser-request-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("page/img")).expect("folders");
        for file in [
            "page/index.html",
            "page/img/a.png",
            "page/a b%.css",
            "secret.txt",
        ] {
            std::fs::write(root.join(file), b"x").expect("file");
        }
        root
    }

    fn deny(verdict: Verdict) -> bool {
        matches!(verdict, Verdict::Deny(_))
    }

    #[test]
    fn a_file_page_loads_only_from_its_folder() {
        let root = tree("folder");
        let page = root.join("page/index.html");
        let policy = RequestPolicy::for_location(&PageLocation::File(page.clone()));
        assert!(folder(&policy).is_some());

        // The stream of requests a page makes, as CEF hands them over.
        let requests = [
            (file_url(&page), true),
            (file_url(&root.join("page/img/a.png")), true),
            (
                format!("{}?v=2#top", file_url(&root.join("page/a b%.css"))),
                true,
            ),
            (file_url(&root.join("secret.txt")), false),
            (file_url(&root.join("page/../secret.txt")), false),
            (file_url(&root.join("page/missing.png")), false),
            ("https://fonts.example.com/a.woff2".to_owned(), true),
            ("wss://chat.example.com/socket".to_owned(), true),
            ("data:image/png;base64,AAAA".to_owned(), true),
            ("blob:file:///0b7c".to_owned(), true),
            ("about:blank".to_owned(), true),
            ("about:blank#frame".to_owned(), true),
            ("about:srcdoc?x".to_owned(), true),
            ("about:version".to_owned(), false),
            ("chrome://settings".to_owned(), false),
            ("filesystem:file:///temporary/x".to_owned(), false),
            ("file:///%00".to_owned(), false),
            ("file:///%zz".to_owned(), false),
            ("nonsense".to_owned(), false),
        ];
        let mut refused = 0;
        for (url, allowed) in &requests {
            let verdict = policy.check(url);
            assert_eq!(verdict == Verdict::Allow, *allowed, "{url}: {verdict:?}");
            refused += u64::from(!allowed);
        }
        assert_eq!(policy.denied(), refused);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn web_and_blank_pages_load_no_files() {
        let root = tree("web");
        let file = file_url(&root.join("page/index.html"));
        for location in [
            PageLocation::Blank,
            PageLocation::Web("https://example.com/".into()),
            PageLocation::Html("<p>hi</p>".into()),
        ] {
            let policy = RequestPolicy::for_location(&location);
            assert!(deny(policy.check(&file)));
            assert_eq!(policy.check("https://example.com/x.js"), Verdict::Allow);
            assert_eq!(policy.denied(), 1);
        }
        // A file page whose folder is gone allows no files.
        let gone = RequestPolicy::for_location(&PageLocation::File(root.join("nope/x.html")));
        assert!(folder(&gone).is_none());
        assert!(deny(gone.check(&file)));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A page given as HTML reaches the local network only when its source opts in, and
    /// only from its own origin.
    #[test]
    fn an_html_page_reaches_the_local_network_only_when_opted_in() {
        let spec = PageSpec {
            location: PageLocation::Html("<p>hi</p>".into()),
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network: false,
            page_api: None,
        };
        let page = RequestPolicy::for_page(&spec);
        assert!(!page.local_allowed_from(None));
        assert!(!page.local_allowed_from(Some("null")));
        assert!(deny(
            page.check_from("http://127.0.0.1:4455/", Some("null"))
        ));
        assert!(deny(page.check("http://192.168.1.1/")));
        assert_eq!(
            page.check("https://fonts.example.com/a.woff2"),
            Verdict::Allow
        );
        assert_eq!(page.check("data:image/png;base64,AA=="), Verdict::Allow);

        let opted = RequestPolicy::for_page(&PageSpec {
            local_network: true,
            page_api: None,
            ..spec
        });
        // Its own origin is the one it loads from, its own host under the reserved
        // domain (#1035).
        let url = opted.html_url().expect("an HTML page's URL");
        let own = url.trim_end_matches('/');
        assert!(own.starts_with("https://p") && own.ends_with(".html.jstream.invalid"));
        assert_ne!(
            page.html_url(),
            opted.html_url(),
            "each page has its own host"
        );
        assert!(opted.local_allowed_from(None));
        assert!(opted.local_allowed_from(Some(own)));
        assert_eq!(
            opted.check_from("http://127.0.0.1:4455/", Some(own)),
            Verdict::Allow
        );
        assert_eq!(opted.local_network_grant().as_deref(), Some(own));
        assert_eq!(page.local_network_grant(), None);
        // A page on the web it navigates to is not its own.
        opted.main_frame_to("https://example.com/");
        assert!(!opted.local_allowed_from(Some("https://example.com")));
    }

    /// #1035: an opted-in HTML page's access covers its own origin only. A third-party
    /// frame is refused, and so is an opaque frame, such as a sandboxed one a third-party
    /// frame creates, which counted as the page's own while the page was a `data:`
    /// document.
    #[test]
    fn an_opted_in_html_page_s_access_covers_its_own_origin_only() {
        let opted = RequestPolicy::for_page(&PageSpec {
            location: PageLocation::Html("<iframe src=\"https://widget.example/\">".into()),
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network: true,
            page_api: None,
        });
        assert!(deny(opted.check_from(
            "http://192.168.1.1/",
            Some("https://widget.example")
        )));
        assert!(deny(opted.check_from("http://192.168.1.1/", Some("null"))));
        assert!(!opted.local_allowed_from(Some("null")));
        let url = opted.html_url().expect("an HTML page's URL");
        let own = url.trim_end_matches('/');
        let host = own.trim_start_matches("https://");
        // Another port or scheme on its name is another origin, and so is another HTML
        // page's.
        assert!(!opted.local_allowed_from(Some(&format!("{own}:8443"))));
        assert!(!opted.local_allowed_from(Some(&format!("http://{host}"))));
        assert!(!opted.local_allowed_from(Some("https://html.jstream.invalid")));
        let other = RequestPolicy::for_page(&PageSpec {
            location: PageLocation::Html("<p>other</p>".into()),
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network: true,
            page_api: None,
        });
        let other_url = other.html_url().expect("its URL");
        assert!(!opted.local_allowed_from(Some(other_url.trim_end_matches('/'))));
        assert_eq!(
            opted.check_from("http://192.168.1.1/", Some(own)),
            Verdict::Allow
        );
    }

    /// #1035: the reserved name loads only the HTML page itself, as its main frame. Every
    /// other request to it is refused, so none reaches the network.
    #[test]
    fn only_the_html_page_loads_from_the_reserved_name() {
        let spec = |location| PageSpec {
            location,
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network: false,
            page_api: None,
        };
        let html = RequestPolicy::for_page(&spec(PageLocation::Html("<p>hi</p>".into())));
        let own_url = html.html_url().expect("its URL");
        let url = own_url.as_str();
        let own = url.trim_end_matches('/');
        let host = own.trim_start_matches("https://");
        // Its first load, which the helper starts.
        assert!(html.take_own_load(url, true));
        assert_eq!(html.check_main_frame_from(url, None, true), Verdict::Allow);
        assert_eq!(
            html.check_main_frame_from(url, Some("null"), true),
            Verdict::Allow
        );
        // A reload, a link to it, with a query or a fragment.
        for again in [
            url.to_owned(),
            format!("{own}/?x=1"),
            format!("https://{}/#top", host.to_ascii_uppercase()),
        ] {
            assert_eq!(
                html.check_main_frame_from(&again, Some(own), false),
                Verdict::Allow,
                "{again}"
            );
        }
        // Anything else under the domain: another path, scheme or port, another page's
        // host or the domain itself, or a subresource.
        for other in [
            format!("{own}/a.js"),
            format!("http://{host}/"),
            format!("{own}:444/"),
            format!("wss://{host}/"),
            "https://html.jstream.invalid/".to_owned(),
            "https://p999999.html.jstream.invalid/".to_owned(),
        ] {
            assert!(
                deny(html.check_main_frame_from(&other, None, false)),
                "{other}"
            );
        }
        assert!(deny(html.check(url)));
        assert!(deny(html.check_from(url, Some(own))));
        // A name that only ends the same way is not under the domain.
        assert_eq!(
            html.check("https://xhtml.jstream.invalid.example.com/"),
            Verdict::Allow
        );
        // Other pages load nothing from it, not even as their main frame.
        for location in [
            PageLocation::Web("https://example.com/".into()),
            PageLocation::Blank,
        ] {
            let page = RequestPolicy::for_page(&spec(location));
            assert!(deny(page.check_main_frame_from(url, None, false)));
            assert!(deny(page.check(url)));
        }
    }

    /// #1069: CEF on Linux names `null` as the initiator of the source's own first load.
    /// A local web source still loads, and so does an opted-in one; a source from the
    /// internet, another local origin, a subresource, a main-frame load the helper didn't
    /// start and a load after the main frame left home are still judged by their opaque
    /// origin.
    #[test]
    fn a_local_source_s_own_first_load_with_a_null_initiator_is_allowed() {
        // One main-frame request as the helper's handler judges it: it takes the mark by
        // its URL, and an allowed redirect of the helper's own load marks the target,
        // which CEF then asks for as a new request.
        fn load(policy: &RequestPolicy, url: &str, get: bool) -> (bool, Verdict) {
            let own = policy.take_own_load(url, get);
            (own, policy.check_main_frame_from(url, Some("null"), own))
        }
        fn redirect(policy: &RequestPolicy, own: bool, target: &str) -> Verdict {
            let verdict = policy.check_main_frame_from(target, Some("null"), own);
            if verdict == Verdict::Allow {
                policy.main_frame_to(target);
                if own {
                    policy.expect_own_load(target);
                }
            }
            verdict
        }

        let local = RequestPolicy::for_location(&PageLocation::Web("http://127.0.0.1:8767".into()));
        // The first load is the helper's own, its empty path read as `/`.
        let (own, verdict) = load(&local, "http://127.0.0.1:8767/", true);
        assert!(own);
        assert_eq!(verdict, Verdict::Allow);
        // B3 of #1094's review: `/` answers 301 to `/index.html`, and CEF asks again.
        assert_eq!(
            redirect(&local, own, "http://127.0.0.1:8767/index.html"),
            Verdict::Allow
        );
        let (own, verdict) = load(&local, "http://127.0.0.1:8767/index.html", true);
        assert!(own);
        assert_eq!(verdict, Verdict::Allow);
        // A redirect of it to another local origin is not the source's own load.
        assert!(deny(redirect(&local, own, "http://127.0.0.1:9000/")));
        // A subresource with an opaque initiator is not a load the browser started.
        assert!(deny(
            local.check_from("http://127.0.0.1:8767/a.png", Some("null"))
        ));

        // B1 of round 1: a later opaque main-frame load, such as a sandboxed frame a
        // third-party frame made navigating the top, is not the helper's.
        let local = RequestPolicy::for_location(&PageLocation::Web(
            "http://127.0.0.1:8767/sky.html".into(),
        ));
        assert_eq!(
            load(&local, "http://127.0.0.1:8767/sky.html#top", true),
            (true, Verdict::Allow)
        );
        assert!(deny(
            load(&local, "http://127.0.0.1:8767/api/reset", true).1
        ));
        // B4 of round 2: while a reload is marked, that navigation, a POST of the page, or
        // the page with another query, doesn't take the mark, which waits for the reload.
        local.expect_own_load("http://127.0.0.1:8767/sky.html");
        assert!(deny(
            load(&local, "http://127.0.0.1:8767/api/reset", true).1
        ));
        assert!(deny(
            load(&local, "http://127.0.0.1:8767/sky.html", false).1
        ));
        assert!(deny(
            load(&local, "http://127.0.0.1:8767/sky.html?x=1", true).1
        ));
        assert_eq!(
            load(&local, "http://127.0.0.1:8767/sky.html", true),
            (true, Verdict::Allow)
        );
        // Taken once.
        assert!(deny(load(&local, "http://127.0.0.1:8767/sky.html", true).1));

        // Once the main frame has left for the web, `null` is the web's, even for a load
        // the helper started.
        local.main_frame_to("https://example.com/");
        local.expect_own_load("http://127.0.0.1:8767/sky.html");
        assert!(deny(load(&local, "http://127.0.0.1:8767/sky.html", true).1));

        // A named initiator is judged as before.
        let named =
            RequestPolicy::for_location(&PageLocation::Web("http://localhost:3000/".into()));
        assert_eq!(
            named.check_main_frame_from(
                "http://localhost:3000/",
                Some("http://localhost:3000"),
                false
            ),
            Verdict::Allow
        );

        // A LAN address whose source opted in: its own first load passes, and a later
        // opaque load to it doesn't.
        let opted = RequestPolicy::for_page(&PageSpec {
            location: PageLocation::Web("http://192.168.1.10:8080/".into()),
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network: true,
            page_api: None,
        });
        assert_eq!(
            load(&opted, "http://192.168.1.10:8080/", true),
            (true, Verdict::Allow)
        );
        assert!(deny(load(&opted, "http://192.168.1.10:8080/", true).1));

        // A source from the internet gains nothing: its own load isn't local anyway, and a
        // local target from it stays refused, redirect or not.
        let web = RequestPolicy::for_location(&PageLocation::Web("https://example.com/".into()));
        let (own, verdict) = load(&web, "https://example.com/", true);
        assert_eq!(verdict, Verdict::Allow);
        assert!(deny(redirect(&web, own, "http://127.0.0.1/")));
    }

    /// #347: a page from the internet can't reach this computer or the local network.
    #[test]
    fn a_web_page_may_not_reach_the_local_network() {
        let local = [
            "http://127.0.0.1:8080/api",
            "ws://127.0.0.1:8080/",
            "wss://localhost/",
            "http://LOCALHOST./",
            "http://app.localhost/",
            "http://[::1]:4455/",
            "http://[::ffff:192.168.1.1]/",
            "http://[::7f00:1]/",
            "http://[::127.0.0.1]:8080/",
            "http://[::c0a8:101]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://0.0.0.0:80/",
            "http://10.0.0.1/",
            "http://172.16.5.4/",
            "http://192.168.1.1/admin",
            "http://169.254.169.254/latest/meta-data",
            "http://100.100.1.1/",
            "http://nas/",
            "http://router.lan/",
            "http://printer.local/",
            "http://box.home.arpa/",
            "http://user:pw@192.168.0.10:8000/",
        ];
        let public = [
            "https://example.com/x.js",
            "wss://chat.example.net/socket",
            "http://172.32.0.1/",
            "http://100.128.0.1/",
            "http://8.8.8.8/",
            "http://[2606:4700::1111]/",
            "http://[::808:808]/",
            // `@` inside the path isn't userinfo.
            "https://example.com/@127.0.0.1",
        ];

        let web = RequestPolicy::for_location(&PageLocation::Web("https://example.com/".into()));
        for url in local {
            assert!(deny(web.check(url)), "{url} was allowed");
        }
        for url in public {
            assert_eq!(web.check(url), Verdict::Allow, "{url}");
        }
        assert_eq!(web.denied(), local.len() as u64);
        // And Chromium's Local Network Access prompt is refused for it (`permission.rs`).
        assert!(!web.local_allowed_from(None));

        // The source opted in.
        let spec = PageSpec {
            location: PageLocation::Web("https://example.com/".into()),
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network: true,
            page_api: None,
        };
        let allowed = RequestPolicy::for_page(&spec);
        assert!(allowed.local_allowed_from(None));
        for url in local.iter().chain(&public) {
            assert_eq!(allowed.check(url), Verdict::Allow, "{url}");
        }
        // Without the opt-in, `for_page` refuses as `for_location` does.
        let refused = RequestPolicy::for_page(&PageSpec {
            local_network: false,
            page_api: None,
            ..spec
        });
        assert!(deny(refused.check(local[0])));
        assert!(!refused.local_allowed_from(None));

        // A page that is itself local (a dev server, a LAN widget), a local file and a
        // blank page are the user's own: no refusal.
        let root = tree("local");
        for location in [
            PageLocation::Web("http://localhost:3000/overlay".into()),
            PageLocation::Web("http://192.168.1.20/widget".into()),
            PageLocation::File(root.join("page/index.html")),
            PageLocation::Blank,
        ] {
            let policy = RequestPolicy::for_location(&location);
            assert!(policy.local_allowed_from(None), "{location:?}");
            for url in local {
                assert_eq!(policy.check(url), Verdict::Allow, "{location:?} {url}");
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    fn web_spec(url: &str, local_network: bool) -> PageSpec {
        PageSpec {
            location: PageLocation::Web(url.into()),
            size: jstream_media::FrameSize::new(16, 16).expect("size"),
            fps: 30,
            css: String::new(),
            script: String::new(),
            local_network,
            page_api: None,
        }
    }

    /// Whether `initiator` may reach a local target, by both of the policy's answers:
    /// the request check and Chromium's prompt.
    fn reaches(policy: &RequestPolicy, initiator: Option<&str>) -> bool {
        let by_request =
            policy.check_from("http://127.0.0.1:8080/api", initiator) == Verdict::Allow;
        assert_eq!(
            by_request,
            policy.local_allowed_from(initiator),
            "{initiator:?}: the request check and the prompt disagree"
        );
        // A public target is never refused, whoever asks.
        assert_eq!(
            policy.check_from("https://cdn.example.org/x.js", initiator),
            Verdict::Allow
        );
        by_request
    }

    /// #721: a source's local-network opt-in covers its own origin only, never a
    /// third-party frame inside it.
    #[test]
    fn the_opt_in_covers_only_the_sources_own_origin() {
        let policy = RequestPolicy::for_page(&web_spec("https://example.com/overlay", true));
        for own in [
            None,
            Some(""),
            Some("https://example.com"),
            Some("https://example.com/"),
            Some("HTTPS://Example.COM.:443"),
        ] {
            assert!(reaches(&policy, own), "{own:?}");
        }
        for other in [
            "https://ads.example.net",
            "https://sub.example.com",
            "http://example.com",
            "https://example.com:8443",
            "https://example.com:x",
            "null",
            "file://",
        ] {
            assert!(!reaches(&policy, Some(other)), "{other}");
        }
        // A document that is itself local is the user's own, wherever it sits.
        for local in [
            "http://localhost:3000",
            "http://192.168.1.20",
            "http://[::1]:4455",
        ] {
            assert!(reaches(&policy, Some(local)), "{local}");
        }
        assert_eq!(policy.denied(), 7);

        // Without the opt-in, the source's own origin may not either.
        let refused = RequestPolicy::for_page(&web_spec("https://example.com/overlay", false));
        for origin in [None, Some("https://example.com"), Some("null")] {
            assert!(!reaches(&refused, origin), "{origin:?}");
        }
        assert!(reaches(&refused, Some("http://localhost:3000")));

        // A page whose own host is local: its own origin may, an internet one inside it
        // may not, nor an opaque one.
        let local =
            RequestPolicy::for_location(&PageLocation::Web("http://localhost:3000/".into()));
        assert!(reaches(&local, None));
        assert!(reaches(&local, Some("http://localhost:3000")));
        assert!(!reaches(&local, Some("https://widgets.example.net")));
        assert!(!reaches(&local, Some("null")));
    }

    /// #2082: an opaque frame that a frame from the web made inside a file page is judged
    /// as that web frame, not as the file page: no local network, no files. The file
    /// page's own opaque frames keep its access.
    #[test]
    fn an_opaque_frame_a_web_frame_made_inside_a_file_page_is_the_web_s() {
        let root = tree("opaque-frames");
        let page = root.join("page/index.html");
        let file = RequestPolicy::for_location(&PageLocation::File(page.clone()));
        file.main_frame_to(&file_url(&page));
        let own_file = file_url(&root.join("page/img/a.png"));
        let frames = |urls: &[&str]| urls.iter().map(|u| (*u).to_owned()).collect::<Vec<_>>();
        // The file page's own sandboxed frame, and a `data:` frame inside that.
        for chain in [
            frames(&["about:srcdoc", &file_url(&page)]),
            frames(&["data:text/html,x", "about:srcdoc", &file_url(&page)]),
            frames(&["blob:null/0d2c", &file_url(&page)]),
        ] {
            let initiator = RequestPolicy::initiator_in(Some("null"), &chain);
            assert_eq!(initiator, Some("null"), "{chain:?}");
            assert!(reaches(&file, initiator), "{chain:?}");
            assert_eq!(file.check_from(&own_file, initiator), Verdict::Allow);
        }
        // One a third-party frame made, however deep, is that frame's.
        for chain in [
            frames(&[
                "about:srcdoc",
                "https://widgets.example.net/w",
                &file_url(&page),
            ]),
            frames(&[
                "data:text/html,x",
                "about:srcdoc",
                "https://widgets.example.net/w",
                "about:srcdoc",
                &file_url(&page),
            ]),
            frames(&[
                "about:srcdoc",
                "blob:https://widgets.example.net/0d2c",
                &file_url(&page),
            ]),
        ] {
            let initiator = RequestPolicy::initiator_in(Some("null"), &chain);
            assert!(
                initiator.is_some_and(|i| i.contains("widgets.example.net")),
                "{chain:?}: {initiator:?}"
            );
            assert!(!reaches(&file, initiator), "{chain:?}");
            assert_eq!(
                file.check_from(&own_file, initiator),
                Verdict::Deny(NOT_A_FILE_PAGE)
            );
        }
        // A file initiator is judged the same way; a web one, and none, are kept.
        let web_chain = frames(&["about:srcdoc", "https://widgets.example.net/", "file:///x"]);
        assert!(
            RequestPolicy::initiator_in(Some("file://"), &web_chain)
                .is_some_and(|i| i.starts_with("https://widgets"))
        );
        assert_eq!(
            RequestPolicy::initiator_in(Some("https://a.example"), &web_chain),
            Some("https://a.example")
        );
        assert_eq!(RequestPolicy::initiator_in(None, &web_chain), None);
        // A third-party frame never loads the folder's files itself either.
        assert_eq!(
            file.check_from(&own_file, Some("https://widgets.example.net")),
            Verdict::Deny(NOT_A_FILE_PAGE)
        );
        // Nor does a local one: the folder is the file page's own.
        assert_eq!(
            file.check_from(&own_file, Some("http://localhost:3000")),
            Verdict::Deny(NOT_A_FILE_PAGE)
        );
        // A third-party frame can't make itself (or another frame) a `data:` or `about:`
        // document, which would have no web frame above it; the page's own frames can.
        let data = "data:text/html,<script>fetch('http://192.168.1.1/')</script>";
        let widget = "https://widgets.example.net/w";
        for (url, initiator, current) in [
            (data, Some("https://widgets.example.net"), ""),
            (
                "DATA:text/html,x",
                Some("http://localhost:3000"),
                "about:blank",
            ),
            (data, Some("null"), widget),
            (data, None, "blob:https://widgets.example.net/0d2c"),
            ("about:blank", None, widget),
            ("about:srcdoc", Some("null"), widget),
            // A frame made blank, perhaps by the web, can't go on to data:.
            (data, None, "about:blank"),
        ] {
            assert_eq!(
                file.check_subframe_from(url, initiator, current),
                Verdict::Deny(WEB_DATA_FRAME),
                "{url} from {initiator:?} in {current}"
            );
        }
        for (initiator, current) in [
            (Some("file://"), ""),
            (None, &*file_url(&page)),
            (None, "data:text/html,x"),
        ] {
            assert_eq!(
                file.check_subframe_from(data, initiator, current),
                Verdict::Allow
            );
        }
        assert_eq!(
            RequestPolicy::for_location(&PageLocation::Blank)
                .check_subframe_from(data, None, widget),
            Verdict::Deny(WEB_DATA_FRAME)
        );
        // A web page's frames are judged by their own origins already.
        assert_eq!(
            RequestPolicy::for_location(&PageLocation::Web("https://a.example/".into()))
                .check_subframe_from(data, Some("https://widgets.example.net"), widget),
            Verdict::Allow
        );
        // A frame from the web may still go to another web page.
        assert_eq!(
            file.check_subframe_from("https://b.example/", None, widget),
            Verdict::Allow
        );
        // Anything else a frame opens goes past the usual checks.
        assert_eq!(
            file.check_subframe_from(&own_file, Some("https://widgets.example.net"), ""),
            Verdict::Deny(NOT_A_FILE_PAGE)
        );
    }

    /// #721: a file or blank page is the user's own until its main frame navigates to the
    /// web; then an opaque origin inside it is the web's.
    #[test]
    fn a_file_or_blank_page_that_navigates_to_the_web_loses_local_access() {
        let root = tree("navigate");
        let page = root.join("page/index.html");
        let file = RequestPolicy::for_location(&PageLocation::File(page.clone()));
        // The source's own load, then what its document asks for.
        assert_eq!(file.check(&file_url(&page)), Verdict::Allow);
        file.main_frame_to(&file_url(&page));
        for own in [None, Some("null"), Some("file://")] {
            assert!(reaches(&file, own), "{own:?}");
        }
        // A third-party frame inside it is the internet's.
        assert!(!reaches(&file, Some("https://widgets.example.net")));

        file.main_frame_to("https://evil.example/");
        for origin in [Some("null"), Some("file://"), Some("https://evil.example")] {
            assert!(!reaches(&file, origin), "{origin:?}");
        }
        // The browser's own reload, and a local document, still may.
        assert!(reaches(&file, None));
        assert!(reaches(&file, Some("http://localhost:3000")));
        // Back on one of its files, it is its own again.
        file.main_frame_to(&file_url(&root.join("page/img/a.png")));
        assert!(reaches(&file, Some("null")));

        let blank = RequestPolicy::for_location(&PageLocation::Blank);
        assert!(reaches(&blank, Some("null")));
        blank.main_frame_to("https://evil.example/");
        assert!(!reaches(&blank, Some("null")));
        blank.main_frame_to("about:blank");
        assert!(reaches(&blank, Some("null")));

        // A web source's main frame moving doesn't change what its own origin may.
        let web = RequestPolicy::for_page(&web_spec("https://example.com/", true));
        web.main_frame_to("https://elsewhere.example/");
        assert!(reaches(&web, Some("https://example.com")));
        assert!(!reaches(&web, Some("https://elsewhere.example")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn origins_compare_by_scheme_host_and_port() {
        let origin = |url: &str| Origin::parse(url);
        assert_eq!(
            origin("https://Example.com/x"),
            origin("https://example.com:443")
        );
        assert_eq!(origin("ws://a.example:80"), origin("ws://a.example"));
        assert_ne!(origin("http://a.example"), origin("https://a.example"));
        assert_ne!(origin("http://a.example:8080"), origin("http://a.example"));
        assert_eq!(
            origin("http://[::1]:4455"),
            Some(Origin {
                scheme: "http".into(),
                host: "::1".into(),
                port: Some(4455),
            })
        );
        assert_eq!(origin("https://[::1]").and_then(|o| o.port), None);
        for opaque in [
            "null",
            "file://",
            "file:///a",
            "data:text/plain,x",
            "about:blank",
            "http://",
            "http://a:99999",
        ] {
            assert_eq!(origin(opaque), None, "{opaque}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_refused() {
        let root = tree("link");
        std::os::unix::fs::symlink(root.join("secret.txt"), root.join("page/link.txt"))
            .expect("symlink");
        let policy = RequestPolicy::for_location(&PageLocation::File(root.join("page/index.html")));
        assert_eq!(
            policy.check(&file_url(&root.join("page/link.txt"))),
            Verdict::Deny("the file resolves to outside the page's folder")
        );
        // Through a linked folder too.
        std::os::unix::fs::symlink(&root, root.join("page/up")).expect("symlink");
        assert!(deny(
            policy.check(&file_url(&root.join("page/up/secret.txt")))
        ));
        assert_eq!(
            policy.check(&file_url(&root.join("page/up/page/img/a.png"))),
            Verdict::Allow
        );
        assert_eq!(policy.denied(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn paths_compare_by_name_before_anything_is_opened() {
        #[cfg(not(windows))]
        {
            let names = |p: &str| lexical(Path::new(p));
            assert_eq!(
                names("/a/./b/../c"),
                Some(vec!["/".into(), "a".into(), "c".into()])
            );
            assert_eq!(names("/a/.."), Some(vec!["/".into()]));
            assert_eq!(names("/.."), None);
            assert_eq!(names("a/b"), None);
        }
        #[cfg(windows)]
        {
            let names = |p: &str| lexical(Path::new(p));
            assert_eq!(names(r"C:\A\b"), names(r"\\?\c:\a\B"));
            assert_eq!(names(r"\\Server\Share\x"), names(r"\\?\UNC\server\share\X"));
            assert_eq!(names(r"\\.\pipe\x"), None);
            assert_eq!(names(r"\\?\GLOBALROOT\x"), None);
            assert_eq!(names(r"C:\.."), None);
            assert_eq!(names(r"C:a\b"), None);
            assert_eq!(names(r"C:\a\COM1"), None);
            assert_eq!(names(r"C:\a\nul.txt"), None);
            assert_eq!(names(r"C:\a\Con .css"), None);
            assert_eq!(
                names(r"C:\a\com10"),
                Some(vec!["c:".into(), "a".into(), "com10".into()])
            );
            assert_eq!(
                names(r"C:\a\console"),
                Some(vec!["c:".into(), "a".into(), "console".into()])
            );
        }
    }

    /// A URL naming another server, a device or a drive-relative path is refused by name:
    /// the policy never opens it, which on Windows would connect to that server or open
    /// that device.
    #[cfg(windows)]
    #[test]
    fn a_server_or_device_url_is_refused_without_opening_it() {
        let root = tree("unc");
        let policy = RequestPolicy::for_location(&PageLocation::File(root.join("page/index.html")));
        let device = file_url(&root.join("page/COM1.css"));
        for url in [
            "file://attacker.example/share/x.png",
            "file://./pipe/x",
            "file://localhost/%5C%5Cattacker.example/share/x.png",
            "file:///C:overlays/page/x.png",
            device.as_str(),
        ] {
            let verdict = policy.check(url);
            assert!(
                matches!(
                    verdict,
                    Verdict::Deny(
                        "the file is outside the page's folder" | "the file URL is malformed"
                    )
                ),
                "{url}: {verdict:?}"
            );
        }
        assert_eq!(policy.denied(), 5);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn file_urls_decode_to_host_paths() {
        assert_eq!(percent_decode("/a%20b/%C3%A9"), Some("/a b/é".into()));
        assert_eq!(percent_decode("/a%2"), None);
        assert_eq!(percent_decode("/%FF"), None);
        assert_eq!(file_path("/x"), None);
        assert_eq!(file_path("//host"), None);
        #[cfg(not(windows))]
        {
            assert_eq!(file_path("///a/b.html"), Some(PathBuf::from("/a/b.html")));
            assert_eq!(file_path("//localhost/a"), Some(PathBuf::from("/a")));
            assert_eq!(file_path("//server/a"), None);
        }
        #[cfg(windows)]
        {
            assert_eq!(
                file_path("///C:/a/b.html"),
                Some(PathBuf::from(r"C:\a\b.html"))
            );
            assert_eq!(
                file_path("//server/share/a"),
                Some(PathBuf::from(r"\\server\share\a"))
            );
            assert_eq!(file_path("///a/b"), None);
        }
    }
}
