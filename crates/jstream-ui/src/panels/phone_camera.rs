//! **Connect a phone**, in a Phone camera source's Properties (ADR-0283 decisions 3 and 5).
//!
//! - **One button.** Connect a phone opens a pairing code (`pairing.start`, as the
//!   Devices page does) and shows a QR code of the pairing page with the source's camera
//!   page as where to go next: `https://<address>:<port>/pair?next=/camera/<id>#<code>`.
//!   The code rides in the fragment, which the phone's browser never sends to the server;
//!   the pair page fills it in. The phone scans it, accepts the certificate once, pairs,
//!   and lands on its camera page.
//! - **The link.** Under the QR code, the source's own link,
//!   `https://<address>:<port>/camera/<id>`, for each address the network listener has.
//!   It holds no secret and never changes for this source, so a phone that paired keeps it
//!   as a bookmark and opens it again in a later session with no new code.
//! - **The code is the host's only.** The QR code and code are drawn in this dialog only,
//!   never in a source's picture, so they never reach the program; Done hides them, and
//!   the code runs out on its own (R-SEC-001).
//! - **Without network access** `pairing.start` names no address, and the panel says to
//!   turn on Allow devices on my network (Settings › Devices). A session that pairs no
//!   devices says so.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md

use crate::app::SessionContext;
use crate::pairing::{OpenCode, countdown, start};
use jstream_control::protocol::{NetworkAccess, SourceId};
use leptos::prelude::*;
use leptos::task::spawn_local;
use qrcode::{Color, QrCode};

/// The pairing page's address that a phone scans: the pairing page on the network
/// listener's first address, going next to `source_id`'s camera page, with `code` in
/// the fragment.
pub fn pairing_link(network: &NetworkAccess, source_id: &SourceId, code: &str) -> Option<String> {
    let base = network.urls.first()?.trim_end_matches('/');
    Some(format!(
        "{base}/pair?next=/camera/{}#{code}",
        source_id.as_str()
    ))
}

/// The source's camera link on each of the network listener's addresses.
pub fn camera_links(network: &NetworkAccess, source_id: &SourceId) -> Vec<String> {
    network
        .urls
        .iter()
        .map(|url| {
            format!(
                "{}/camera/{}",
                url.trim_end_matches('/'),
                source_id.as_str()
            )
        })
        .collect()
}

/// `text` as a QR code: its width in modules, with no quiet zone, and an SVG path that
/// draws its dark modules one unit square each. `None` when it doesn't fit a QR code.
pub fn qr_path(text: &str) -> Option<(usize, String)> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let mut path = String::new();
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            let (x, y) = (index % width, index / width);
            path.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    Some((width, path))
}

/// What the panel shows.
#[derive(Clone)]
enum Shown {
    /// Nothing yet: the button.
    Idle,
    /// An open code, with its seconds left, on a listener with these addresses.
    Code(OpenCode, NetworkAccess, u32),
    /// The code ran out.
    Expired,
    /// A sentence: no network access, no pairing, or a failed call.
    Note(String),
}

/// Why a code opened with no network address can't reach a phone.
const NO_NETWORK: &str = "A phone can't reach JStream yet. Turn on Allow devices on my network in Settings › Devices, then try again.";

