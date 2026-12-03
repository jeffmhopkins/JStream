# jstream-plugin-host

<a id="purpose"></a>
## Purpose

The out-of-process CLAP plugin host. The engine starts one per CLAP filter instance, so a
plugin that crashes or hangs costs only its own filter, never the engine, the audio
thread or an output. It is the only program that links `jstream-plugin-clap`, so
third-party native code never loads into the engine's process. It talks to the engine
only through the `jstream-plugin-proto` contract: the shared block for audio and
parameter changes, and the control channel on its stdin and stdout. It has no protocol
connection and no control token. The engine starts it; it isn't meant to be run by hand.

- `jstream-plugin-host scan <file>` writes one `Plugins` message: the file's audio
  effects the host can run, with their parameters.
- `jstream-plugin-host run <file> <plugin-id>` maps the shared block from the handle in
  the engine's first control message and runs that plugin over it until the engine stops
  it. Windows only.
- Exit status: 0 after a clean run or scan, 1 on a failure (also sent as an `Error`
  message and marked on the block), 2 for a usage error.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/main.rs` | The command line, the first `Block` message, and the exit status |
| `src/scan.rs` | `scan`: which effects in a file the host can run |
| `src/session.rs` | One run, on the main thread: start, activate, control messages, restarts, stop |
| `src/rt.rs` | The real-time loop: heartbeat, resets, skipping ahead, processing blocks |

<a id="invariants"></a>
## Invariants

- No `unsafe` in this app; the CLAP bindings are `jstream-plugin-clap`'s, and only this
  app links that crate (`cargo xtask lint-deps` checks it).
- A pass of the real-time loop never allocates, locks or waits on the engine
  ([R-RT-001](../../docs/RULES.md#R-RT-001)); the tests run a pass under
  `assert_no_alloc` with a flood of parameter changes.
- The shared block has no name, so no other process can open it.
- A block the host can't read, or that the plugin fails on, is not written, so the mixer
  bypasses it.

<a id="testing"></a>
## Testing

`cargo test -p jstream-plugin-host`. The tests host the CLAP plugin built into
`jstream-plugin-clap` (its `test-plugin` feature) over a block on the heap, with the
control channel over in-process pipes: runs, every failure, bad saved state, the first
message, and the loop's numbering, skipping, resets and pacing. Running a real plugin
file needs Windows hardware.

<a id="pitfalls"></a>
## Pitfalls

- During a plugin's restart the real-time loop is stopped, so another thread beats the
  heartbeat for at most `RESTART_GRACE`; a slower re-activation is counted as a hang.
