# jstream-control

<a id="purpose"></a>
## Purpose

The `Control` trait: the one async API through which every client (the CLI, the MCP
server, the web UI and the HTTP server) talks to the engine, whether it runs in the same
process or behind a WebSocket. Clients are written against `dyn Control` and never link
the engine; the host apps hand them an implementation. Layer 2: it builds only on
`jstream-protocol`, is WASM-safe, and needs no async runtime from its callers. It must
never depend on the engine or on `jstream-graph`, and never carry engine behaviour beyond
the mock's in-memory stand-in.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root; `WS_PATH`, `WS_PROTOCOL` and `WS_TOKEN_PROTOCOL_PREFIX`, shared with `jstream-server`; re-exports `jstream-protocol` as `protocol` |
| `src/control.rs` | The `Control` trait (`hello`, `call`, `events`, `binary`, `send_binary`) and the boxed future and stream types that keep it dyn-compatible |
| `src/error.rs` | `ControlError`: the engine's `WireError`, or a lost connection |
| `src/mock.rs` | `MockEngine` and `MockControl` (feature `mock`): an in-memory engine for testing clients |
| `src/mock/` | The mock's filter chains, audio, folders and labels, and keyframe scenes |
| `src/ws.rs` | `WsControl` on native targets (feature `ws`): tokio and tokio-tungstenite on a thread of its own |
| `src/ws_web.rs` | `WsControl` on `wasm32` (feature `ws`): the browser's `WebSocket` through `web-sys` |
| `src/ws_config.rs` | `WsConfig`, and the URL, token and end-reason handling both clients share |

<a id="invariants"></a>
## Invariants

- Clients hold `dyn Control` and never link the engine
  ([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)); the crate depends on no layer above 1
  ([R-ARCH-002](../../docs/RULES.md#R-ARCH-002)), which `cargo xtask lint-deps` checks.
- A transport failure is `ControlError::Disconnected`, never a protocol error, so no
  client mistakes a dropped socket for an engine answer.
- A `wasm32` build pulls no tokio and a native one no `web-sys`: the `ws` feature's
  dependencies are declared per target. CI's `wasm32` build checks it.
- The control token travels in the upgrade request, never in the URL.
- The mock answers what the engine answers: both it and `jstream-graph` must give the
  exact answers of the `jstream_protocol::parity` fixture, and `jstream-core`'s
  `InProcessControl` tests hold the engine to the mock.

<a id="testing"></a>
## Testing

`cargo test -p jstream-control --all-features` runs the mock's tests (the parity fixture,
each edit's checks and inverses, undo and live values) and the handshake helpers in
`ws_config.rs`. Nothing needs hardware. The native `WsControl` is tested end to end in
`jstream-server`, which runs a `MockEngine` behind a real server on a loopback port. The
browser client is tested through the web UI's Playwright suite
([jstream-ui end-to-end tests](../jstream-ui/tests/e2e/README.md)), and type-checks in
CI's `wasm32` build.

<a id="pitfalls"></a>
## Pitfalls

- The mock re-implements the graph's checks rather than calling them, because of the
  layer rule. A new edit or check in `jstream-graph` needs its twin in the mock, and a
  parity fixture case, or the two drift.
- After `Disconnected`, whether the call took effect is unknown: re-read the state.
- The client's event buffers are unbounded, and neither `connect` nor a call times out.
- Native `WsControl` speaks plain `ws://` only; the browser handles `wss://` itself.