/// Connect a phone, for the Phone camera source `source_id`.
#[component]
pub fn PhoneCamera(
    /// The Phone camera source whose link and QR code it shows.
    source_id: SourceId,
) -> impl IntoView {
    let session = expect_context::<SessionContext>();
    let shown = RwSignal::new(Shown::Idle);
    // Bumped by each new code, so an older countdown stops.
    let codes = StoredValue::new(0u64);
    let tick = move |mine: u64| {
        fn step(shown: RwSignal<Shown>, codes: StoredValue<u64>, mine: u64) {
            set_timeout(
                move || {
                    if codes.try_get_value() != Some(mine) {
                        return;
                    }
                    let left = shown
                        .try_update(|shown| match shown {
                            Shown::Code(_, _, left) => {
                                *left = left.saturating_sub(1);
                                *left
                            }
                            _ => 0,
                        })
                        .unwrap_or(0);
                    if left == 0 {
                        if matches!(shown.get_untracked(), Shown::Code(..)) {
                            shown.try_set(Shown::Expired);
                        }
                        return;
                    }
                    step(shown, codes, mine);
                },
                std::time::Duration::from_secs(1),
            );
        }
        step(shown, codes, mine);
    };
    let connect = move || {
        let Some(s) = session.get() else { return };
        spawn_local(async move {
            let next = match start(&*s.control).await {
                Ok(Some(code)) => match code.network.clone() {
                    Some(network) if !network.urls.is_empty() => {
                        let left = code.expires_in_secs;
                        Shown::Code(code, network, left)
                    }
                    _ => Shown::Note(NO_NETWORK.into()),
                },
                Ok(None) => Shown::Note("This session can't pair devices.".into()),
                Err(problem) => Shown::Note(problem),
            };
            let opened = matches!(next, Shown::Code(..));
            let Some(mine) = codes.try_update_value(|n| {
                *n += 1;
                *n
            }) else {
                return;
            };
            shown.try_set(next);
            if opened {
                tick(mine);
            }
        });
    };
    let done = move || {
        codes.update_value(|n| *n += 1);
        shown.set(Shown::Idle);
    };
    let body = move || {
        match shown.get() {
        Shown::Idle => view! {
            <p class="pairing-help">
                "Send a phone's or tablet's camera and microphone here over your network."
            </p>
            <button type="button" class="secondary" on:click=move |_| connect()>
                "Connect a phone…"
            </button>
        }
        .into_any(),
        Shown::Code(code, network, left) => {
            let link = pairing_link(&network, &source_id, &code.code).unwrap_or_default();
            let qr = qr_path(&link).map(|(width, path)| {
                let view_box = format!("-4 -4 {} {}", width + 8, width + 8);
                view! {
                    <svg class="phone-qr" viewBox=view_box role="img" aria-label="QR code that pairs a phone and opens this camera">
                        <rect x="-4" y="-4" width=width + 8 height=width + 8 fill="#fff" />
                        <path d=path fill="#000" />
                    </svg>
                }
            });
            let links = camera_links(&network, &source_id)
                .into_iter()
                .map(|url| view! { <li><code>{url}</code></li> })
                .collect::<Vec<_>>();
            view! {
                <p class="pairing-help">
                    "Scan this with the phone's camera. The browser warns about the certificate: continue only if it shows this fingerprint:"
                </p>
                <p class="pairing-fingerprint"><code>{network.fingerprint.clone()}</code></p>
                {qr}
                <p class="pairing-help">
                    "The code in it works once, for " {countdown(left)} ". Or type "
                    <code class="phone-code">{code.code.clone()}</code>
                    " on the pairing page."
                </p>
                <p class="pairing-help">
                    "Once paired, this link always opens this camera. Bookmark it on the phone:"
                </p>
                <ul class="pairing-urls">{links}</ul>
                <button type="button" class="secondary" on:click=move |_| done()>"Done"</button>
            }
            .into_any()
        }
        Shown::Expired => view! {
            <p class="pairing-help">"The code ran out. A phone that paired opens its bookmarked link."</p>
            <button type="button" class="secondary" on:click=move |_| connect()>"New code"</button>
        }
        .into_any(),
        Shown::Note(note) => view! {
            <p class="pairing-help" role="status">{note}</p>
            <button type="button" class="secondary" on:click=move |_| connect()>"Try again"</button>
        }
        .into_any(),
    }
    };
    view! { <div class="phone-camera">{body}</div> }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network() -> NetworkAccess {
        NetworkAccess {
            urls: vec![
                "https://studio.local:4456/".into(),
                "https://192.168.1.5:4456/".into(),
            ],
            fingerprint: "AB:CD".into(),
        }
    }

    #[test]
    fn the_qr_code_pairs_and_goes_to_the_sources_camera_page() {
        let source = SourceId::new("phone_1");
        assert_eq!(
            pairing_link(&network(), &source, "ABCD-EFGH").as_deref(),
            Some("https://studio.local:4456/pair?next=/camera/phone_1#ABCD-EFGH")
        );
        assert_eq!(
            camera_links(&network(), &source),
            [
                "https://studio.local:4456/camera/phone_1",
                "https://192.168.1.5:4456/camera/phone_1"
            ]
        );
        let none = NetworkAccess {
            urls: Vec::new(),
            fingerprint: String::new(),
        };
        assert_eq!(pairing_link(&none, &source, "X"), None);
    }

    #[test]
    fn a_link_draws_as_a_square_qr_code() {
        let (width, path) =
            qr_path("https://studio.local:4456/pair?next=/camera/phone_1#ABCD-EFGH").expect("fits");
        // Version 3 or 4 for a link this long: 29 or 33 modules a side.
        assert!((21..=41).contains(&width), "{width}");
        // The three finder patterns' corners are dark.
        for corner in [
            "M0 0h",
            &format!("M{} 0h", width - 1),
            &format!("M0 {}h", width - 1),
        ] {
            assert!(path.contains(corner), "{corner}");
        }
    }
}
