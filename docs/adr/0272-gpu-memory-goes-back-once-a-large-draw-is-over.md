<!-- @doc
id = "ADR-0272"
title = "GPU memory goes back once a large draw is over: the backdrop shrinks, and devices allocate from small blocks"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0272: GPU memory goes back once a large draw is over: the backdrop shrinks, and devices allocate from small blocks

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
2. **Every device allocates from small blocks.** The render device and each platform's
   (Windows, Linux, macOS) take `jstream_platform::memory_hints()`: blocks of 8 MiB,
   growing to 16 MiB (half that for memory the CPU can see). A texture or buffer larger
   than a block gets memory of its own, released when it is freed, and a block that live
   textures pin holds at most 16 MiB.

<a id="consequences"></a>
## Consequences

- `cargo xtask perf3d`, 24 models, compared block sizes, each with the backdrop shrink.
  On a Radeon 780M (DX12) at 1080p, the process held this much more GPU memory after
  the extras went off: about 1.4 GB with `MemoryUsage` (64 MiB blocks, the same as
  before this change), 0.8–0.9 GB with 16–32 MiB, and 0.7 GB with 4–8 or 8–16 MiB.
  The allocator's reserve over what is allocated was 750–820 MiB with `MemoryUsage`
  and 80–110 MiB with 8–16 MiB. GPU times were the same with every size. About 0.6 GB
  of what stays is outside wgpu's allocator (the driver's). On lavapipe at 640×360,
  what stays falls from about 250 MB to about 125 MB.
- 8–16 MiB rather than 4–8 MiB: both hold the same, but creating a 512×512 texture took
  about 50% longer than with `MemoryUsage` with 4–8 MiB blocks, and about 20% longer
  with 8–16. With the extras on at 1080p, where the frame is GPU-bound, CPU time (which
  includes waiting on the GPU) was 10–15 ms higher with every size smaller than
  `MemoryUsage`'s. It was highest with 16–32 MiB, so it doesn't simply follow block
  size. That cost is left for a follow-up; the memory each frame holds is the larger
  problem on a GPU that shares system memory.
- More textures have memory of their own: at 1080p every multisampled target does.
  Vulkan allows at least 4096 allocations, far more than a scene makes.
- A draw that reads the backdrop after it was let go makes it again: one texture, once
  in `IDLE_TICKS` ticks at most.
