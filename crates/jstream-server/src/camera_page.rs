//! `GET /camera/<source id>` ([`CAMERA_PAGE_PREFIX`]): the page a phone or tablet sends
//! its camera from, into one `remote_camera` source
//! ([ADR-0283](../../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)).
//!
//! - **A paired device's page.** Unlike `/pair`, it is served only to a request that
//!   presents a credential, after the same `Host`, `Origin` and `Sec-Fetch-Site` checks
//!   as every UI path (`Gate::admit`): on the network listener that is a device token,
//!   usually the `__Host-jstream_device` cookie. A request without one gets a `401`
//!   like the UI's: on a TLS listener that pairs, a static page (under a policy that
//!   loads and runs nothing) that links to the pairing page with the camera link as
//!   where to go after pairing (`/pair?next=/camera/<id>`), and with no `Basic`
//!   challenge, since a phone has no control token to type and the network listener
//!   refuses one; elsewhere the UI's own `401`. Nothing else is answered before the
//!   token check (R-SEC-002).
//! - **The link is the source's.** The source ID is the graph's stable ID, so the link
//!   stays the same across sessions, and a bookmarked link keeps feeding the same source.
//!   An ID that can't be a source ID is 404. Whether the source exists, and is a
//!   `remote_camera`, is the engine's answer to the page's `camera.attach`.
//! - **A fixed page** built into the server ([`PAGE`], `camera.html`): one inline script
//!   that opens the protocol's WebSocket with the cookie, sends `hello` and
//!   `camera.attach`, captures with `getUserMedia`, encodes with WebCodecs and sends the
//!   frames. It holds no engine data and no secret. The server fills in the protocol
//!   version it speaks, so the page's `hello` always matches.
//! - **The microphone tap** is `GET /camera-worklet.js` ([`WORKLET_PATH`]), an
//!   `AudioWorklet` module the page loads from its own origin, behind the same checks.
//! - **Headers.** Those of a UI page (`ui.rs`): the nonce CSP, `nosniff`, `no-cache`
//!   and `no-referrer`. `GET` and `HEAD` only; any other method is 405.

use crate::App;
use crate::gate;
use crate::listener::Accepted;
use crate::ui::{NONCE_PLACEHOLDER, PAIR_LINK_POLICY, challenge, csp, nonce, set_page_headers};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

/// Where camera links start: `/camera/<source id>`.
pub const CAMERA_PAGE_PREFIX: &str = "/camera";

/// The route the camera page is served on.
pub(crate) const CAMERA_PAGE_ROUTE: &str = "/camera/{source_id}";

/// The path of the page's microphone tap.
pub const WORKLET_PATH: &str = "/camera-worklet.js";

/// The page, with trunk's nonce placeholder where the nonce goes.
const PAGE: &str = include_str!("camera.html");

/// The microphone tap.
const WORKLET: &str = include_str!("camera-worklet.js");

/// Where the page's protocol version goes.
const PROTOCOL_PLACEHOLDER: &str = "{{PROTOCOL_MINOR}}";

/// The longest source ID a link may name.
const MAX_ID: usize = 128;

/// Whether `id` can be a source ID in a link: 1 to [`MAX_ID`] letters, digits, `_` or
/// `-`, so it never needs escaping in a path or a page.
pub(crate) fn link_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The camera link for `source_id` on a server whose base URL is `base`
/// (`https://<host>:<port>/`), or `None` for an ID a link can't name.
pub fn camera_link(base: &str, source_id: &str) -> Option<String> {
    link_id(source_id).then(|| {
        format!(
            "{}{CAMERA_PAGE_PREFIX}/{source_id}",
            base.trim_end_matches('/')
        )
    })
}

