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
   (Windows, Linux, macOS) take `jstream_platform::memory_hints()`: blocks of 4 MiB,
   growing to 8 MiB. A texture or buffer larger than a block gets memory of its own,
   released when it is freed, and a block that live textures pin holds at most 8 MiB.

<a id="consequences"></a>
## Consequences

- In `cargo xtask perf3d` (lavapipe, 24 models, 640×360), what stays after the extras go
  off falls from about 250 MB to about 120 MB, and the allocator's reserve from 316 to
  180 MiB, with allocated memory back at its level before the extras. Frame times are
  the same. Of what remains, about 56 MiB is still reserve that live textures pin, and
  about 60 MB is the driver's (lavapipe's compiled pipelines for the extras, which the
  compositor keeps so turning one back on doesn't compile again).
- More textures have memory of their own: at 1080p every layer does. Vulkan allows at
  least 4096 allocations, far more than a scene makes.
- A draw that reads the backdrop after it was let go makes it again: one texture, once
  in `IDLE_TICKS` ticks at most.
