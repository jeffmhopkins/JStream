<!-- @doc
id = "ADR-0277"
title = "Every device suballocates from GPU memory blocks of 8 to 16 MiB"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0277: Every device suballocates from GPU memory blocks of 8 to 16 MiB

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

Amends [ADR-0272](0272-gpu-memory-goes-back-once-a-large-draw-is-over.md) decision 2,
which gave every device wgpu's `MemoryUsage` hint and held smaller blocks back until
their CPU cost was understood (#1905).

<a id="context"></a>
## Context

With `MemoryUsage`, the allocator's blocks grow to 64 MiB. After the 3D extras go off, a
few live textures made while they ran pin those blocks, so on a Radeon 780M (DX12) at
1080p the process held about 1.4 GB more than before them; with blocks of 8 to 16 MiB it
held about 0.7 GB more (ADR-0272, Consequences). The same measurement saw 10 to 15 ms
more CPU a frame with the extras on with every smaller size.

`cargo xtask perf3d` at 1080p on the same PC, on main after the floor mirror started
reusing its shared pass's depth (#1908), with two runs of each hint interleaved and a
trace of every heap the allocator made and destroyed:

- With every extra on, CPU time a frame was 12.6 and 14.3 ms with `MemoryUsage` and 13.4
  and 13.0 ms with 8 to 16 MiB blocks; GPU time was 13.4 to 13.6 ms with both. The extra
  CPU cost no longer shows.
- 8 to 16 MiB blocks make about 44 heaps a run against 15 to 18, mostly the 16.06 MiB
  layers of a 1080p half-float target, which get memory of their own: about 2 ms each,
  every few seconds rather than every frame. Destroying a heap took no measurable time.
- The process's resident memory with every extra on was 871 to 875 MB against 1,014 to
  1,025 MB, and after they went off again it was 421 to 435 MB above the bare scene
  against 555 to 572 MB.

<a id="decision"></a>
## Decision

`jstream_platform::memory_hints()` is wgpu's `Manual` hint with device blocks of 8 to
16 MiB, which wgpu halves for memory the CPU can see (4 to 8 MiB). It stays the one
place every device's hint comes from (ADR-0272 decision 2).

<a id="consequences"></a>
## Consequences

- A target larger than 16 MiB (a 1080p multisampled or half-float one, an image of
  2,048 pixels square or more) gets a heap of its own, made when it is and released when
  it is freed. The compositor keeps its targets across frames, so this happens when one
  is made, not every frame.
- `the_device_suballocates_from_bounded_blocks` now holds shared blocks to 16 MiB, which
  `MemoryUsage` and wgpu's default both exceed even on lavapipe, so it catches a return
  to either.
- On lavapipe at 640×360 (`cargo xtask perf3d`), turning the extras off now leaves about
  22 MB resident above the bare scene, against about 215 MB with `MemoryUsage`
  (ADR-0272), so the benchmark's `max_rss_retained_mb` drops from 512 to 128 (#1888).