/// `GET /camera/<source id>`.
pub(crate) async fn handle(
    State(app): State<Arc<App>>,
    ConnectInfo(accepted): ConnectInfo<Accepted>,
    Path(source_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if !link_id(&source_id) {
        return (StatusCode::NOT_FOUND, "not found\n").into_response();
    }
    let body = PAGE.replace(
        PROTOCOL_PLACEHOLDER,
        &jstream_protocol::PROTOCOL_VERSION.minor.to_string(),
    );
    let next = format!("{CAMERA_PAGE_PREFIX}/{source_id}");
    serve(&app, &accepted, &method, &headers, &body, true, &next)
}

/// `GET /camera-worklet.js`.
pub(crate) async fn worklet(
    State(app): State<Arc<App>>,
    ConnectInfo(accepted): ConnectInfo<Accepted>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    serve(&app, &accepted, &method, &headers, WORKLET, false, "")
}

/// Checks the request as a UI path is checked, then answers with `body`: the page
/// (`html`, its nonce filled in) or the worklet. A request with no credential is sent to
/// pair, then to `next`.
fn serve(
    app: &App,
    accepted: &Accepted,
    method: &Method,
    headers: &HeaderMap,
    body: &str,
    html: bool,
    next: &str,
) -> Response {
    let credential = match app.gate.admit(headers, accepted.peer, accepted.on()) {
        Ok(credential) => credential,
        Err(refusal) if refusal.is_credential() => {
            let tls = app.tls(accepted) && app.pairs();
            return if tls && html {
                pair_first(next)
            } else {
                challenge(tls)
            };
        }
        Err(refusal) => return refusal.into_response(),
    };
    accepted.request_read();
    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
            "the camera page is read-only: GET requests\n",
        )
            .into_response();
    }
    // The gate accepted `Host`, so it is one of the server's own names.
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let mut response = if html {
        let Some(nonce) = nonce() else {
            tracing::warn!("no random source for a CSP nonce");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let mut response = body.replace(NONCE_PLACEHOLDER, &nonce).into_response();
        set_page_headers(
            &mut response,
            "text/html; charset=utf-8",
            &csp(host, Some(&nonce), app.tls(accepted)),
        );
        response
    } else {
        let mut response = body.to_owned().into_response();
        set_page_headers(
            &mut response,
            "text/javascript; charset=utf-8",
            &csp(host, None, app.tls(accepted)),
        );
        response
    };
    gate::renew_cookie(&credential, headers, &mut response);
    response
}

/// The `401` a camera page answers a browser with no credential: a static page that
/// links to the pairing page, going to `next` once paired. `next` is a camera page's
/// path, which [`link_id`] keeps to letters, digits, `_` and `-`, so it needs no escaping.
fn pair_first(next: &str) -> Response {
    let page = format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>JStream camera</title>\n\
<p>This phone isn't paired with JStream yet. \
<a href=\"/pair?next={next}\">Pair it</a> with a code from the host, \
or scan the QR code in the camera source's Properties.</p>\n"
    );
    let mut response = (StatusCode::UNAUTHORIZED, page).into_response();
    set_page_headers(&mut response, "text/html; charset=utf-8", PAIR_LINK_POLICY);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_ids_make_links() {
        assert!(link_id("src_phone-2"));
        for bad in ["", "a/b", "a.b", "a b", "%2e", &"x".repeat(MAX_ID + 1)] {
            assert!(!link_id(bad), "{bad:?}");
        }
        assert_eq!(
            camera_link("https://192.168.1.5:4456/", "src_phone").as_deref(),
            Some("https://192.168.1.5:4456/camera/src_phone")
        );
        assert_eq!(
            camera_link("https://studio.local:4456", "src_phone").as_deref(),
            Some("https://studio.local:4456/camera/src_phone")
        );
        assert_eq!(camera_link("https://studio.local:4456/", "a/b"), None);
    }

    #[test]
    fn the_page_speaks_the_protocol_and_sends_camera_frames() {
        assert!(PAGE.contains(PROTOCOL_PLACEHOLDER));
        assert!(PAGE.contains(NONCE_PLACEHOLDER));
        assert!(PAGE.contains("\"camera.attach\"") && PAGE.contains("\"camera.detach\""));
        assert!(PAGE.contains("/api/v1/ws") && PAGE.contains(WORKLET_PATH));
        assert!(WORKLET.contains("registerProcessor(\"jstream-capture\""));
    }
}
