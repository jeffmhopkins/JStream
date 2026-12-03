# jstream-plugin-wasm

<a id="purpose"></a>
## Purpose

The host for sandboxed WASM automation plugins. A plugin is a core WASM module, compiled
with [wasmtime](https://wasmtime.dev/), that reaches the engine only through `Control`,
and only with the commands it was granted. Layer 3, no `unsafe`. It must never give a
plugin an ambient capability: no WASI, filesystem, network, clock, randomness or host
memory, and never `Control` whole ([R-SEC-003](../../docs/RULES.md#R-SEC-003),
[D-122](../../docs/DECISIONS.md#D-122)). Installing plugins, their manifests and grants,
pumping their events and disabling a failed one are `jstream-core`'s.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The crate docs and re-exports |
| `abi.rs` | The plugin ABI, version 0 and unstable: the five imports, the statuses and what each leaves to read |
| `plugin.rs` | `PluginHost` (the wasmtime engine and its epoch ticker), `Plugin` (load, `invoke`, `deliver_event`), `PluginConfig`, `Refusals`, and the host functions |
| `capability.rs` | `Capabilities`: the commands a plugin may send, empty by default |
| `limits.rs` | `Limits`: fuel, wall-time deadlines, memory and table caps, commands a second |
| `rate.rs` | The sliding one-second window of commands sent |
| `events.rs` | `EventSender`, `MAX_QUEUED_EVENTS`: the bounded queue of events for a plugin |
| `block_on.rs` | Runs a `Control` future to completion on the plugin's thread |
| `no_ambient_capabilities.rs` | The test R-SEC-003 names |
| `error.rs` | `Error`: traps, out of fuel, past the deadline, over the memory cap |

Write a plugin against `abi.rs`: `cargo doc -p jstream-plugin-wasm --open`.

<a id="invariants"></a>
## Invariants

- A plugin's only imports are the five `jstream` functions; any other import, WASI's
  included, refuses it at load, before any of its code runs. WASI is not in the build.
  `no_ambient_capabilities` holds this.
- A call reaches `Control` only when it names at least one command and every command is
  on the plugin's `Capabilities` list, matched exactly. A denied, malformed or rate-limited
  call never reaches `Control`.
- Each invocation, and the load, runs on a fuel budget and a wall-time deadline; host calls
  that copy or parse bytes are charged to the same budget before they run. Memory, tables
  and the WASM stack are capped. A plugin's configuration can lower each limit, never
  raise it.
- At most 50 commands a second by default, every edit of a batch counting as one.
- A plugin runs on a thread that may block, never on an async executor's worker: its calls
  park that thread until `Control` answers.
- The event queue is bounded: an overflow drops the queued events and the plugin is next
  handed one `events.dropped` notice with their count.

<a id="testing"></a>
## Testing

`cargo test -p jstream-plugin-wasm`. No hardware. The tests build small WASM modules from
text and run them through a fake `Control`: refused imports, grants and denials, every
limit at its default and lowered (endless loops for fuel and deadlines, with fuel
unmetered for the latter), the rate window, event overflow, and `Refusals::Forbidden`.
The unit tests sit beside each module; `tests/plugin.rs` drives the public API.

<a id="pitfalls"></a>
## Pitfalls

- The deadline is enforced by a ticker thread that advances wasmtime's epoch every 10 ms
  (`EPOCH_TICK`), so a plugin gets at least its deadline and at most one tick more. The
  ticker runs while the host or any plugin loaded on it lives.
- Growing memory past the module's own declared maximum, below the cap, answers −1 as WASM
  says; past the cap it is a trap the plugin can't catch (`Error::MemoryLimit`).
- wasmtime's `runtime` build script compiles a small C helper, which is on the lint-deps
  native-code allowlist. Keep wasmtime's features to `cranelift`, `runtime` and `std`.
- Not built: a private data folder per plugin, and limits on what a plugin may write into
  names and other strings the UI and agents show.
