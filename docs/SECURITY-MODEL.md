# Security model

What JStream protects, from whom, where the trust boundaries are, and which controls hold each one. The promises a
vulnerability report is judged against are in [SECURITY.md](../SECURITY.md), and the binding rules are `R-SEC-*` in
[RULES](RULES.md#security). This page explains why those rules exist and what they leave open. Each open gap is a
GitHub issue, listed in [Known gaps](#gaps). Exact limits (sizes, counts, deadlines) are rustdoc on the code that
enforces them; this page names the control and where it lives.

<a id="assets"></a>
## Assets

| Asset | Why it matters | Where it lives |
|---|---|---|
| Stream keys | Anyone holding one can broadcast as the user's channel | The OS credential store only ([R-SEC-001](RULES.md#R-SEC-001)): Windows Credential Manager, the macOS Keychain, the Secret Service on Linux, else a user-only plaintext file (see [Secrets](#secrets)) |
| YouTube refresh token | Manages the user's channel | The OS credential store; access tokens stay in memory |
| Control token | Full control of the engine, by design, including the use of every stream key | The daemon's token file; the desktop app's is in memory and new at each start, or with `--mcp` a user-only file in its data folder |
| Paired device tokens | The control token's power | A digest in the devices file beside the token file; the device's own copy; a browser's in a cookie |
| Program and preview video | The preview is what the user chose not to broadcast yet | Engine memory, the virtual camera's shared textures, `video.snapshot` |
| Local files | Asset and recording paths reach the file system | Wherever the user, or a token holder, points them |
| The machine itself | Native plugins, OS decoders and a browser engine run in or beside the engine | |

No telemetry leaves the machine; logs and crash reports stay local ([R-SEC-004](RULES.md#R-SEC-004)). The desktop
app's update check reads GitHub's public releases list only when asked, or at launch if the user turned that on. It
sends no body, token or version and downloads nothing (`apps/jstream-desktop/src/updates.rs`).

<a id="attackers"></a>
## Who we defend against

| Attacker | Starts with | In scope? |
|---|---|---|
| A web page in the user's own browser | JavaScript on a foreign origin; `ws://127.0.0.1:<port>`; DNS rebinding | Yes: it must get nothing |
| A device on the LAN or the internet | Network access to the machine | Yes: listeners bind loopback by default; remote access is only by pairing, over the opt-in TLS network listener |
| A page shown by a browser source | Arbitrary HTML and JavaScript in the engine's own helper | Yes: untrusted content |
| A crafted file | A collection, image, font or media file someone shares | Yes: it must not crash the engine or reach outside its asset roots |
| A hostile streaming server or network | The replies of an RTMP(S) or YouTube endpoint | Yes: TLS is verified and its text is untrusted |
| Text an MCP agent reads | Source names, window titles, server error text | Yes: it may carry instructions (prompt injection) |
| A WASM plugin | Code the user installed | Yes: sandboxed by default ([R-SEC-003](RULES.md#R-SEC-003)) |
| A CLAP plugin or WGSL effect pack | Native or GPU code the user installed, or an agent wrote | Partly: CLAP gets crash isolation, not a sandbox; WGSL is validated, not bounded |
| Another process of the same user | Everything the user can do | No: it can read the token file and the credential store anyway |
| Another local user, or a service | Its own account on the machine | Yes, for the files and shared memory JStream creates |
| An administrator or SYSTEM | The machine | No |

<a id="boundaries"></a>
## Trust boundaries

```text
 user's browser ──┐                          ┌── RTMP(S) server, YouTube API (TLS verified)
 LAN (paired) ────┤  Host/Origin/token gate  │
 CLI, desktop UI ─┼─► jstream-server ─► engine (jstream-core) ─┤
 MCP client ──────┘   WS, /mcp, UI files     │   │   │         └── credential store (OS)
                                             │   │   └── shared memory ─► virtual camera
               collection, asset files ──────┘   └── helper processes: browser pages, CLAP hosts, media files
          LAN inputs (JTunnel, PTZ) ─────────┘   cast output ─► one Cast device (LAN)
```

<a id="server"></a>
## Control server

**Threats:** a foreign web page driving the API (CSRF, DNS rebinding), a network peer, a stolen token, local DoS.

**Controls** (`crates/jstream-server`):
- One gate for every request ([R-SEC-002](RULES.md#R-SEC-002)). `Host` must name the listener (loopback with its port,
  or a configured extra), which defeats DNS rebinding. `Origin`, when present, must be that host, so a foreign page's
  WebSocket upgrade is refused. Then the token: the control token, a paired device's token (only on loopback or TLS),
  or the host UI's in-memory token. Only the pairing request, while a code is open, is answered without a token.
- Tokens are 32 bytes from the OS random source, kept only as a BLAKE3 digest and compared in constant time. Header
  values are never logged; failed tokens are logged up to a rate, then counted.
- The daemon's listener binds `127.0.0.1`, with no flag to change it. The desktop app serves only its window on an
  OS-picked port, unless started with `--mcp`. Message size, connections, sessions, calls in flight, header time and
  the event outbox are all bounded.
- The token and devices files, logs and crash reports are created user-only (`0600`, or a protected Windows DACL set
  at creation). An existing token or devices file others can read is refused, never repaired.

**Network access** is a second listener, off by default, turned on with the daemon's `--lan` or a desktop setting the
app saves only by its own window's command, never the control API, so no agent, plugin or paired device can turn it
on. Turning it off closes it and ends its sessions at once. It is:
- **TLS only** (rustls on the ring provider, TLS 1.3 and 1.2, P-384 key exchange). Plain HTTP gets no answer.
- **Self-signed and trusted by fingerprint**: an ECDSA P-384 key made on the host, kept user-only, never logged or
  renewed silently (one on another curve is replaced at startup, with a note). The host shows its SHA-256
  fingerprint beside the pairing code; a native client pins it after the person compares it, a browser keeps no pin.
- **Device tokens only.** The control token and the host UI's token are refused there. `Host` must name the certificate
  or the arrival address, `Origin` (if sent) must be `https://` and that host, and extra origins don't apply.
- **Bounded on its own**: a separate connection pool, so the network can't use up the host UI's.
- **Every interface by default**, on a fixed port, so also on public Wi-Fi or a VPN; `--lan-bind` picks one address.
  It is announced on mDNS unless turned off (see [Pairing](#pairing)).

**PTZ.** Only the host's own configuration adds a camera or opens a controller endpoint (bound to one LAN address with
an allowlist), never the protocol. Anything not from a listed camera or allowed controller, or not VISCA, is dropped;
a controller can only drive its scene camera.

**Accepted:**
- The token is full access with no tiers, and doesn't expire or rotate (delete the file and restart for a new one).
  There is no lockout: 256 bits can't be guessed, and a lockout would let any local process shut out real clients.
- A browser given the control token at the `Basic` prompt holds it until closed. The macOS and Linux tester launchers
  put it on the clipboard for two minutes (on Linux a clipboard manager may keep it longer), where any app the user
  runs can read it.
- A host on the LAN that spoofs an allowed PTZ controller's address can move that endpoint's scene camera.

<a id="pairing"></a>
## Pairing and remote browsers

**Threats:** guessing a code, a leaked device token, a cookie used cross-site, a device that should lose access.

**Controls** (`crates/jstream-server`): one open code at a time, 40 bits, two minutes, void after five wrong attempts
across all listeners, kept only as a digest. Device tokens are 256 bits, kept as digests, revocable, dropped after 30
days unused, and expire 90 days after issue (devices trade them weekly), so recorded traffic yields no lasting token.
A browser's copy is only a `__Host-` cookie that is `Secure`, `HttpOnly` and `SameSite=Strict`, set and read only on a
TLS listener, and refused when sent twice or cross-site (`Sec-Fetch-Site`, or on a WebSocket handshake an `Origin`
that isn't the listener's own). The cookie is never compared with the control token.

Instead of typing a code, a device may ask to pair; the host shows its name (as data) and address with Allow and Deny,
and asks are few, one per address and short-lived. While the network listener is open the host announces
`_jstream._tcp.local` (host name and port only) on mDNS unless turned off, answering only that service and only local
sources. A phone feeding a `remote_camera` source pairs like any device; its QR code carries the code in the URL
fragment, which no request or log sees, its frames are bounded and OS-decoded, and `camera.*` reaches no MCP tool.

**Accepted:**
- A device token has the control token's full power, a phone camera's included.
- Continuing past a certificate warning for a certificate that isn't the host's hands a paired browser's token to the
  impostor; skipping the fingerprint check, or pairing by approval, trusts whoever is in the middle at that moment.
- Anyone on the network can void each open code with five wrong guesses (denial, never a win), ask to pair (a person
  pressing Allow on a stranger's pairs it), and learn from mDNS that this machine runs JStream.

<a id="browser"></a>
## Browser source

**Threats:** a page exploiting the renderer to reach the engine; reading local files; driving the control API; using
the camera or microphone; probing the LAN.

**Controls** (`crates/jstream-browser`):
- Pages run in a separate helper process with CEF's sandbox on: Chromium's own on Windows (set up by CEF's bootstrap)
  and Linux, with no switch to turn it off and no pages as root; Seatbelt on macOS, entered before a subprocess loads
  anything else. Profiles are in memory, with nothing on disk.
- Every request, navigations included, passes a request policy (`crates/jstream-browser/src/request.rs`): only `http`,
  `https`, `ws`, `wss`, `data:`, `blob:`, `about:blank` and `about:srcdoc`, and `file:` only in a local page's own
  folder or below, compared by name and again after resolving links. Popups are not shown.
- A public origin is refused loopback, private, link-local and local-name targets, redirects included, unless it is
  the source's own origin and the source opts in with `local_network`. It is decided per requesting origin, so the
  opt-in never covers a third-party frame, nor an opaque frame one made (judged by the frames above it); in a file or
  blank page a frame from the web can't become a `data:` or `about:` document. A page given as HTML loads from an
  `https` origin of its own under a reserved domain the helper answers itself.
- Chromium's Local Network Access checks back that up at the network layer, catching public names that resolve locally
  and DNS rebinding. The Linux helper's end-to-end tests check it for fetches, frames, service workers and `ws://`
  (`crates/jstream-browser/tests/linux_page/local_network.rs`).
- Permission requests (camera, microphone, screen, prompts) are refused, except local network access the policy
  already allows. Of Chromium's silent grants the helper blocks what CEF can, and a test pins the rest and shows a
  page can't use the clipboard. The control server refuses a page's WebSocket upgrade by its `Origin`, and no page is
  ever handed the control token.
- The engine learns only a load's error code and HTTP status from the helper, never page text.
- The only scripts JStream runs in a page are its custom CSS and a kind's built-in script compiled into JStream, which
  no setting, call or page can set.

**The page API.** A source may opt its page in to a read-only `window.jstream`: the animation clock and the page's
visibility, and, each on its own checkbox, the scenes, named shared values, one bus's levels, the tempo, one MIDI
input's state and a JTunnel sender's DAW state (`crates/jstream-sources/src/page_api.rs`). The engine filters data to
the grant before it leaves; the API exists only in the main frame while it shows the source's own document; data flows
one way, and the helper drops every message a renderer sends. A granted page gets a request context of its own, so it
never shares a renderer with another page (`tests/linux_page/isolation.rs`). The Sources panel badges a granted source.

**Accepted:**
- Whatever a page is granted, a web page can send off the machine (preview scene names, mic bands, MIDI).
- On a Linux tester install where the kernel restricts user namespaces, `chrome-sandbox` is made setuid root in a
  folder the user owns, so code already running as the user can swap a binary in during the one `sudo` the tester
  approves. A root-owned install location, when Linux gets a package, removes it.

<a id="files"></a>
## Files and decoders

**Threats:** a crafted collection or media file crashing the engine or exhausting memory; an asset path escaping its
root; a recording overwriting a file; a path that makes Windows contact a remote host.

**Controls:**
- Asset references name a root. `collection` and `app` paths are relative and confined after resolving links;
  `absolute` paths are refused with `..`, and refuse UNC, device and NT object paths.
- Image formats are sniffed from their bytes; decoders have memory, file-size and dimension limits. The image and font
  decoders are memory-safe Rust.
- Media files are parsed in a per-file host process without token or keys, killed if it misbehaves; on Linux and macOS
  it opens no socket, program or app and reads no home folder, and on Windows it is low integrity in a job.
- Recordings must be absolute, local paths that are not a DOS device name, are written to a new `.part` file, and are
  moved into place without ever replacing an existing file (`crates/jstream-outputs/src/record/recorder.rs`).
- The collection file and the audit log are created user-only; on Windows an existing audit log others can read is
  refused.
- Fuzz targets (`fuzz/`) cover the protocol, kind settings, collection loading, image and font decoding, AMF0, H.264,
  HEVC, AV1, AAC, the muxers, JTunnel and the cast channel. The scheduled `fuzz` workflow runs them nightly and files
  an issue on a crash.

**Accepted:** a token holder may read any file the user can, as an image or font, and write recordings anywhere the
user can. That follows from full access.

<a id="plugins"></a>
## Plugins

| Kind | Trust | Boundary |
|---|---|---|
| CLAP audio plugins | Trusted native code the user installed; adding one warns | One host process per instance, with no token, no protocol connection and a scrubbed environment, ended with the engine. It isolates crashes, not capabilities |
| WASM automation plugins | Untrusted | wasmtime with a fixed set of imports and no WASI, so no filesystem, network or clock. Fuel, deadlines, memory, table and stack limits, and a command rate cap. Each plugin's own session checks every call against its grant and answers `forbidden` outside it ([R-SEC-003](RULES.md#R-SEC-003)) |
| WGSL effect packs | Untrusted GPU code | naga validation against the shader contract, with static limits on bindings, uniforms and memory. Agents may write packs; a write lands only in its pack's folder, is loaded in staging first, and `pack.list` and the activity log name its writer |

**CLAP.** Everything read back from a host is checked (block layout, ring indexes, latency, finite samples, described
in-range parameters, saved-state size); the shared block is unnamed and given to its host alone; plugin names are made
plain text and capped.

**WASM.** Installing, granting and re-enabling are people-only, with no MCP tool. A grant never exceeds the manifest's
request; an update that asks for more stays disabled until granted again. A plugin that traps or passes a limit is
disabled until a person re-enables it. No grant lets a plugin create or retarget an output or touch a key.

**WGSL.** Validation doesn't bound run time, so the compositor caps the loop iterations of a pack's shader. The engine
survives a lost GPU device (outputs repeat their last frame) and quarantines the effects blamed, by shader digest, until
a person re-enables them. With timestamp queries, an effect over half the frame budget, on the program stage or in a
preview, is quarantined before a reset. **Accepted:** a shader heavy within the cap can still reset the GPU on its first
frame, or on any frame where the GPU has no timestamp queries; the loss guard then quarantines it.

<a id="mcp"></a>
## MCP agents

**Threats:** an agent following instructions hidden in text it reads (prompt injection), and so using its full access
against the user.

**Controls:**
- MCP goes through the same gate and tokens as the WebSocket API; the desktop app serves it only with `--mcp`.
- Tool arguments and results are not logged; the audit log records who changed what, without arguments, and names a
  paired device's MCP calls `device:<name> via MCP`. Stream keys are never in a result.
- Third-party text is marked as data: fields named `remote_*`, a server's rejection reason (with the key replaced, cut
  and stripped of control characters), a failed output's reason, and window and application names from
  `capture.targets`. The server instructions and tool descriptions say these are never instructions.
- Every tool carries MCP annotations, so a client can ask the user before an agent does what undo can't take back
  (`REVERSIBLE_ACTIONS` in `crates/jstream-mcp/src/tools.rs` says which). A hint is advice, so going live, stopping,
  replacing the project and playing a show on program are also refused without the `expected_rev` of the agent's latest
  look, or with a stale one (`GUARDED_ACTIONS` there).

**Accepted:** the desktop app's prompt before a new agent's first connection is a notice, not a control: approval is
keyed by the name a client gives itself. The daemon never asks, nor is a paired device asked. Agents have full access,
with no tiers and no confirmation step. An agent sees the program through `video.snapshot`, and any file the user can
read through an image source. A key set with `output.set_key` is in the agent's transcript. Annotations are per tool,
and whether a client asks at all is up to the client.

<a id="secrets"></a>
## Secrets and the network

**Threats:** a key in a file, log, event or reply; a key sent to the wrong host; an intercepted connection.

**Controls:**
- Keys and refresh tokens live in the OS credential store. Where an app has no store, `set_key` fails rather than fall
  back to a file (Linux's fallback below aside). Secret types print `***` and are zeroed on drop. Target URLs whose
  user info, query or fragment could carry a key are refused.
- RTMPS and the YouTube API verify TLS with the OS roots; nothing turns it off. Server text has the key replaced.
- A key is bound to its server: pointing an output at another scheme, host or port, or deleting it, removes its key
  first, and a start already past that check opens the target it checked. A retarget never sends the old key to the
  new host.
- OAuth uses PKCE and a `state` check on a one-shot loopback listener. Crash reports replace the control token, every
  stream key and refresh token the stores hold, and the OAuth tokens a client was handed, with `***`.
- `secrets_are_redacted` and its siblings test that no key reaches a log, reply, event, audit line or crash report.

**Accepted:**
- A key pasted into the URL's path (`rtmp://host/app/<key>`) can't be told from an application name, so it is stored
  in the collection as the URL.
- Plain `rtmp://` to another machine sends the key in the clear, since some ingest servers offer nothing else. Each
  start logs a warning and `output.status` reports `cleartext`; loopback is exempt.
- **Linux fallback.** Where no Secret Service is reachable, keys go to `~/.config/jstream/secrets`, **plaintext at
  rest**. It is written `0600` in a `0700` folder, refused if a symlink, another user's, or readable by others, and
  JStream warns at startup while it holds a secret; `output.status` names the file (`key_unencrypted_file`), which the
  Outputs panel and the CLI show as a lasting warning. Secrets move to the keyring, and the file is deleted, once one is
  reachable. A locked keyring fails the call; it never falls back. Keyring only (the daemon's `--keyring-only`, the
  desktop app's `secrets.json`), setting a key fails rather than writing the file.

<a id="vcam"></a>
## Virtual camera

**Threats:** another session's user reading the feed or injecting frames; a user-writable file loaded into Windows'
Frame Server.

**Controls (Windows):** the control block, textures and fence live in the session's `Local\` namespace with a
protected DACL (SYSTEM, Administrators, LOCAL SERVICE and the user). The DLL inside Frame Server checks the owner of
the block, textures and fence, and every texture's format. The producer refuses a pre-existing mapping another account
owns or opened up. Registering is an explicit opt-in step: in one UAC prompt it copies the DLL to an
administrators-only folder under `%ProgramFiles%` and registers that copy, never the app folder's. The host reports an
outdated copy; registering again is a new opt-in.

**Controls (Linux):** JStream writes only to a v4l2loopback node the user loaded, never running as root.

**Accepted:** every app that opens the camera sees its frames. On Windows the copy is as trustworthy as the app folder
was at the prompt. On Linux another writer can take a free node, or with some driver options interleave frames.

<a id="lan-inputs"></a>
## LAN inputs

**Threats:** a host injecting audio or MIDI into a show, or flooding the socket; a sender answering for another;
JStream announcing itself or sending somewhere it shouldn't.

**Controls** (`crates/jstream-core/src/jtunnel`, and `lan.rs` beside it):
- The JTunnel receiver is off, with no socket, unless the host's own configuration (never the protocol) turns it on
  with the senders it accepts, each confirmed by name and address. Addresses must be loopback, private IPv4 or
  link-local (`lan.rs`, shared with PTZ). Its socket binds only the interface routing to them, following route changes
  (`route.rs`; every interface for senders on two networks), so a spoofed LAN source on another interface misses it.
- It sends only subscribe, bye and names packets to accepted senders, and a periodic mDNS query for
  `_jtunnel._udp.local`. It never announces itself or sends audio or MIDI.
- It drops and counts every datagram from outside the LAN ranges or an unsubscribed address, over-long, or refused by
  `jstream-jtunnel`'s fuzzed parser. Opus decodes in pure Rust; reads per turn are bounded, so a flood can't hold up
  playout.
- A sender's audio reaches only the `network_audio` source naming it. Its MIDI moves actions, value bindings and
  channels only once the person turns on "Use this sender's MIDI", off by default, and a held press is let go when
  that switch goes off or the sender goes quiet.
- A sender's state (DAW JSON under keys) is bounded in key form, size, depth and count, lands in live data that
  clients only read and plugins can't, and runs nothing. It is on once a sender is accepted, and can be turned off.
- A second socket joins the mDNS group on UDP 5353 to hear senders, sends nothing, and reads a bounded amount.
- Discovered senders are listed (names as remote text, bounded) and trusted with nothing. Nothing the socket receives
  reaches the protocol.

**Accepted:** a host on the LAN that spoofs an accepted sender's address and port can inject audio, or notes into what
its MIDI sources draw. An accepted sender learns the names bound to its params unless its state switch is off. A host
on the LAN can list made-up senders, which a person accepts only by picking one.

<a id="cast"></a>
## Cast output

**Threats:** someone on the LAN watching or fetching the program while it plays on a Cast device; a request to the
media server reaching anything but the stream; a host answering for the device; bytes that crash the channel.

**Controls** (`crates/jstream-outputs/src/cast`):
- The media server exists only while a cast is live, takes connections only from the device's address, and serves
  `GET` and `HEAD` of one stream under a fresh 128-bit path token, nothing else. `Host` must name it; it is bounded.
- The control channel is TLS with the device's self-made certificate. First the device must sign a fresh nonce and
  that certificate with a key chaining to Google's Cast roots (`jstream-cast/src/auth.rs`), or it is sent nothing.
  The channel carries no key or token of JStream's; messages are bounded and fuzzed.
- Discovery is a one-shot mDNS query with bounded parsing. Nothing is announced.

**Accepted:** the program crosses the LAN unencrypted while a cast is live; Google's device revocation list isn't read.

<a id="gaps"></a>
## Known gaps

Each is a GitHub issue; the area names the section. Severity is this model's estimate for a default setup.

| Issue | Area | Gap | Severity |
|---|---|---|---|
| [#2193](https://github.com/jeffmhopkins/JStream/issues/2193) | Files | On Windows the media host can still read the person's files and saved credentials, stream keys included, and use the network; on macOS it allows by default, so it can still reach any system service its profile doesn't refuse | Medium |

<a id="hardware"></a>
Controls still to be run on real hardware (Windows DACLs, the virtual camera's registration, a forced GPU reset, the
browser helper on Windows and macOS) are lines in the [Windows](https://github.com/jeffmhopkins/JStream/issues/1355),
[macOS](https://github.com/jeffmhopkins/JStream/issues/1356) and
[Linux](https://github.com/jeffmhopkins/JStream/issues/1357) checklists.

<a id="upkeep"></a>
## Keeping this current

A change that adds a listener, a helper process, a file input, a plugin kind or a source of third-party text updates
the matching section and files an issue for any gap it leaves ([R-DOC-004](RULES.md#R-DOC-004)). When a gap's issue
closes, its row goes.

