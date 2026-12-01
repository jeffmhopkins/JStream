<!-- @doc
id = "THREAT-MODEL"
title = "Threat model"
kind = "reference"
status = "active"
review_every = "90d"
-->

# Threat model

What JStream protects, from whom, where the trust boundaries are, and which controls
hold each one. It describes `main`. Work still in a pull request is named by its PR
number and marked **in flight**; a control is only counted once it has merged.

The promises a vulnerability report is judged against are in
[SECURITY › What JStream promises](../../SECURITY.md#scope), and the binding rules are
`R-SEC-*` in [RULES](../RULES.md#security). This page explains why those rules exist
and what they leave open. Each open gap is a GitHub issue, listed in
[Known gaps](#gaps); none of them breaks a promise in SECURITY.md today.

<a id="assets"></a>
## Assets
<!-- @section
depends_on = ["docs/RULES.md#R-SEC-001", "docs/RULES.md#R-SEC-004"]
-->

| Asset | Why it matters | Where it lives |
|---|---|---|
| Stream keys | Anyone holding one can broadcast as the user's channel | OS credential store only ([R-SEC-001](../RULES.md#R-SEC-001)); Windows Credential Manager, and the macOS Keychain ([ADR-0063](../adr/0063-macos-platform-support.md)), which the daemon uses where it is live on macOS (#639); and on Linux ([ADR-0071](../adr/0071-linux-secret-store.md)) the Secret Service, else a `0600` plaintext file (see [Secrets](#secrets)), which the daemon uses where it is live on 64-bit Linux (#1016) |
| YouTube OAuth refresh token | Manages the user's channel (the `youtube` scope) | OS credential store; access tokens stay in memory |
| Control token | Full control of the engine, by design ([ADR-0006](../adr/0006-mcp-full-access.md)), including every stream key's use | The daemon's token file (user-chosen path); the desktop app's is in memory and new on every start, or with `--mcp` the user-only `token` file in its data folder, reused across starts; the macOS and Linux tester launchers put it on the clipboard for two minutes (see [Server](#server)) |
| Paired device tokens | Same power as the control token ([ADR-0044](../adr/0044-pairing-remote-browsers.md)) | A digest in the devices file beside the token file; the device's own copy; a browser's in a cookie, once there is a TLS listener |
| The program and preview video | What the user chose not to broadcast yet (the preview scene) | Engine memory, the virtual camera's shared textures, `video.snapshot` |
| Local files | Asset paths and recording paths reach the file system | Wherever the user (or a token holder) points them |
| The machine itself | Native plugins, decoders and a browser engine run inside or beside the engine | — |

No telemetry leaves the machine, and logs and crash reports stay local
([R-SEC-004](../RULES.md#R-SEC-004)).

The desktop app may `GET`
[GitHub's public releases list](https://api.github.com/repos/jeffmhopkins/JStream/releases?per_page=20)
to compare the running version with the latest release, pre-releases included. The
request sends no body, no token and no version: its user agent is the fixed word
`JStream`, and GitHub sees the machine's address. It runs when the user chooses Help ›
Check for updates, and once at launch only when Settings › General › Check for updates
is on, which stays off until the user turns it on. A failure is silent at launch and
shown by the menu item. Nothing is downloaded or installed. That read is not telemetry.

<a id="attackers"></a>
## Who we defend against
<!-- @section
-->

| Attacker | What they start with | In scope? |
|---|---|---|
| A web page in the user's own browser | JavaScript on a foreign origin; can try `ws://127.0.0.1:<port>` and DNS rebinding | Yes: it must get nothing |
| A device on the LAN or internet | Network access to the machine | Yes: listeners bind `127.0.0.1` by default; remote access only through pairing, on the opt-in TLS-only network listener ([ADR-0104](../adr/0104-network-listener-over-tls.md)), which admits paired devices and never the control token (see [Server](#server)) |
| A page shown by a browser source | Arbitrary HTML and JavaScript, rendered by the engine's own helper | Yes: untrusted content ([ADR-0021](../adr/0021-browser-source.md)) |
| A crafted file | A collection file, image, font or media file someone shares | Yes: parsing must not crash the engine or reach outside its asset roots |
| A hostile streaming server or network | Controls the RTMP(S) or YouTube endpoint's replies | Yes: TLS is verified; its text is untrusted |
| Text an MCP agent reads | Source names, window titles and application names (`capture.targets`, [ADR-0085](../adr/0085-capture-target-names-marked-as-remote-text.md)), chat (later), server error text (an `action_failed` `reason`, a failed output's `reason`, [ADR-0296](../adr/0296-an-output-failure-reason-is-marked-as-remote-text-by-its-description.md)) | Yes: it may carry instructions (prompt injection) |
| A WASM plugin | Code the user installed | Yes: sandboxed by default ([R-SEC-003](../RULES.md#R-SEC-003)) |
| A CLAP plugin or WGSL effect pack | Native code, or GPU code, the user installed or an agent wrote with `pack.write` ([ADR-0097](../adr/0097-agents-write-effect-packs.md)) | Partly: CLAP gets crash isolation, not a security sandbox ([ADR-0035](../adr/0035-clap-plugins-out-of-process.md)); WGSL is validated, not bounded |
| Another process of the same user | Everything the user can do | No: it can read the token file and the credential store anyway |
| Another local user, or a service | Its own account on the same machine | Yes for files and shared memory JStream creates |
| An administrator or SYSTEM | Full control of the machine | No |

<a id="boundaries"></a>
## Trust boundaries
<!-- @section
-->

```text
 user's browser ──┐                          ┌── RTMP(S) server, YouTube API (TLS verified)
 LAN (paired) ────┤  Host/Origin/token gate  │
 CLI, desktop UI ─┼─► jstream-server ─► engine (jstream-core) ─┤
 MCP client ──────┘   WS, /mcp, UI files     │   │   │         └── credential store (OS)
                                             │   │   └── shared memory ─► Frame Server (vcam)
               collection, asset files ──────┘   └── helper processes: browser pages, CLAP hosts
```

Every arrow into the engine crosses one of seven boundaries:

1. **The control API** (WebSocket, MCP over HTTP, static UI files): one gate for all of
   them. See [Control server](#server).
2. **Files**: the collection, assets, recordings. See [Files and decoders](#files).
3. **Helper processes**: browser pages and CLAP hosts. See [Browser source](#browser)
   and [Plugins](#plugins).
4. **Shared memory to other processes**: the virtual camera. See [Virtual camera](#vcam).
5. **The network out**: streaming servers, Google, and, when the user asks or has turned
   the launch check on, GitHub's releases API (see [Assets](#assets)). See
   [Secrets](#secrets).
6. **LAN inputs outside TLS**: JTunnel senders, once the person turns receiving on
   and accepts one. See [LAN inputs](#lan-inputs).
7. **The cast output's media server and channel**: while a cast output is live, the
   program goes to one Cast device over plain HTTP. See [Cast output](#cast).

<a id="server"></a>
## Control server
<!-- @section
covers = [
  "crates/jstream-server/src/lib.rs",
  "crates/jstream-server/src/gate.rs",
  "crates/jstream-server/src/config.rs",
  "crates/jstream-server/src/listener.rs",
  "crates/jstream-server/src/session.rs",
  "apps/jstream-daemon/src/token.rs",
  "apps/jstream-daemon/src/args.rs",
  "crates/jstream-server/src/token_file.rs",
  "crates/jstream-server/src/network.rs",
  "crates/jstream-server/src/identity.rs",
]
depends_on = ["docs/RULES.md#R-SEC-002", "docs/adr/0006-mcp-full-access.md", "docs/adr/0104-network-listener-over-tls.md", "docs/adr/0130-browsers-keep-no-certificate-pin-v2.md"]
-->

**Threats:** a foreign web page driving the API (CSRF, DNS rebinding), a network peer,
a stolen token, local denial of service.

**Controls on main:**
- The host's listener in [`jstream-server`](../../crates/jstream-server/README.md) carries the
  WebSocket API, MCP and (when configured) the UI's static files. Every request passes
  the same gate: `Host` must name the listener (`127.0.0.1`, `localhost` or `[::1]` with
  its port, or a configured extra), which defeats DNS rebinding; `Origin`, when present,
  must be that host or a configured extra, so a foreign page's WebSocket upgrade is
  refused; then the token, as a bearer token, a Basic password or a WebSocket
  subprotocol ([R-SEC-002](../RULES.md#R-SEC-002)). The token may also be a paired
  device's, accepted only on loopback or a TLS listener, or the host UI's own token
  (`ServerConfig::ui_token`, ADR-0131), which the desktop app makes at launch and keeps
  only in memory; it grants what the control token does, and the network listener
  refuses it as it refuses the control token. `POST /api/v1/pair` is the one request
  answered without one, only while a pairing code is open (see [Pairing](#pairing)).
- The server keeps only a BLAKE3 digest of the token and compares digests in constant
  time. Tokens are 32 bytes from the OS random source. Header values are never logged.
- The daemon's own listener binds `127.0.0.1`, with no flag to bind it elsewhere.
  **Network access** ([ADR-0104](../adr/0104-network-listener-over-tls.md)) is a second
  listener the person turns on with `--lan`, or in the desktop app with Settings ›
  Devices › "Allow devices on my network" (the server's `tls` feature,
  `ServerConfig::network`); it is off by default. The desktop app keeps that switch in
  its data folder and saves it only through its own window's command, never through
  the control API, so no agent, plugin or paired device can turn it on. Turning it off
  closes the listener at once and ends the sessions admitted on it
  ([ADR-0234](../adr/0234-network-access-applies-at-once.md)), and doesn't revoke the
  paired devices, which are
  admitted again if it is turned back on; revoking them ends their access:
  - **TLS only**, with rustls on the ring provider: TLS 1.3 and 1.2 with rustls' default
    suites for them, ALPN `http/1.1`, no client certificates. Plain HTTP gets no answer.
  - **A self-signed certificate made on the host**: an ECDSA P-256 key, made on first use
    and kept with the certificate in one user-only file beside the token file
    (`<token file>.tls`), checked and written like the token file. The key is in no log,
    event, result or snapshot. The certificate names the host name, its `.local` name and
    the machine's addresses. It is never renewed silently: when today's names aren't all
    on it, the daemon says so at startup, and `--lan-renew` makes a new key.
  - **Trust by fingerprint.** The daemon prints the certificate's SHA-256 fingerprint
    with the listener's addresses, and `pairing.start` answers both, so the host UI's
    pairing panel and `jstream pair` show them beside the code. A native client pins it after the person compares it.
    A browser keeps no pin, so a new certificate warning on a paired host means continue
    only if the fingerprint matches the one the host shows
    ([ADR-0130](../adr/0130-browsers-keep-no-certificate-pin-v2.md), which supersedes
    ADR-0114). The `/pair` page says the same next to its code field.
  - **Device tokens only.** The control token, and the host UI's own token, are refused
    there, however they are presented.
    `Host` must be the listener's port with a name the certificate carries or the
    address the connection arrived on, and `Origin`, when present, `https://` and that
    host. Configured extra origins don't apply.
  - **Limits.** It has its own pool of 128 open TCP connections, so the network can't
    use up the host's own UI's. Its TLS handshake runs on the connection's task, within
    the same 10 s header-read deadline. Its WebSocket and MCP sessions count against
    the shared limits below. Its pairing attempts share the code's five (see
    [Pairing](#pairing)).
  - **Where it listens.** Every interface by default, on a fixed port (4456, `--lan-port`),
    so it is also reachable on public Wi-Fi or a VPN the machine joins: `--lan-bind`
    picks one address. On Windows and macOS, the first start can raise the OS firewall's
    prompt.
  - **Announced** unless turned off: while it is open, the host announces it on mDNS
    ([ADR-0233](../adr/0233-announce-the-network-listener-on-mdns.md); see
    [Pairing](#pairing)). The daemon's `--lan-quiet`, or the desktop app's "Let devices
    find JStream on my network" unticked, keeps it quiet.
  The desktop app serves only its window, on an OS-picked port with a token kept in
  memory, unless it is started with `--mcp`: then it binds `127.0.0.1` on a fixed port
  (4455 by default), turns MCP on and takes its token from a token file with the
  daemon's checks, which both hosts share (`jstream_server::token_file`).
- Limits: 4 MiB messages and MCP bodies (one over that and up to 16 MiB is read and
  refused with `too_large`, echoing at most a 256-byte `id`, one larger closes the
  connection or is `413`; [ADR-0074](../adr/0074-too-large-requests.md)), 128 open TCP connections of any kind
  (authenticated or not), 32 WebSocket connections, 64 calls in flight per connection,
  16 MCP sessions, 10 s to send headers and finish the handshake, a bounded event
  outbox, and 45 s for a WebSocket client to answer the server's pings (sent every
  15 s), so a connection that died without a close doesn't keep its slot and session.
- Failed tokens are logged one by one only up to 10 a minute, then counted, so a flood
  of them can't fill the log (#354).
- On Unix the token file is created `0600` and refused if group or others can read it.
  On Windows (#548) the daemon's token (and the desktop app's, with `--mcp`), devices and log files, the desktop app's log file
  (#780), the daemon's and the desktop app's crash reports (#656), and the UI settings
  file both write (ADR-0084), are created with a protected DACL for SYSTEM and the user
  in the same `CreateFileW` call (`jstream_platform_windows::create_private_file`), so
  they never carry their folder's inherited entries. An existing token or devices file
  is refused unless its owner is the user, SYSTEM or Administrators and its DACL grants
  no one else more than reading its descriptor or attributes (`check_private_file`).
  App package and capability SIDs (`S-1-15-2-…`, `S-1-15-3-…`, which a packaged app's
  redirected `%APPDATA%` puts on every file) don't count as anyone else: Windows grants
  an app container only what its user's SIDs are granted too (#1189).
  The UI settings file holds no secret (layouts), so an existing one is read without
  that check; it is still rewritten user-only (`0600` on Unix).
  The daemon's log files and the crash reports are always new files, and the desktop
  app deletes its old log file and creates a new one at each start (`0600` on Unix), so
  nothing existing is checked.

**Accepted:** the token is full access with no tiers ([ADR-0006](../adr/0006-mcp-full-access.md)).
It doesn't expire or rotate; deleting the file and restarting makes a new one. A browser
can be given the control token through the `Basic` prompt, and then holds it as a cached,
ambient credential until it is closed. The macOS tester launcher
([mac-testing](../runbooks/mac-testing.md#script)) puts the token on the clipboard so the
user can paste it into that prompt: for this Mac only (not Universal Clipboard), marked
concealed and transient so clipboard managers skip it, and cleared after two minutes
unless something else was copied, even when the window is closed first. Until then any
app the user runs can read it, sandboxed ones too (which can't read the token file),
and anything the user pastes into gets it. The Linux tester launcher
([linux-testing](../runbooks/linux-testing.md#script)) does the same through `wl-copy`,
`xclip` or `xsel`, and clears it after two minutes unless something else was copied.
It can't mark the copy concealed, so a clipboard manager may keep it, and any program in
the user's desktop session can read it while it is there. Failed tokens are not delayed or locked out:
256 bits can't be guessed, and a lockout would let any local process shut out the real
clients.

The daemon's `--ptz-camera` (ADR-0123, [ADR-0146](../adr/0146-ptz-cameras-shots-and-actions.md))
is the one way to make it send VISCA to a camera: the protocol can't add, change or
remove a camera, so a client with the token, an agent or a paired device can move only
the heads the person listed, by name. An address outside the LAN ranges is refused at
startup, and a reply from anywhere but the camera's own address and port, or one that
isn't VISCA, is dropped and counted; a reply can change only the pose and status
`ptz.list` shows.

The daemon's `--ptz-controller` and `--ptz-controller-allow` (ADR-0123 §5,
[ADR-0152](../adr/0152-a-ptz-controller-drives-scene-cameras.md)), and the desktop app's
"Accept a PTZ controller", saved only by the app's own command
([ADR-0153](../adr/0153-ptz-controller-idle-stop-counters-and-setting.md) §3), are the
ways to make it listen for a PTZ controller: the protocol can't open an endpoint or
change the allowlist. Each endpoint binds one LAN address the person gives, never every
interface, and needs at least one allowed controller address on the LAN; a datagram or
connection from any other address, or one that isn't VISCA, is dropped and counted.
An endpoint is a session of its own on the engine, not a control listener
([R-SEC-002](../RULES.md#R-SEC-002)): what a controller sends becomes only
`scene.drive_camera` and `scene.aim_camera` for the endpoint's target, and the queries
it needs to answer (`studio.get`, `scene.camera_aim`). It moves a scene camera's live
aim, which is never stored or undone; its presets stay in its memory. A drive it
started stops once its controller has been quiet for 5 seconds, or when a TCP
controller's last connection closes (ADR-0153 §1), and `profile.get` counts what each
endpoint answered and dropped (§2). **Accepted:** a
host on the LAN that spoofs an allowed controller's address can move the endpoint's
scene camera within those bounds (ADR-0123 §6).

**Gaps:** #546's Windows hardware pass reported the token file and the daemon's logs
user-only with no inheritance. Still to run on hardware: the devices file after a real
pairing, and the crash reports' DACL (#656), which hasn't run on Windows CI either. So
#344 stays open until those are checked (#546).

<a id="pairing"></a>
## Pairing and remote browsers
<!-- @section
covers = [
  "crates/jstream-server/src/devices.rs",
  "crates/jstream-server/src/admitted.rs",
  "crates/jstream-server/src/pair.rs",
  "crates/jstream-server/src/pair_page.rs",
  "crates/jstream-server/src/asks.rs",
  "crates/jstream-server/src/gate.rs",
  "crates/jstream-server/src/announce.rs",
]
depends_on = ["docs/adr/0044-pairing-remote-browsers.md", "docs/adr/0047-browser-pairing-page-and-device-cookie.md", "docs/adr/0104-network-listener-over-tls.md", "docs/adr/0235-pair-a-device-by-approving-it-on-the-host.md"]
-->

**Built:** codes, device tokens, and the browser pairing page and device cookie (#288),
in [`jstream-server`](../../crates/jstream-server/README.md#design). `pairing.start`
answers and device tokens are accepted only while the server listens on loopback or on a
TLS listener. With the daemon's `--lan` (see [Control server](#server)), devices on the
network pair over the TLS network listener, and browsers pair on its `/pair` page.

**Threats:** guessing a pairing code, a leaked device token, a cookie used cross-site,
a device that should no longer have access.

**Controls** ([ADR-0044](../adr/0044-pairing-remote-browsers.md),
[ADR-0047](../adr/0047-browser-pairing-page-and-device-cookie.md)): one open code at a
time, 40 bits, two minutes, void after five wrong attempts from either listener
together, kept only as a digest. A peer on the network listener can void the open code
with five wrong guesses, which costs the person a new `pairing.start`, but never gets
more guesses at a code than ADR-0044's five;
256-bit device tokens kept as digests, revocable, dropped after 30 days unused; the
browser's copy only as a `__Host-` cookie that is `Secure`, `HttpOnly` and
`SameSite=Strict`, set and read only on a TLS listener, refused when a request carries
it twice or without `Sec-Fetch-Site: same-origin` or `none` (on a WebSocket handshake
without `Sec-Fetch-Site`, without an `Origin` exactly the listener's own,
[ADR-0285](../adr/0285-a-websocket-handshake-uses-the-device-cookie-by-its-origin.md)). A paired browser holds only
its device token, and the cookie is never compared with the control token.

**Accepted:** a device token has the control token's full power ("no tiers"). A paired
browser whose user continues past a certificate warning for a certificate that isn't the
host's hands that device's token to the impostor; revoking the device ends it
([ADR-0130](../adr/0130-browsers-keep-no-certificate-pin-v2.md)). A person who skips the
fingerprint check on first pairing can be fooled by an attacker already in the middle of
that connection ([ADR-0104](../adr/0104-network-listener-over-tls.md)). With `--lan`, anyone
on the network can void each open code with five wrong guesses, so pairing can be
denied while they keep at it, never won; ADR-0044's five are kept rather than giving the
network its own allowance.

**Accepted** ([ADR-0235](../adr/0235-pair-a-device-by-approving-it-on-the-host.md)):
while the server pairs devices, a device may ask to pair instead of typing a code
(`POST /api/v1/pair/ask`), and the host shows the person its name and address with
Allow and Deny. Anyone on the network can ask, so the person can be shown asks they
didn't expect; at most 4 are open at once and one per address, each for at most 2
minutes, and an ask admits no one until a person presses Allow. The name is the
device's own text, shown as data. A device that pairs this way doesn't compare
fingerprints: it trusts the certificate it saw when it asked, so an attacker already in
the middle of that connection at that moment could be the one it trusts, and the person
pressing Allow on an unexpected ask pairs a stranger's device with the control token's
power. The prompt says so, the address helps tell the person's own device apart,
Paired devices lists it for revoking, and the code (with its fingerprint check) stays
for anyone who doesn't want the risk. No ask, name or token is logged beyond `info`,
and no token at all ([R-SEC-001](../RULES.md#R-SEC-001)).

**Accepted** ([ADR-0233](../adr/0233-announce-the-network-listener-on-mdns.md)): while
the network listener is open, the host announces it on mDNS as `_jstream._tcp.local`
(the host name, the port and `v=1`; no fingerprint, version or project), unless the
desktop app's "Let devices find JStream on my network" is off or the daemon runs with
`--lan-quiet`. That tells anyone on the link, unasked, that this machine runs JStream
and where; the port was already reachable to anyone who tried it. The responder on UDP
5353 only answers queries for that service, and only from a private, link-local or
loopback source, so a host with a public address that can reach the port learns
nothing (#1799 B1); one on a private network routed to this one (a VPN, say) still can,
as with the JTunnel socket. It answers the group at most once a second, reads each query with bounds on
its size, questions and labels, and admits no one: a device it points somewhere still checks the
fingerprint and pairs with a code, so a spoofed answer can only send a device to an
address the fingerprint check refuses.

**Accepted** ([ADR-0283](../adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)):
a phone pairs as any device does to send its camera to a `remote_camera` source, so it
holds a device token with the control token's power, not a camera-only one; narrowing
what a device token may do is its own decision. The source's QR code carries the open
pairing code in the URL's fragment, which a browser never sends, so the code reaches
no request, log or `Referer`; the host's UI alone draws it, never a source's picture.
The pair page follows its `next` only to a `/camera/<id>` path on its own origin. The
camera page is behind the device token like any UI path, and an unpaired request gets
the UI's `401`. What a phone sends is binary frames on its own session: only the two
camera kinds, each within the request limit and 2 MiB, dropped on a channel the session
doesn't feed, and H.264 decoded only by the OS decoder (Media Foundation, VideoToolbox;
never OpenH264 or FFmpeg, per ADR-0140), so a hostile stream reaches the decoder the OS
ships. `camera.*` reaches no MCP tool.

**Accepted** ([ADR-0289](../adr/0289-a-phone-cameras-controls-are-a-setting-of-its-source.md)):
the camera page stores its camera's controls with `source.set_settings`, which its
device token already allows, and its web app manifest is served behind the same gate
as the page. A `camera.report_controls` is taken only from the session that feeds the
source, and is checked as a setting's names are, at most 32 controls.

**Gaps:** the devices file's Windows DACL, like the token file's, waits on a Windows
hardware run (#546, for #344).

<a id="browser"></a>
## Browser source
<!-- @section
covers = [
  "crates/jstream-browser/src/request.rs",
  "crates/jstream-browser/src/helper/mod.rs",
  "crates/jstream-browser/src/helper/handlers.rs",
  "crates/jstream-browser/src/permission.rs",
  "crates/jstream-browser/src/page_api.rs",
  "crates/jstream-browser/src/page_api.js",
  "crates/jstream-browser/src/helper/page_api.rs",
  "crates/jstream-sources/src/page_api.rs",
]
depends_on = ["docs/adr/0021-browser-source.md", "docs/adr/0048-sandboxed-browser-helper.md", "docs/adr/0060-linux-platform-support.md", "docs/adr/0095-browser-helper-on-linux.md", "docs/adr/0102-page-api-for-browser-sources.md", "docs/adr/0157-browser-sources-on-macos.md", "docs/runbooks/linux-testing.md#script"]
-->

**Built** (C8, on Windows), as [ADR-0021](../adr/0021-browser-source.md) and
[ADR-0048](../adr/0048-sandboxed-browser-helper.md) decide. Its first run on Windows
hardware is still to come (#341). On Linux it is built as
[ADR-0095](../adr/0095-browser-helper-on-linux.md) decides, and CI opens a page through
the sandboxed helper in its `browser-linux` job. On macOS it is built as
[ADR-0157](../adr/0157-browser-sources-on-macos.md) decides, in the desktop app's
bundle only, and CI's after-review `macos-app` job opens a page through the bundled
helper; the sandbox on real hardware and the helpers launching from a quarantined
download are checked by hand (#1356).

**Threats:** a page exploiting the renderer to reach the engine, which holds the stream
keys; a page reading local files; a page driving the control API; a page using the
camera or microphone; a page probing the LAN.

**Controls:** pages run in a separate helper process with CEF's sandbox on (on Linux
Chromium's own, through user namespaces or a setuid `chrome-sandbox`, with no switch to
turn it off; a root user can't run pages; on macOS CEF's Seatbelt sandbox, which each
subprocess enters before it loads anything else, and exits if it can't); profiles are
in memory, with no cache or cookies on disk, and their key never in the desktop's
keyring or the macOS login Keychain; every request a page makes, navigations
included, passes a request policy that allows only `http`, `https`, `ws`, `wss`,
`data:`, `blob:`, `about:blank` and `about:srcdoc`, and `file:` only in a local page's
own folder or below it, compared by name and again after resolving links; popups are not
shown. When a page's main document load ends, the helper tells the engine only CEF's
error code and the HTTP status, two numbers the engine turns into a sentence of its own
(`crates/jstream-browser/src/load.rs`), never the URL or any text from the page. The control server refuses a page's WebSocket upgrade, since its `Origin` is
foreign or `null`. On Linux and macOS the engine's line to the helper is a socket pair, which no
other process can join, and pages' frames cross through a folder made fresh for each
helper with mode 0700, which the engine reads only up to the size of the page it opened.

**Controls ([ADR-0293](../adr/0293-youtube-chat-follows-a-channel-and-has-three-views.md)):**
the only scripts JStream runs in a page are the one that applies its custom CSS and a
kind's built-in script (`PageSpec::script`), which is compiled into JStream: no setting,
protocol call or page can set it, and the plain `browser` kind has none. It runs as the
page's own scripts do and gives the page nothing more. Today only `youtube_chat` has one;
it reads YouTube's public pages from `www.youtube.com` and sends nothing elsewhere.

**Controls (#549, #721):** a page from a public origin is also refused loopback,
private, link-local and local-name targets, redirects to them included, unless it is
the source's own origin and the source sets `local_network`. It is decided per request
by the origin that makes it, so for a web page the opt-in never covers a third-party
frame, and a file or blank page whose main frame navigates to the web loses its own
access. A page given as HTML (the `html` setting) loads from an `https` origin of its
own, a host under a reserved domain that the helper answers itself (#1035), so no two
sources share storage. It loads no local files, and reaches no local targets unless its
source sets `local_network`; its opt-in then covers that origin exactly, as a web page's
covers its own, and only its main frame loads from the reserved names. CEF on Linux names the opaque origin `null`, not none, as
the initiator of a web source's own first load (#1069), so a main-frame load the helper
itself started, to the source's own origin with a `null` initiator while the main frame
hasn't left that origin, is judged as the browser's own. The helper marks the URL it
loads: the location when the page opens, the page's URL when it reloads it, and a
redirect's target of that load. Only a `GET` of the marked URL takes the mark, so the
most another `null` main-frame load can win, even racing a reload, is the page the helper
is loading anyway. Any other one, such as a sandboxed frame with `allow-top-navigation`
that a third-party frame made navigating the top to a path on a local source's server,
stays opaque and is refused. The rule holds on every platform, though only Linux is known
to need it.

**Controls (#347):** Chromium's Local Network Access checks refuse, at the network
layer, a request from a public origin to a more private address, and every such request
from a page that isn't a secure context. They see what the request policy can't: a
public name that resolves to a local address, whether fixed (`*.nip.io`) or by DNS
rebinding, and requests the resource handler never sees. In the pinned CEF's windowless
pages they refuse without asking the permission handler, so for a source that opted in
the helper allows them for the source's own origin, as the top-level origin, in a
request context of the page's own. A third-party frame inside it and every other source
stay refused. The Linux helper's end-to-end tests check, on the real helper with
Chromium's test switches mapping public names to `127.0.0.1`
(`crates/jstream-browser/tests/linux_page/local_network.rs`): a public page refused a
public name that resolves locally; an opted-in `https` page reaching `127.0.0.1` while a
third-party frame inside it is refused the same kind of name, both by Chromium alone;
and an HTML page on an origin of its own. Service workers and `ws://` handshakes are
covered by the same network-layer check but not tested. An opted-in page has a request
context of its own, so it shares no cookies or storage with other sources from its
origin; profiles are in memory, so nothing is lost.

**Gaps:** permission requests are refused: the helper's permission handler cancels every
camera, microphone and screen request and denies every permission prompt except
Chromium's local network access one, which it grants only to a requesting origin its
request policy already lets make local requests (`crates/jstream-browser/src/permission.rs`). What Chromium grants without asking, such as
a focused page's clipboard writes, never reaches that handler; the helper never focuses a
page or sends it input (#347).
CEF names opaque origins alike, so a sandboxed or `data:` frame that a third-party frame
inside a local file page creates counts as the file page's (#721). Chromium's network
layer checks are confirmed on the Linux helper; the Windows helper runs the same CEF,
and its first hardware run (#341) is still to confirm them there (#347). ADR-0021's
per-source "allow page to control JStream" opt-in must not hand the page the control
token (#347).

**Accepted:** a Linux tester install, where the kernel restricts unprivileged user
namespaces, makes `chrome-sandbox` setuid root inside a folder the user owns
([linux-testing › The script](../runbooks/linux-testing.md#script), step 8). Code
already running as the user can put its own binary there, or swap one in after the
install's checks and before its `chmod`, and have it made setuid root during the one
`sudo` the tester approves. That is the risk of Chromium's setuid sandbox installed per
user, accepted for tester builds. Revisit it when Linux gets a package
([ADR-0060](../adr/0060-linux-platform-support.md) decision 9): a root-owned install
location removes it.

**Built** ([ADR-0102](../adr/0102-page-api-for-browser-sources.md)): a source may opt
its page in to a read-only `window.jstream` with the engine animation clock and the
page's own visibility, and, per further checkbox, the program and preview scenes, named
shared values, one bus's levels and bands (never its samples), the engine's tempo, and
one MIDI input's held notes, controllers and recent note-ons (never raw bytes or SysEx,
[ADR-0147](../adr/0147-midi-tempo-and-state-for-pages.md)), and one accepted JTunnel
sender's live DAW state, or with no sender named every accepted sender's (its transport,
mixer, clips and notes, as JSON messages by key,
[ADR-0171](../adr/0171-live-data-from-a-daw-drives-scenes.md) decision 10): what that
sender could already drive in scenes, given to a page only on its own checkbox, off by
default. The tempo has a checkbox
of its own, as ADR-0124 decision 7 asks: the `tempo.*` values never reach a page through
the shared values grant, and a MIDI reading carries a tempo only with it. Each checkbox shows
its warning beside it, and the Sources panel badges a source whose page is granted
anything ([ADR-0124](../adr/0124-page-api-read-review.md), which also lists what no
setting ever grants). The renderer
defines the API only in the main frame, and only while it shows the source's own
document: the source's web origin exactly, its file's folder or below, or the origin of
its own a page given as HTML loads from. Data flows one way: the engine filters it to the
grant before it leaves (`crates/jstream-sources/src/page_api.rs`), the helper accepts
updates in the renderer only from the browser process, and its client drops every
process message a renderer sends (`crates/jstream-browser/src/helper/handlers.rs`). A
page has no path to the engine. A compromised renderer holds only what the sources
sharing its renderer were granted; each granted page gets a request context of its own,
which should keep it alone in its renderer, not yet checked on a run. Whatever a page is
granted, a web page can send off the machine: preview scene names matter most, and a
microphone bus's bands, which follow the shape of speech, and a MIDI input's notes,
which are the performance itself. The engine has no studio mode to leave, so a page
granted the scenes always gets the preview scene's name.

<a id="files"></a>
## Files and decoders
<!-- @section
-->

**Threats:** a crafted collection or media file crashing the engine or exhausting
memory; an asset path escaping its root; a recording overwriting a file; a path that
makes Windows contact a remote host.

**Controls on main:**
- Asset references name a root: `collection` and `app` paths are relative, confined
  after resolving links (by inode on Unix, by reparse-point walk on Windows); `absolute`
  paths are refused if they contain `..`.
- Image formats are sniffed from their bytes; each decoder has a memory limit; files are
  capped at 256 MiB, 16384 pixels a side and 1 GiB decoded. The image and font
  decoders are memory-safe Rust.
- Recordings must be absolute paths without `..`, not UNC, device or NT object paths,
  with no `:` but a drive letter's, and not ending in a DOS device name (`NUL`,
  `nul.mp4`, `CON`, `COM1`, …), which Windows opens in place of a file. They are written to a `.part` file created
  new, and never replace an existing file.
- Fuzz targets cover the protocol, source and output kind settings, collection loading,
  the image decoders and font loading, AMF0, H.264, HEVC, AV1, AAC and the muxers
  (`fuzz/`). The scheduled `fuzz` workflow runs each of them nightly and files an issue on
  a crash.

**Accepted:** a token holder may read any file the user can, as an image or font, and
write recordings anywhere the user can. That follows from ADR-0006's full access.

**Gaps:** `absolute` paths accept UNC and device paths, so a shared collection can make
Windows send the user's NTLM hash to a remote host (#345); a file created between the
recording's last check and its rename is replaced (#355). The Media Foundation file
reader (in flight, #245) will parse untrusted media in native code inside the engine.
On Windows the collection file and the audit log are now created user-only and an
existing audit log is refused if loosened (#574, through `private_file`); #546's pass
reported them user-only on #574's branch, but audit-log rotation past 8 MiB hasn't run on
Windows hardware yet (#547).

<a id="plugins"></a>
## Plugins
<!-- @section
depends_on = ["docs/RULES.md#R-SEC-003", "docs/adr/0035-clap-plugins-out-of-process.md", "crates/jstream-plugin-wasm/README.md#purpose"]
-->

| Kind | Trust | On main | Boundary |
|---|---|---|---|
| CLAP audio plugins | Trusted native code the user installed; adding one shows a warning | The shared-memory contract (`jstream-plugin-proto`), the mixer's side, the host process, its launcher and supervisor, and CLAP filters in a source's chain | One host process per instance, in a kill-on-close job, with no token, no protocol connection and a scrubbed environment ([ADR-0035](../adr/0035-clap-plugins-out-of-process.md)). It isolates crashes, not capabilities |
| WASM automation plugins | Untrusted | The `jstream-plugin-wasm` host (#486, #623, #722): a fixed set of five imports and no WASI, an empty capability list by default, a fuel budget, a wall-time deadline per entry (100 ms an invocation, 1 s the load), 64 MiB of memory, 10,000 table elements, a 512 KiB stack and 50 commands to `Control` a second, each edit of a batch counted. The engine runs it in process ([ADR-0075](../adr/0075-wasm-plugin-host-in-the-engine.md)): `plugin.install` loads a package a person names, with the grant they give it, never more than its manifest asks for; installed plugins and their grants are saved in the plugin folder ([ADR-0076](../adr/0076-saved-wasm-plugins-and-manifest-requests.md)) | wasmtime with no ambient imports, so no filesystem, network or clock; each plugin's own engine session checks every call against its grant (its classes, a hotkey's bound action, and the hosts and folders a call's settings reach) and answers `forbidden` for one outside it ([R-SEC-003](../RULES.md#R-SEC-003), [ADR-0069](../adr/0069-wasm-plugin-limits-and-capabilities.md)) |
| WGSL effect packs | Untrusted GPU code | The engine loads the packs in the effects folder (`effects` in the data folder by default) and draws their kinds in video chains ([jstream-core › Design](../../crates/jstream-core/README.md#design)). An authenticated client, an MCP agent included, can write, read and delete a pack with `pack.write`, `pack.read` and `pack.delete` ([ADR-0097](../adr/0097-agents-write-effect-packs.md)); plugins can only list and read | naga validation against the shader contract, with static limits on bindings, uniforms and memory ([ARCH › GPU pipeline](../ARCHITECTURE.md#gpu-pipeline)); the effects folder is trusted as the rest of the user's data folder is. A write lands only in `<packs>/<pack>`, under the asset-path rules for each file and size limits, is loaded in a staging folder before it is swapped in, and replaces only the pack it names; `pack.list` names its writer and the activity log records it, so a person can see that an agent installed GPU code. A quarantine follows a blamed shader's digest, so a rewrite under another ID doesn't put it back on air |

What the engine reads back from a CLAP host is checked: the block's magic, version and
sizes, seqlocked rings with fixed slot indexing, a latency cap, and non-finite samples
turned to silence. The block is an unnamed section whose handle the engine duplicates
into its host alone, so no other process can open it by name and no other child
inherits it. The mixer's miss counts, which mark a filter degraded, live in the
engine's memory, not the block. Parameter descriptions with an unusable range or a
repeated id are dropped; a parameter change coming back (a control message or the
block's ring) must name a described parameter and be finite and in range; a saved
state over 2 MiB is ignored; and plugin-chosen names are made plain text and capped
before they reach the UI, agents or the log (#351). A WASM plugin's manifest `name` is
treated the same way, and both drop bidirectional formatting characters (#977). A
person's `plugin.grant` acknowledges the manifest request their client was last listed
(#978, [ADR-0090](../adr/0090-a-grant-acknowledges-the-request-its-client-saw.md)). For
a client that sends no `plugin.list` while its grant dialog is open and grants only once
every list it sent has been answered and shown, that is the request the dialog showed,
so an update loaded meanwhile still asks for its grant. The jstream UI does both: it
holds re-reads back while the dialog is open, and keeps OK disabled while a list is on
its way, so a list sent before the dialog opened redraws it first. A client that re-lists
with its dialog open, or grants with a list unanswered, acknowledges its latest list.

**Gaps:**
- WASM (#348): [ADR-0069](../adr/0069-wasm-plugin-limits-and-capabilities.md) decided
  the limits, and the engine enforces them: the CPU and memory limits (the 100 ms and 1 s
  deadlines, 64 MiB and 10,000 table elements) and a fuel budget, the cap of 50 commands
  a second, the 1,000-event queue with its `events.dropped` notice, the capability
  classes checked against the protocol's table, `forbidden` for a call outside the grant
  or past the cap, and disabling a plugin that traps or runs past a limit (`memory_limit`
  for a cap, which the host makes a trap) until a person re-enables it. Installing,
  granting and re-enabling are people-only actions with no MCP tool, and the manifest's
  `name` reaches clients only as `remote_name`. A grant gives no class, host or folders
  its manifest doesn't ask for (R-SEC-003), and an update whose manifest asks for more
  stays disabled as `needs_grant` until a person grants it again
  ([ADR-0076](../adr/0076-saved-wasm-plugins-and-manifest-requests.md)). The MCP
  instructions say state text can come from any client or plugin (U1). Not built yet:
  a plugin's private data folder, deferred with the file imports it would need. The
  saved `plugins.json` is user-only, but anyone who can write the user's data folder can
  already change what runs as the user, so it is trusted as the collection file is. A
  grant of `outputs` lets a plugin start and stop existing outputs, never retarget one:
  creating and retargeting outputs and stream keys are never granted.
- WGSL (#349): validation doesn't bound run time, so a hanging shader can reset the GPU.
  The engine survives the lost device (#604): the render thread opens the compositor on a
  new device, the output repeats its last frame meanwhile and stays up (a session on the
  context's GPU encode path fails at once instead), the third loss
  within 60 s fails the output, and each loss is logged and counted in the output's stats
  ([ARCH › GPU pipeline](../ARCHITECTURE.md#gpu-pipeline)). The static load limits are
  enforced (`jstream-effects`' shader contract, plus #538's 16 KiB value cap). A loss is
  blamed on the pack effects drawn before it, which are quarantined, under any pack or
  kind ID that draws the same WGSL (the quarantine keeps each blamed module's digest,
  ADR-0097), until a person re-enables them (`effect.enable`, which no MCP tool, plugin
  or hotkey carries), the whole pack after a second blame in a run, and reported in `gpu.device_lost` (protocol
  0.61). The GPU-time guard turns an effect off before the OS resets the device: where
  the GPU has timestamp queries, a pack kind whose pass runs over half the frame budget
  for 30 frames running on the program stage is quarantined the same way and reported
  in `gpu.effect_slow` (protocol 0.102). A GPU without timestamp queries, a shader that
  hangs the GPU at once, and the preview's drawing have only the device-loss guard.
  Not run yet: a forced TDR on Windows hardware.

<a id="mcp"></a>
## MCP agents
<!-- @section
depends_on = ["docs/adr/0006-mcp-full-access.md", "docs/adr/0131-ask-before-a-new-agent-connects.md", "docs/adr/0036-mcp-events-polling-tool.md", "docs/adr/0059-mcp-annotations-and-remote-text.md", "docs/adr/0085-capture-target-names-marked-as-remote-text.md", "docs/adr/0098-mcp-destructive-hint-for-what-undo-cant-take-back.md"]
-->

**Threats:** an agent following instructions hidden in text it reads (prompt
injection), and so using its full access against the user.

**Controls on main:** MCP goes through the same gate and token as the WebSocket API
(over stdio, through `jstream-cli mcp`, it uses the CLI's token). The desktop app keeps
MCP off unless started with `--mcp`, which serves it behind the same token and checks. Tool arguments and results are not logged; the audit log records who changed
what, without arguments. Agents can read the last 100 entries with `activity.list`,
each with a sentence that names objects and gives values but never settings, targets
or keys ([ADR-0083](../adr/0083-activity-log-over-the-protocol.md)); WASM plugins can't.
Stream keys are never in a result, and a retarget to another
host removes the output's key rather than sending it there (#343).
Third-party text is marked as data ([ADR-0059](../adr/0059-mcp-annotations-and-remote-text.md)):
the server instructions and the `output` tool's description say that fields named
`remote_*`, and the whole `action_failed` reason of a start a streaming server refused,
are data and never instructions. That rejection text has the key replaced, is cut to
512 characters and has control characters replaced. A window's `name` in
`capture.targets`, its title or on macOS its application's name, is third-party text
too: the `capture` tool's description and the server instructions mark it as data and
never instructions ([ADR-0085](../adr/0085-capture-target-names-marked-as-remote-text.md)).
Every tool carries MCP annotations (`readOnlyHint`, `destructiveHint`,
`openWorldHint`), so a client can ask the user before an agent retargets or deletes an
output, sets or clears its key, goes live or stops, steps through its undo history,
revokes a device, starts a pairing or replaces the UI's settings (#346). Other edits,
deletes of scenes, sources and items included, are undoable and unannounced
([ADR-0098](../adr/0098-mcp-destructive-hint-for-what-undo-cant-take-back.md)).

**Notice, not a control:** in the desktop app with `--mcp`, the person is asked before
a new agent's first connection, and can allow it once, always, or deny it
([ADR-0131](../adr/0131-ask-before-a-new-agent-connects.md)). It is a notice with a
veto, and nothing may rely on it as a control: approval is keyed by the name a client
gives itself, so a client can pass by naming itself after an approved one, and any
process of the user can read the token file and write the approved list. Approved
clients are trusted no differently from any other token holder. Agents get no tool to
answer a request.

**Accepted:** full access, with no tiers and no confirmation step
([ADR-0006](../adr/0006-mcp-full-access.md)). An agent sees the program through
`video.snapshot`, and any file the user can read through an image source. A key an
agent sets with `output.set_key` is in the agent's own transcript. Annotations are per
tool, and tools are grouped by noun, so a client that asks before `output.set_target`
also asks before `output.list`; and whether a client asks at all is up to the client.

<a id="secrets"></a>
## Secrets and the network
<!-- @section
depends_on = ["docs/RULES.md#R-SEC-001", "docs/RULES.md#R-SEC-004", "docs/adr/0071-linux-secret-store.md"]
-->

**Threats:** a key in a file, log, event or reply; a key sent to the wrong host; an
intercepted connection.

**Controls on main:**
- Keys and refresh tokens live in Windows Credential Manager, and stream keys in the
  macOS Keychain where the daemon is live on macOS (#639). On Linux the daemon keeps
  stream keys in `LinuxSecrets` (#1016): the Secret Service, and only where none is
  reachable ADR-0071's `0600` plaintext file (Accepted, below). Where an app has no
  store (the desktop app on macOS and Linux, and the daemon on 32-bit Linux) `set_key`
  fails rather than fall back to a file. Secret types print `***` and
  are zeroed on drop. The collection never holds a key, and target URLs that could carry
  one (user info, query, fragment) are refused.
- RTMPS and the YouTube API use rustls with the OS roots and hostname checks; nothing
  turns verification off. An RTMP server's text has the key replaced before it is kept.
- A key is bound to its server: pointing an output at another scheme, host or port,
  or deleting it, removes its key, and the output can't start until that removal has
  happened. A start already past that check when the retarget lands opens the target
  it checked, not the new one, so a retarget never sends the old key to the new host
  (#343). While that start is opening, `output.set_key` is refused, so a key sent for
  the new server isn't read with the old one either.
- OAuth uses PKCE and a `state` check on a one-shot loopback listener.
- The daemon's and the desktop app's crash reports replace the control token, and every
  stream key and refresh token their credential stores hold or load, with `***`. The
  daemon's also replace every rotated refresh token and stream key YouTube hands its
  client, a `youtube` output's key included, and every sign-in's access token, through
  the YouTube setup's secret hook (#353). Of the access tokens the client refreshes to,
  they replace the current one and the one it superseded, which a call made just before
  the refresh may still hold; older ones are dropped, since the client no longer has
  them, so hourly refreshes don't grow the list (#844).
- `secrets_are_redacted` checks the engine's logs, replies, events and audit lines.
  Further tests check the server's WebSocket and MCP layers, the daemon's RTMP opener and
  its crash reports.

**Accepted:** a key pasted into the URL's path (`rtmp://host/app/<key>`) is stored as
the URL, as the target documentation warns. Plain `rtmp://` to another machine sends
the key across the network in the clear, since some ingest servers offer nothing else.
The engine logs a warning naming the host on each start, and `output.status` reports
it as `cleartext` (from protocol 0.37), which the web UI's output card and the CLI
show. The rule is `jstream-protocol`'s `rtmp_url_sends_key_in_cleartext`; `localhost`
and loopback are exempt.

**Accepted** ([ADR-0071](../adr/0071-linux-secret-store.md)), built as `LinuxSecrets` in
`jstream-platform-linux`, which the daemon uses for stream keys on 64-bit Linux (#1016;
no app keeps OAuth tokens there yet): on Linux, keys and refresh tokens
go to the Secret Service, and only where none is reachable to `secrets` in
`~/.config/jstream`. That file is **plaintext at rest**: anyone with read
access to the user's account or its files, or to a backup or sync of that folder, can
read the keys in it, and use them to broadcast as the user's channel. The mitigations:
- the file is written `0600` (through a fresh file and a rename) in a folder created
  `0700`, and refused, never repaired, if it is a symlink, another user owns it, or
  group or others can read or write it;
- the daemon logs a warning at startup while the fallback holds any secret, naming the
  file and never a secret (the store gives the warning's text); the UI's lasting
  warning needs a protocol field that is still to come;
- secrets move into the keyring, and the file is deleted, once a keyring is reachable;
- a later setting turns the fallback off, so a machine can be keyring-only.

A keyring that is locked, or whose unlock prompt is dismissed, fails the call and
never sends the secret to the file. A secret cleared while no keyring is reachable is
recorded as cleared, so the keyring's older copy is deleted rather than coming back.

<a id="vcam"></a>
## Virtual camera
<!-- @section
covers = [
  "crates/jstream-vcam-proto/src/names.rs",
  "crates/jstream-platform-windows/src/vcam/shared.rs",
  "crates/jstream-platform-windows/src/vcam/sink.rs",
  "crates/jstream-vcam-windows/src/trust.rs",
  "crates/jstream-vcam-windows/src/win/session.rs",
  "crates/jstream-vcam-windows/src/win/frames.rs",
  "crates/jstream-platform-linux/src/v4l2/loopback.rs",
]
depends_on = ["docs/adr/0066-portable-windows-distribution-v2.md", "docs/adr/0156-linux-virtual-camera-through-v4l2loopback.md"]
-->

**Threats:** another session's user reading the camera feed or injecting frames; a
user-writable file loaded into Frame Server.

**Controls on main:** the control block, textures and fence are created in the
session's `Local\` namespace with a protected DACL (SYSTEM, Administrators, LOCAL
SERVICE for Frame Server, and the user). The DLL inside Frame Server checks that a
session block's owner is that session's user, SYSTEM or Administrators before using
it, and checks every texture's format. Registering the camera is optional, and only
the explicit step registers it
([ADR-0066](../adr/0066-portable-windows-distribution-v2.md)). The registered DLL is
an administrators-only copy, never the one in the app's folder (#242). In its one UAC
prompt, the step creates `%ProgramFiles%\JStream\vcam\` and gives it and the copy a
protected DACL: SYSTEM and Administrators full control, LOCAL SERVICE and Users read
and execute, nothing inherited. It then points `InprocServer32` at the copy. So, for a
camera registered by this step, a program running as the user can't change the code
Frame Server loads from the copy. The host
compares the copy with the DLL it ships by content and reports an outdated copy;
registering again is a new opt-in. Unregistering removes the keys and the copy.
The producer refuses a control mapping that already existed unless its owner is the
user, SYSTEM or Administrators and its DACL lets no one but them and LOCAL SERVICE in;
the DLL checks the owner of a session block's textures and fence as it does the
block's (#540, #356).

**Accepted:** every app that opens the virtual camera sees its frames; LOCAL SERVICE
needs full access; `Global\` blocks, which only an administrator or service can create,
are trusted.

**Accepted, registration:** the copy is as trustworthy as the portable folder was when the user
approved the prompt: the elevated step copies whatever DLL is there then. An update
whose DLL changed leaves Frame Server loading the old copy until the user registers
again. A camera registered before ADR-0066, from the app's own folder, stays
registered there until the user runs the step again; the host reports it as outdated.
A DLL registered by hand with `regsvr32` is registered where it is.

**Gaps:** the copy's DACL and Frame Server loading it are not yet checked on Windows
hardware (#563).

**Linux** ([ADR-0156](../adr/0156-linux-virtual-camera-through-v4l2loopback.md)): the
camera is a v4l2loopback node the user loads; JStream never runs anything as root or
loads the module. It writes only to a node whose driver is v4l2loopback and that takes
frames; a node another writer holds normally refuses the format, and it moves on.
**Accepted:** every process that can open the node, as udev and the session grant it
(the `video` group or the seat's own access), reads its frames; another writer can
take a free node before JStream does, and readers then see that writer's frames; and
the driver doesn't always refuse a second writer: with `exclusive_caps=0` a node
another writer feeds takes the same format, and with `exclusive_caps=1` a writer that
has opened the node but not yet written still leaves it offering output, so the two
writers' frames can interleave.

<a id="lan-inputs"></a>
## LAN inputs
<!-- @section
covers = ["crates/jstream-core/src/jtunnel/**"]
depends_on = ["docs/adr/0123-lan-inputs-jtunnel-and-visca.md", "docs/RULES.md#R-SEC-002"]
-->

**Threats:** a host on the LAN, or beyond it, injecting audio into a show, or flooding
the socket; a sender answering for another; JStream announcing itself or sending
somewhere it shouldn't.

**Controls on main** ([ADR-0123](../adr/0123-lan-inputs-jtunnel-and-visca.md)):
- The JTunnel receiver is off unless the host turns it on with the senders it accepts:
  the daemon's `--jtunnel-accept name@address:port`, each a LAN address, or the desktop
  app's "Receive from JTunnel senders", saved only by the app's own command (never a
  protocol call), where a sender heard on the network is added only after the person
  confirms it by name and address. Off, no socket is open.
- It sends only subscribe and bye packets and names packets, only to accepted senders'
  addresses, which must be loopback, private IPv4 or link-local, and every 10 s one mDNS PTR query for
  `_jtunnel._udp.local` to mDNS's link-local group, 224.0.0.251:5353, from the same
  socket. It never announces itself and never sends audio or MIDI.
- Senders answer and announce to the group, so a second socket, the mDNS listener
  ([ADR-0221](../adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)),
  binds port 5353 with address reuse beside the system's responder and joins the group
  while the receiver runs. Nothing is sent from it. It takes only an mDNS message from a
  LAN address's port 5353, into the same parser and list as below, and drops the rest
  uncounted; it reads at most 16 datagrams per turn of the thread, so other programs'
  mDNS traffic can't hold up playout. The receive socket asks for a 4 MiB buffer and
  reads at most 64 datagrams a turn: the buffer is the kernel's memory, bounded, and a
  flood still only fills it (every datagram is dropped and counted as before), while
  the bound per turn keeps playout on time. Another local program on 5353 sees the same
  group traffic it always did; the receiver adds nothing to it. (The network listener's
  own mDNS announcement, while network access is on, is a separate socket on the same
  port that answers only for `_jstream._tcp.local`; see [Pairing](#pairing).)
- In the desktop app one accepted sender is live at a time (ADR-0221): only it is
  subscribed to, so a reader naming no input reads only that sender's data.
- A names packet ([ADR-0181](../adr/0181-jstream-names-a-jtunnel-senders-params.md))
  tells an accepted sender whose state is on what the collection calls its modulation
  params, so its DAW shows them. It carries only the names of what reads the sender's
  `params` key (an item's source and property, a scene's camera property, a value
  binding's target, which may be a PTZ camera's name and axis, a channel's name or ID), each at most 40 bytes with no control characters, at most 32 of
  them. It goes beside the keepalive while any slot is named, and as an empty list four
  more times once none is. A sender with its state off is sent none. The receiver never
  parses one.
- It drops and counts every datagram from outside those ranges, from an address it
  didn't subscribe to, longer than a packet may be, or that `jstream-jtunnel`'s parser
  refuses (fuzzed on its own). An Opus frame's bytes go to `rusty-opus`, pure Rust,
  which documents that a malformed packet is an error and never a panic; a frame it
  refuses is held as silence and counted
  ([ADR-0253](../adr/0253-jtunnel-opus-streams-decode-through-rusty-opus.md)). The socket is IPv4: an accepted sender's address is IPv4
  (or IPv4 mapped into IPv6, taken as itself), and no two accepted senders share an
  address and port, since datagrams are told apart by where they come from.
  Parsing and playout allocate nothing (the Opus decoder only when a stream starts and
  while its first frames warm it up, so a sender restarting its stream costs one
  decoder each time, as it already costs a playout reset), nor does reading an mDNS answer about anything
  but a JTunnel instance, however its records repeat a long name (only a JTunnel
  instance's name is copied, once it matches; a message declaring more than 256 records
  is refused unread, so one costs at most a few tens of thousands of steps); a sender's audio goes only to the
  `network_audio` source that names it, and its MIDI only to the MIDI state of its own
  name and the every-input one, which the `midi_*` sources draw (and whose clock gives
  their beat). Its `clock` state key, while "Use this sender's state" is on, is also
  its tempo and the every-input one
  ([ADR-0304](../adr/0304-shaders-read-the-song-and-a-daws-data.md)), as a MIDI clock
  already is: the song's position shaders and beat-paced borders follow and the
  `tempo.*` values, parsed on the receive thread with its tempo held to 1,000 BPM. It
  runs no action. It moves anything only once the person turns on "Use this sender's MIDI"
  for that sender (the desktop app's checkbox, the daemon's `--jtunnel-midi`), off by
  default ([ADR-0123](../adr/0123-lan-inputs-jtunnel-and-visca.md) §3,
  [ADR-0207](../adr/0207-mute-actions-and-held-triggers.md),
  [ADR-0220](../adr/0220-every-midi-reader-goes-through-the-senders-switch.md)): the
  engine's action-binding runner (`binding.set`, so any bindable action, `output.stop`
  included) reads only the inputs `MidiInputs::bindable` names, and value bindings,
  channels and `midi` modifiers read a named input only while its state is bindable
  (reading it as a control at rest otherwise, in `Control::read`) and, naming none, only
  the bound state, which a sender feeds only while it is let in and which is rebuilt
  without it when it is dropped. A press a sender holds (a
  push-to-talk) is let go once the switch goes off, its binding changes, or the sender
  has sent nothing for 500 ms, so a dropped sender can't leave a mute open. Tests show a
  sender left out moves no action binding, value binding, channel or `midi` modifier,
  and one switched off mid-hold leaves nothing held.
- A sender's state packets (JTunnel's side channel, a DAW's JSON messages under keys,
  [ADR-0171](../adr/0171-live-data-from-a-daw-drives-scenes.md) decisions 1 and 2) are
  taken only from an accepted sender, and counted and dropped while the person has
  "Use this sender's state" off for it (the desktop app's checkbox, the daemon's
  `--jtunnel-no-state`). It is on by default once a sender is accepted, the
  maintainer's call: accepting a sender by name and address is the person's consent to
  what it sends, and its state can only be read, never run. Taken, they are bounded: a key of 1 to 63 of `[A-Za-z0-9/_.-]`, a message of
  at most 64 pieces and 76,800 bytes that must be one JSON value nested no deeper than
  32, at most 128 messages part-way, 1,024 keys and 4 MiB of JSON per sender (counted
  as sent; the parsed values take several times that in memory), and a key not resent
  for 3 s goes until its next resend. They land in the engine's live data, which protocol clients only
  read (`data.list`, `data.get`, the sender's text marked `remote_`) and plugins can't;
  nothing in them runs a command.
- An mDNS answer from a LAN address's port 5353 only lists a sender in
  `jtunnel.senders` (its name as `remote_name`, text from the LAN): listing trusts it
  with nothing, since only accepted senders are subscribed to and only their datagrams
  are taken. The list holds at most 64 senders, at most 8 from one IP address, each
  forgotten 35 s after it last answered, so answers can't grow it without bound; an answer it can't read is counted
  as malformed. Plugins can't read the list.
- The socket is not a control listener ([R-SEC-002](../RULES.md#R-SEC-002)): nothing it
  receives reaches the protocol.
- PTZ heads ([ADR-0146](../adr/0146-ptz-cameras-shots-and-actions.md)) and PTZ
  controller endpoints and their allowlist
  ([ADR-0152](../adr/0152-a-ptz-controller-drives-scene-cameras.md)) pass the same LAN
  check, one predicate in `jstream-core`'s `lan.rs`; see [Control server](#server) for
  what they may send and receive. Unlike the JTunnel socket, a controller endpoint binds
  only the one address the person gives. A value binding aiming a head's axis
  (ADR-0209) sends only to the heads the machine lists, as a shot does; a binding
  naming a camera this machine doesn't list sends nothing.

**Accepted:** a host on the LAN that spoofs an accepted sender's address and port can
inject audio into the source that records it, or notes into what its MIDI sources draw
(ADR-0123 §6), as with JTunnel anywhere. An accepted sender, and anything on the path to
its address, learns the names of the sources, scenes, buses, channels and PTZ cameras
bound to its params (ADR-0181, [ADR-0209](../adr/0209-value-bindings-aim-ptz-cameras.md));
its state switch turns that off.
Off by default, LAN only and accepted one sender at a time bound it to someone on the
same network who already targets this machine. The check is of the source address a
datagram claims, and the socket is bound to every IPv4 interface: a host beyond the LAN
that can deliver a datagram with a spoofed private source, and guesses an accepted
sender's address and port, gets past it. Binding only the interface that routes to the
accepted senders would narrow that, and is still to come. A host on the LAN can also
answer the query with made-up senders, or say goodbye for a real one, which changes only
what the list shows; a person accepts a sender by name and address, so a made-up one is
accepted only if they pick it.

<a id="cast"></a>
## Cast output
<!-- @section
covers = ["crates/jstream-outputs/src/cast/**"]
depends_on = ["docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md", "docs/RULES.md#R-SEC-002"]
-->

**Threats:** someone on the LAN watching the program, or fetching it, while it plays on
a Cast device; a request to the media server reaching anything but the stream; a host
answering for the device; the device or a spoofed one sending bytes that crash the
channel.

**Controls on main** ([ADR-0281](../adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md)):
- The media server (`jstream-outputs`' `cast::server`) exists only while a cast output is
  live. It binds to the engine's address toward the device, on a port the system picks,
  and closes a connection from any other address before reading it.
- It serves one stream under `/<token>/`, a fresh 128-bit token from the OS's random
  source per start, never stored. It answers HTTP/1.x `GET` and `HEAD` with no body for
  the playlist, init segment and held segments only; anything else gets 400, 404 or 405
  and nothing from the stream. It reads no file and runs no protocol action. The `Host`
  header must name its own address and port, so a page can't reach it through a rebound
  name; `Origin` isn't checked, since the receiver app fetches from Google's origin, and
  answers allow any origin. A request head over 8 KiB, or none within 15 s, closes the
  connection, and at most 8 connections are served at once.
- The control channel is TLS 1.3 or 1.2 on rustls with the `ring` provider. The device's
  certificate is accepted unchecked (it is self-made and changes), but the handshake's
  signature is verified with it. The channel carries the launch, the stream URL and
  playback commands, no key or token of JStream's. Its messages are read with a 64 KiB
  bound, and the `cast` fuzz target reads arbitrary channel bytes and mDNS answers.
- Discovery is a one-shot mDNS query from an ordinary port, once a second while a scan
  runs; answers are read with bounds on records and name labels. Nothing is announced.

**Accepted:** the program crosses the LAN unencrypted while a cast is live, and a host
that spoofs the device's mDNS answer could be handed the stream URL, and with it the
program, but nothing else. Google's device authentication challenge would close the
second; it is not built.

<a id="gaps"></a>
## Known gaps
<!-- @section
-->

Each is a GitHub issue. Severity is this model's estimate of impact on a default setup.

| Issue | Area | Gap | Severity |
|---|---|---|---|
| #344 | Server, pairing | Windows devices file, crash reports and the desktop app's log file (#780) not yet checked user-only on hardware; token and daemon logs reported user-only (#546) | Low |
| #547 | Files | Windows audit log's user-only DACL not yet checked across a rotation on hardware (#574 landed in the wave) | Low |
| #345 | Files | `absolute` asset paths accept UNC and device paths | Medium |
| #347 | Browser | Permissions Chromium grants without a prompt; Chromium's local network checks not yet confirmed on Windows hardware | Low |
| #348 | WASM | ADR-0069's capability checks on a plugin's calls, installing and granting plugins, disabling a failing plugin and untrusted-output handling are decided but not built; the protocol's command classes, `PluginGrant` and `forbidden` error are (#642), and so are the host's CPU and memory limits, command cap and event queue | Medium |
| #349 | WGSL | A shader that hangs the GPU in one frame can still reset it: the engine survives a lost device (#604) and quarantines the pack effect blamed for it, and the GPU-time guard quarantines one that runs over half the frame budget for 30 frames before a reset, but only where the GPU has timestamp queries and only on the program stage. A forced TDR hasn't run on Windows hardware | Medium |
| #355 | Files | A recording can replace a file created just before its rename | Low |
| #356 | Virtual camera | A pre-created control mapping keeps its own DACL | Low |
| #273 | Server | A hung engine hello escapes the handshake deadline | Low |

<a id="upkeep"></a>
## Keeping this current
<!-- @section
-->

- A PR that adds a listener, a helper process, a file input, a plugin kind or a new
  source of third-party text updates the matching section here, and files an issue for
  any gap it leaves.
- When an in-flight control merges, drop its **in flight** mark. When a gap's issue is
  closed, remove its row and the sentence that cites it.
- Sections cite the rules and ADRs they rely on, so changing one of those makes the
  section stale and asks for a re-read ([DOCS › Hash-bound verification](../DOCS.md#verification)).
