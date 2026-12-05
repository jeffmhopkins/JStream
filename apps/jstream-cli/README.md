# jstream-cli

<a id="purpose"></a>
<a id="usage"></a>
## Purpose

The command-line client: it drives an engine from a shell or a script, and its `mcp`
subcommand is the stdio MCP proxy that lets an agent reach an engine. It is a client like
the web UI, so it talks to the engine only through `jstream_control::Control` and the
`jstream-protocol` types, and must never link the engine
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)). Each command maps onto one protocol call:
the handshake, queries, a batch of edits, actions and the event stream, with human or
`--json` output and one exit code per failure kind. `jstream-cli --help` is the full
usage; it is also generated into [the CLI reference](../../docs/reference/cli.md). A real
engine is served by `jstream-daemon` or the desktop app: point `--url` at the URL it
prints and `--token-file` at its token file ([headless](../../docs/guide/headless.md)).

<a id="design"></a>
<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/main.rs` | Locks stdin, stdout and stderr and hands them to `run`; the exit status |
| `src/args.rs` | `USAGE` and the hand-rolled parser: `&[String]` in, an `Invocation` out |
| `src/run.rs` | Runs a command over a `Control` session from a connector; fits new capture items to the canvas |
| `src/exit.rs` | The exit codes, and `CliError`, which keeps the protocol error code |
| `src/block.rs` | A thread-parking `block_on` for `Control`'s futures: no async runtime |
| `src/mcp.rs` | `jstream-cli mcp`: `jstream-mcp`'s server on stdio over the CLI's session; `--tools compact` serves the compact tool profile |
| `src/bench.rs` | `jstream-cli bench`: a reproducible load run judged against pass or fail gates |
| `tests/exit_codes.rs` | The binary's exit codes (needs the `mock` feature) |
| `tests/mcp.rs` | The binary's `mcp` against a real `jstream-server` on loopback |

<a id="invariants"></a>
## Invariants

- No engine dependency ([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)); `cargo xtask
  lint-deps` checks the layers.
- Output goes only through the `Write` handles `run` is given, never `print!`
  ([R-RS-005](../../docs/RULES.md#R-RS-005)), so the tests compare exact output. Under
  `mcp`, stdout carries only JSON-RPC lines.
- Every failure kind has its own exit code, so scripts can branch without parsing output.
- A stream key is read from a file or typed, never taken as an argument, and never
  printed ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- A default or release build has no mock: `--mock` needs the `mock` cargo feature.

<a id="testing"></a>
## Testing

`cargo test -p jstream-cli --all-features`. The unit tests run commands against
`jstream-control`'s `MockEngine` and compare the human and JSON output; `tests/mcp.rs`
starts a real `jstream-server` on a loopback port. Without `--features mock`,
`tests/exit_codes.rs` doesn't build. Nothing needs hardware.

<a id="pitfalls"></a>
## Pitfalls

- `--mock` starts empty on every run, so through the binary the read commands show an
  empty collection; `--mock mcp` keeps one mock for the whole MCP session.
- `mcp` doesn't send `hello` itself: the server does, at `initialize`, with the MCP
  client's name, so the audit log names the agent. After the engine goes away every tool
  call fails with `disconnected` until the MCP client restarts the proxy.
- There is no default `--url` or token file; both are required.
