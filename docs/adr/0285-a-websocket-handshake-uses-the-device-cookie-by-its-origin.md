<!-- @doc
id = "ADR-0285"
title = "A WebSocket handshake uses the device cookie by its own Origin"
kind = "adr"
status = "accepted"
tier = "maintainer"
-->

# ADR-0285: A WebSocket handshake uses the device cookie by its own Origin

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0047](0047-browser-pairing-page-and-device-cookie.md) lets a paired browser present
its device token as the `__Host-jstream_device` cookie. A request admitted by the
cookie must also carry `Sec-Fetch-Site: same-origin` or `none`. That keeps out pages on
another port of the same host and pages on a sibling subdomain, because the browser
sends the cookie to those too. ADR-0047 accepted that a browser sending no
`Sec-Fetch-Site` can't use the cookie.

A desktop test of the phone camera
([ADR-0283](0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)) found
that Chromium sends no `Sec-Fetch-Site` on a WebSocket handshake. It does send one on
the page load before it. So Chrome and Edge, on desktop and on Android, get the camera
page and the UI's files with the cookie, but every WebSocket they open on the same
origin is refused (`Refusal::CookieSite`). The phone camera page can't connect, and
neither can the paired web UI over the network. Both depend on that socket.

Every browser sends `Origin` on a WebSocket handshake. It is the
standard defence against cross-site WebSocket hijacking. Unlike `Sec-Fetch-Site`, it
names the exact scheme, host and port of the page that opened the socket. A page on
another port or on a sibling subdomain has a different `Origin`.

<a id="decision"></a>
## Decision
This amends ADR-0047's `Sec-Fetch-Site` rule for one kind of request:

- **A WebSocket handshake** (`Upgrade: websocket`, any case) admitted by the device
  cookie **with no `Sec-Fetch-Site` header** is treated as same-origin only when it
  carries exactly one `Origin` that is **exactly the listener's own**. That means its
  scheme (`https://`), and the host and port of the `Host` it was sent to.
- **A configured extra origin never counts.** It still passes the `Origin` check on the
  host's own listener for the control token, as before, but never stands in for
  `Sec-Fetch-Site` on the cookie.
- **Everything else is unchanged:**
  - A handshake that carries `Sec-Fetch-Site` is judged by it, so `same-site` and
    `cross-site` are still refused.
  - Any other request still needs `Sec-Fetch-Site: same-origin` or `none`.
  - A handshake without `Origin` is refused.
  - The `Host` check, the cookie's exact name, the one-cookie rule, and the cookie being
    for device tokens only on a TLS listener all hold as ADR-0047 says.

<a id="consequences"></a>
## Consequences
- Chromium-based browsers that paired can open their WebSocket with the cookie. That
  makes the phone camera work from Chrome, and the paired web UI over the network too.
- **Protection is unchanged.** On a handshake the cookie is now guarded by `Origin` and
  not by `Sec-Fetch-Site`.
  - **Pages on the same host:** a page on another port or a sibling subdomain can't
    forge `Origin`, so it is still refused.
  - **Native clients:** these can set any header, but they never hold the browser's
    cookie, which is `HttpOnly` and `__Host-`.
  - **Other paths:** the cookie still admits no plain request without `Sec-Fetch-Site`.
- Builders must keep the rule this narrow. A wider use of `Origin` in place of
  `Sec-Fetch-Site` needs another maintainer-tier ADR.
