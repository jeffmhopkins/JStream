# jstream-plugin-clap

<a id="purpose"></a>
## Purpose

A safe wrapper over the CLAP audio plugin ABI, for JStream's out-of-process plugin host.
Layer 2, with `unsafe` allowed: a CLAP plugin is a C ABI in a native library. The raw types
come from `clap-sys` ([R-UNSAFE-004](../../docs/RULES.md#R-UNSAFE-004)) and the library is
loaded with `libloading`. **Only `jstream-plugin-host` links this crate**, and lint-deps
checks that no other member reaches it ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)),
so third-party native code never loads into the engine's process
([D-121](../../docs/DECISIONS.md#D-121)). It hosts stereo audio effects only.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The crate docs, `MAX_STATE_BYTES`, `MAX_BLOCK_EVENTS` |
| `library.rs` | `Library`: a loaded plugin file, its entry and factory, `PluginInfo` |
| `plugin.rs` | `Plugin`: one instance on the host's main thread; parameters, latency, state, activation, `MAX_PORTS` |
| `process.rs` | `Processor`: the active instance on the audio thread; never allocates |
| `host.rs` | The `clap_host` each instance gets, and the callbacks a plugin can make |
| `strings.rs` | Reading the plugin's C strings, capped |
| `error.rs` | `ClapError` |
| `testplugin.rs` | A CLAP plugin written in the crate against the raw ABI, for tests; `test_plugin` with the `test-plugin` feature |

<a id="invariants"></a>
## Invariants

- No crate but `jstream-plugin-host` depends on this one: `cargo xtask lint-deps`.
- Every `unsafe` block has a `// SAFETY:` comment
  ([R-UNSAFE-002](../../docs/RULES.md#R-UNSAFE-002)), and every callback a plugin can call
  catches panics ([R-UNSAFE-005](../../docs/RULES.md#R-UNSAFE-005)) and only sets a flag
  or copies bytes, so it is safe from any thread.
- Everything the plugin returns is checked before use: null pointers, counts (capped),
  port layouts, event headers and stream sizes. Hosting out of process contains a plugin's
  crashes, not its behaviour.
- `Processor::process` never allocates: tested under `assert_no_alloc` with a flood of
  events.
- `Plugin` is neither `Send` nor `Sync`, so only its creating thread deactivates and
  destroys the instance (a compile-fail doc test holds this).
- The `test-plugin` feature is never enabled in a release build.

<a id="testing"></a>
## Testing

`cargo test -p jstream-plugin-clap`. The tests host the built-in test plugin
(`src/testplugin.rs`): a stereo gain effect, an instrument, a mono effect, a gain effect
with a sidechain input and an auxiliary output, and an effect with too many ports. Loading
a real plugin file is checked only through `jstream-plugin-host` on Windows hardware; here,
a missing file is a load error and, on Linux, the C library (a native library with no
`clap_entry`) is refused.

<a id="pitfalls"></a>
## Pitfalls

- A `Plugin` dropped while its `Processor` still exists leaks the instance rather than let
  the audio thread destroy it.
- CLAP requires every port the plugin reports to be passed: sidechain inputs get silence,
  re-zeroed each block, and auxiliary outputs are dropped.
- A restart or latency change the plugin asks for is applied by deactivating and
  activating again; `deactivate` refuses while the `Processor` exists.
- Not built: the plugin's editor window, the `flush` path for parameter changes while
  inactive, and the thread-check and log host extensions.
