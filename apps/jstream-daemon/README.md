# jstream-daemon

<a id="purpose"></a>
<a id="usage"></a>
## Purpose

The headless engine host. It runs a `jstream-core` `Engine` and serves it through
`jstream-server` on `127.0.0.1`: the authenticated WebSocket API, which `jstream-cli` and
the stdio MCP proxy use, and MCP over streamable HTTP at `/mcp` on the same port, so an
agent can connect without the proxy. With `--lan` it also serves a TLS-only listener for
paired devices on the network. Like every host it only wires the engine to its
interfaces: each connection and each MCP session gets its own session on the one engine.
Only an app may link both `jstream-core` and `jstream-server`
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)). How to run it is in
[headless](../../docs/guide/headless.md), and `jstream-daemon --help` lists every option
(also in [the CLI reference](../../docs/reference/cli.md)).

<a id="design"></a>
<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/main.rs` | Startup: command line, log directory, crash reports, logging, audit log, token, runtime, exit codes |
| `src/args.rs` | `USAGE` and the hand-rolled, pure parser |
| `src/serve.rs` | The engine on each platform's backends, its files, the browser backend, the server binding, the signals |
| `src/live.rs` | The live engine's wiring over any backends, key store and connect function (in the library target, so the tests build the same wiring on fakes) |
| `src/token.rs` | The control token file, through `jstream_server::token_file` |
| `src/logs.rs` | The data directory, and size-capped rotating log files |
| `src/youtube.rs` | A developer's OAuth client from `--youtube-client` or the environment |
| `src/register.rs` | `--register-vcam` and `--unregister-vcam` (Windows) |
| `src/components.rs` | The Media Foundation and AAC encoder check (Windows) |
| `src/heap.rs` | Heap counters for perf runs (feature `heap-stats`, never shipped) |
| `build.rs` | Delay-loads Media Foundation on Windows; embeds `Info.plist` on macOS |
| `Info.plist` | The macOS usage strings and bundle identifier |
| `tests/` | The binary driven as a client, the headless end to end, the real-receiver harness, the delay-load and plist checks |

On macOS the binary carries `Info.plist`, with bundle identifier
io.github.jeffmhopkins.jstream.daemon<!--fact:macos-daemon-bundle-id--> under the app ID
io.github.jeffmhopkins.jstream<!--fact:macos-app-id-->, so the camera, microphone and
system audio prompts work without an app bundle.

<a id="invariants"></a>
## Invariants

- The host's own listener is always `127.0.0.1` with the server's checks unchanged;
  other devices reach it only through `--lan`, which is opt-in
  ([R-SEC-002](../../docs/RULES.md#R-SEC-002)).
- The token file is created new and user-only (mode `0600`, or a protected DACL on
  Windows), and an existing one others may read is refused. A failed write leaves no
  partial token.
- No secret reaches a log line, a log file or a crash report: the control token, stream
  keys and OAuth tokens are registered with `jstream-crash`'s redaction as they pass
  through ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). The end-to-end test checks the
  log file for the token.
- Crash reports and logs stay local ([R-SEC-004](../../docs/RULES.md#R-SEC-004)), and the
  log files are bounded: a new file per run and per 10 MiB, the newest 10 kept.
- On Windows the daemon starts without Media Foundation and says so itself:
  `tests/delay_load.rs` checks that every Media Foundation DLL it lists is delay-loaded.
- Product code never encodes through FFmpeg
  ([R-DEP-002](../../docs/RULES.md#R-DEP-002)); the receiver harness's libx264 stand-in
  is test code only.

<a id="testing"></a>
## Testing

- `cargo test -p jstream-daemon`: unit tests; `tests/daemon.rs`, the built binary driven
  over WebSocket, MCP and plain HTTP and stopped with a signal; `tests/e2e.rs`, the
  headless end to end on the platform fakes on every OS; `tests/info_plist.rs`; and on
  Windows `tests/delay_load.rs`.

<a id="receiver-e2e"></a>

- **Real-receiver end to end** (`tests/receiver/`, Linux and macOS, `#[ignore]`d): the
  daemon's own wiring with real encoders and a real GPU compositor streams to `ffmpeg
  -listen 1`, records to MP4 and casts to a fake Cast device (mDNS, Cast v2 over TLS,
  device authentication with a test chain, a player fetching the segments; on macOS the
  engine finds it on loopback, not through the mDNS group), and `ffprobe` checks what arrived; one test runs the
  built binary with nothing faked. It needs `ffmpeg`, `ffprobe` and a GPU adapter
  (lavapipe will do), so run it with `cargo xtask e2e-stream`. The harness's rustdoc
  lists what each test checks. CI runs it as `e2e-stream` and `e2e-stream-macos`
  ([R-GIT-003](../../docs/RULES.md#R-GIT-003)).
- Not covered without hardware: hardware encoders, the virtual camera, real capture
  devices and the platform GPU paths. Those are in
  [the hardware pass](../../docs/process/hardware-pass.md).

<a id="pitfalls"></a>
## Pitfalls

- There is no default port, token file or collection file: without `--collection`
  nothing is saved.
- With the `cef` feature, CEF's cache is the data folder's `daemon/cef`, not the app's
  `cef`: CEF refuses a cache folder another process is using.
- A daemon started from a terminal on macOS is attributed to the terminal app, which then
  needs the camera and microphone grants.
- Off Windows there is no OAuth token store, so a developer's YouTube client is dropped
  with a warning.
- On Linux without a Vulkan hardware adapter the engine composites on Mesa's lavapipe,
  which must be installed.
