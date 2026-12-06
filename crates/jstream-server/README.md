# jstream-server

<a id="purpose"></a>
## Purpose

The server puts the control API on an authenticated WebSocket, so remote clients (the
CLI, the web UI, a stdio MCP proxy, a paired device) reach the engine. When the host turns
them on, it also serves MCP's streamable-HTTP transport, the web UI's files, the pairing
and camera pages, and a second, TLS-only listener for devices on the network. It is
written against `dyn Control` and `jstream-protocol` only, never the engine
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)): the host app hands it a `Connector` that
opens one session per connection. It is layer 4 because it owns the HTTP stack (axum,
hyper, tokio's network runtime), which neither `jstream-control` nor `jstream-mcp` may
carry. It must never admit a request that fails its checks, and never log or echo a
secret. How each piece behaves (status codes, limits, headers, log lines) is in the
rustdoc of its module (`cargo doc -p jstream-server --features tls`).

<a id="design"></a>
<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | `Server::bind`, `serve`, `serve_with_shutdown`, the `Connector`, the routes and the upgrade handler |
| `src/config.rs` | `ServerConfig` (address, extra hosts and origins, limits, timeouts, switches, files) and `Token` |
| `src/listener.rs` | Accepting TCP: the open-connection cap, the header-read deadline, `TCP_NODELAY` |
| `src/gate.rs` | The `Host`, `Origin` and credential checks every request passes, the device cookie, and the bounded log of failed credentials |
| `src/session.rs` | One connection: envelope to `Control` session and back, the bounded outbox, calls in flight, pings |
| `src/envelope.rs` | The protocol envelope's parsing and size limits |
| `src/preview.rs` | The session's binary preview channel, dropping to the next keyframe for a slow reader |
| `src/admitted.rs` | The `Control` wrapper each session gets: answers pairing, device and agent-approval calls itself |
| `src/approvals.rs` | Asking the person before a new agent connects |
| `src/devices.rs` | Paired devices, their tokens' lifetime and rotation, the open pairing code, and the device file |
| `src/pair.rs` | `POST /api/v1/pair` (code for a token or the device cookie), `POST /api/v1/pair/ask` and `POST /api/v1/pair/refresh` |
| `src/asks.rs` | Devices waiting for the person to answer their ask |
| `src/pair_page.rs`, `src/pair.html` | `GET /pair`, the token-free page a browser pairs on |
| `src/camera_page.rs`, `src/camera.html`, `src/camera-worklet.js` | `GET /camera/<source id>`: the page a paired phone sends its camera from, its microphone worklet and its manifest |
| `src/ui.rs` | The web UI's files from `ServerConfig::ui_dir`, with their headers and Content Security Policy |
| `src/ui_settings.rs` | `ui_settings.get` and `.set`, the settings file, and `UiSettingsView` for the host |
| `src/mcp.rs` | MCP over streamable HTTP at `/mcp`: sessions and their limits; `?tools=compact` for the compact tool profile |
| `src/token_file.rs` | The control token file: load or create it user-only, and the files beside it |
| `src/network.rs` | `NetworkConfig` and the TLS-only network listener (`tls` feature) |
| `src/identity.rs` | The network listener's key and self-signed certificate, and its fingerprint (`tls`) |
| `src/announce.rs` | The mDNS responder for `_jstream._tcp.local` (`tls`) |
| `src/switch.rs`, `src/network_state.rs` | Opening and closing the network listener while the server runs, and the state handlers read |
| `src/error.rs` | `ServerError` |
| `src/tests.rs`, `src/tests/network.rs` | End-to-end tests over real sockets |

<a id="invariants"></a>
## Invariants

- Every request, an upgrade or not, passes `Host`, then `Origin`, then a credential,
  before a session opens or a file is served
  ([R-SEC-002](../../docs/RULES.md#R-SEC-002)). The listener is on `127.0.0.1` unless the
  host chooses otherwise. `gate.rs`'s tests hold each check.
- Tokens are kept only as BLAKE3 digests and compared in constant time.
- A device token is accepted only over loopback or TLS, and the network listener accepts
  device tokens only, never the control token.
- A device token has a fixed lifetime from when it was issued, however often it is used,
  so one read later from recorded traffic opens nothing; devices keep working by
  trading theirs for a new one. `devices.rs`'s tests hold this.
- No token, pairing code, device cookie, stream key, session ID or message content is
  logged, echoed or put in an event ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). The
  tests `tests::pairing_codes_and_device_tokens_are_never_logged`,
  `tests::stream_keys_are_never_echoed_or_logged` and
  `gate::tests::refusals_are_logged_without_the_token` hold this.
- Every resource a client can hold is bounded: open TCP and WebSocket connections, MCP
  sessions, header-read, handshake and liveness deadlines, request and frame sizes, the
  outbox, open pairing asks and approval requests. `Server::bind` refuses a zero limit.
- A slow client never slows the engine: its outbox overflows into one `events.dropped`
  notice.
- The server installs no `tracing` subscriber; the host does
  ([R-RS-005](../../docs/RULES.md#R-RS-005)).
- User-only files (the device file, the UI settings, the approved agents, the
  certificate) are written through a temporary file and a rename; on Windows they get a
  protected DACL from `jstream-platform-windows`.

<a id="testing"></a>
## Testing

`cargo test -p jstream-server --features tls`. The tests bind real loopback sockets and
drive the server with a WebSocket client, plain HTTP and TLS, against a fake
`Connector`; nothing leaves the machine. Without `--features tls` the network listener's
tests don't build. `jstream-daemon`'s end-to-end test runs the server inside the real
daemon.

<a id="pitfalls"></a>
## Pitfalls

- A page on an extra origin in `ServerConfig` is trusted as the server's own: it can use
  any credentials the browser holds for the server, a cached `Basic` password included.
- `ServerConfig::tls` says whether the host's own listener is reached over TLS; only
  tests turn it on. The network listener is always TLS.
- With `ServerConfig::pairing` off, the gate accepts no device token at all, even one
  already in the device file, except while the network listener is open.
- The agent approval is a notice with a veto, not a control: a client can pass by naming
  itself after an approved one.
- Chromium sends no `Sec-Fetch-Site` on a WebSocket handshake, so a cookie-admitted
  handshake passes on its exact `Origin` instead.
