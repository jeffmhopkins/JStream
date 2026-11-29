<!-- @doc
id = "ADR-0272"
title = "GPU memory goes back once a large draw is over: the backdrop shrinks, and every device takes one allocator hint"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0272: GPU memory goes back once a large draw is over: the backdrop shrinks, and every device takes one allocator hint

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context

Turning the 3D extras (shadows, floor reflection, probes, screen-space reflections,
anti-aliasing) on and off again left memory held (#1888). The compositor's own model
targets already go once idle (`Compositor::end_tick`, #1864). `cargo xtask perf3d` on
lavapipe, with a dump of every allocator block by label, showed what still stayed, with
the program back to the scene it drew before:

- **The backdrop.** [ADR-0082](0082-blend-modes-drawn.md) decision 4 made the texture
  that blend modes read one per compositor that only grows. A draw of a larger target
  that read it grew it from 1.8 MiB to 32 MiB, and it never shrank.
- **Blocks pinned by a few textures.** wgpu's `MemoryUsage` hint suballocates from
  blocks of up to 64 MiB (32 MiB for memory the CPU can see). The extras' targets filled
  new blocks, and layers and uploads made while they ran landed beside them. Once the
  targets went, those few live textures kept each block: 316 MiB reserved for 150 MiB
  allocated, against 156 and 120 before the extras.

Freeing a block a live texture is in would mean moving the texture; wgpu has no
defragmentation. A block can only be smaller.

<a id="decision"></a>
## Decision

1. **The backdrop shrinks.** It still grows to the largest target that reads it, so
   targets of different sizes in one frame share it. Every `IDLE_TICKS` ticks
   `end_tick` lets it go if no draw since needed all of it; the next draw that reads one
   makes it again at the size it needs. This amends ADR-0082 decision 4's "only grows";
   the rest of that decision is unchanged.
2. **Every device takes one allocator hint.** The render device and each platform's
   (Windows, Linux, macOS) take `jstream_platform::memory_hints()`, which is wgpu's
   `MemoryUsage`: blocks of at most 64 MiB, so a larger target gets memory of its own,
   released when it is freed. Linux and macOS took wgpu's default (256 MiB blocks)
   before. Smaller blocks are not taken yet (below); the one function is where they
   would be set.

<a id="consequences"></a>
## Consequences

- `cargo xtask perf3d`, 24 models, compared block sizes, each with the backdrop shrink.
  On a Radeon 780M (DX12) at 1080p, the process held this much more GPU memory after
  the extras went off: about 1.4 GB with `MemoryUsage`, 0.8–0.9 GB with 16–32 MiB
  blocks, and 0.7 GB with 4–8 or 8–16 MiB. GPU times were the same with every size, but
  with the extras on, CPU time a frame was 10–15 ms higher with every size smaller than
  `MemoryUsage`'s, against a 33 ms budget, and small textures were 20–50% slower to
  create. So the small blocks wait until that cost is found and fixed (#1905); with
  them, the memory win is about 0.7 GB at 1080p on that GPU.
- On lavapipe at 640×360, the backdrop shrink alone takes what stays after the extras
  from about 250 MB to about 215 MB.
- A draw that reads the backdrop after it was let go makes it again: one texture, once
  in `IDLE_TICKS` ticks at most.
