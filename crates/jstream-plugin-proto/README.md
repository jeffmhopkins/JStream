# jstream-plugin-proto

<a id="purpose"></a>
## Purpose

The contract between the engine's mixer and the out-of-process CLAP plugin host: the
shared-memory block one CLAP filter instance uses, and the framed control channel over the
host's standard input and output. Layer 0: no dependencies, no `unsafe` and no OS bindings,
so the mixer, the host and the tests share one definition and its tests run anywhere. Each
side treats what the other wrote as untrusted, and nothing the engine counts about the host
may live where the host can write it. Mapping the block and starting the host are
`jstream-platform-windows`'s; watching and restarting it is `jstream-core`'s
`HostSupervisor`; the host itself is `jstream-plugin-host`.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The crate docs (the per-block hand-off, tearing, trust, compatibility), `MAGIC`, `VERSION`, depths, `LIVENESS_MS`, `first_useful` |
| `shared.rs` | `Shared`: the whole `repr(C)` block, `Shared::init`, `Shared::config`, the ready hand-shake |
| `status.rs` | `Status`: the engine's configuration, the host's state, error, latency, heartbeat and counters |
| `ring.rs` | `BlockRing`: audio blocks in slots, published with a sequence word |
| `params.rs` | `ParamRing`, `ParamEvent`: parameter changes each way |
| `engine.rs` | `EngineBlock`, `MixerMisses`: what the engine keeps in its own memory |
| `control.rs` | The control channel's messages and framing, and the checks on what a host sends back |

<a id="invariants"></a>
## Invariants

- Every field of the block is atomic and every bit pattern is valid, the OS's zero fill
  included; compile-time assertions pin every offset.
- Any change to the layout, or to a field's meaning, bumps `VERSION`; a host uses a block
  only when `Shared::config` finds `MAGIC` and `VERSION` and every field in range.
- The mixer never waits: it writes block `n` and reads block `n − depth` in the same block.
  With `SLOTS` slots and `depth` at most `MAX_DEPTH`, neither side rewrites a slot the other
  reads in normal running, and a copy that raced a rewrite is rejected.
- The mixer's miss counts live in `EngineBlock`, never in the mapping, so a host can't
  reset them to hide a degraded filter.
- `decode` refuses an unknown tag, a field past the end, an oversized list, a string that
  isn't UTF-8 and trailing bytes; a frame is at most `MAX_FRAME`.
- A parameter list or change from a host is checked (`valid_params`,
  `check_param_event`) before the engine uses it, and a saved state is at most `MAX_STATE`.

<a id="testing"></a>
## Testing

`cargo test -p jstream-plugin-proto`. No hardware and no OS calls. Two-thread tests check
that no torn block is ever accepted and that a host loop running against a mixer loop that
never waits returns each block `depth` blocks later. Every control message round-trips
through a stream, and every truncation and malformed payload is refused.

<a id="pitfalls"></a>
## Pitfalls

- A filter numbers its blocks on from the input ring's head when it is built, so when the
  engine rebuilds a chain a new filter can take over a block whose filter was removed, and
  the host carries on. A restarted host gets a new block, and the filter is built again,
  since its plugin latency may differ.
- Parameter-ring counts further apart than the ring's size read as empty and full, since
  the other process wrote them.
