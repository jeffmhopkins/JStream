# jstream-render

<a id="purpose"></a>
## Purpose

The GPU compositor. Given a scene snapshot from `jstream-core`, it draws one canvas with
wgpu in premultiplied linear light: 2D and 3D items, nested scenes as layers, blend modes,
3D models with their lights, shadows, skies and grounds, and the built-in video filters.
It reads the result back as straight sRGB RGBA8 or converts it to NV12 for the encoders.
It is layer 2 with no `unsafe`: the platform crates hold the interop, and this crate
never calls wgpu-hal. It must never block the caller's tick on the control plane or on
I/O, allocate per item on the steady path, or drop a GPU resource on the render thread.
The decisions it carries out are under
[DECISIONS › Rendering and 3D](../../docs/DECISIONS.md#rendering-and-3d) and
[D-052](../../docs/DECISIONS.md#D-052); how it fits the GPU pipeline is in
[ARCHITECTURE › GPU pipeline](../../docs/ARCHITECTURE.md#gpu-pipeline).

<a id="map"></a>
## Map

The rustdoc on each module is the reference; start with the crate root (`lib.rs`), which
states the real-time contract, and `compositor.rs`, which walks through a frame.

**A frame, in order:** upload (`ingest.rs`) → mips (`mips.rs`) → composite and resolve
(`compositor.rs`, `composite.wgsl`, `resolve.wgsl`) → readback (`readback.rs`) or NV12
(`convert/`). Composite and resolve are one submit; every platform texture the scene
samples is staged before it and handed back in `PRESENT` by it.

**Placement, in short:** canvas pixels, x right, y down. A geometry's box, fit mode, crop
and flips come from the protocol's shared formulas; with 3D the item is a near-clipped
polygon of three to five vertices with a `w` each, drawn perspective-correct with
antialiased edges; through a scene camera it is placed by its pose. Details in `place.rs`.

| Module | What it holds |
|---|---|
| `compositor.rs` | `Compositor`: the frame's passes, layers, shortcuts that skip unchanged work, kept targets and `end_tick` |
| `scene.rs` | The snapshot types: `Scene`, `Item`, `Placement`, `Crop`, `Color` |
| `place.rs` | Placement math: geometry, 3D polygon, camera views, depth of field on cards, legacy |
| `image.rs` | `Image`: a texture with its alpha mode, extent, change count, content bounds and mip chains |
| `ingest.rs` | CPU frames and RGBA8 bytes converted on the GPU, full or compact, whole or held small |
| `mips.rs` | Mip chains per crop, box-filtered, starting levels down for items drawn small |
| `cache.rs` | `ResourceCache`: textures kept by the caller's IDs, retired behind a frame fence |
| `blend.rs`, `wipe.rs` | Blend-mode pipelines and backdrop copies; making a known region transparent |
| `color.rs` | sRGB transfer and premultiplying helpers shared with the shaders |
| `gpu.rs` | Opening a device: backends, adapter order, features, lost-device and error handling |
| `pipelines.rs` | Render pipelines shared by every compositor on a device, made once |
| `readback.rs` | `ReadbackRing` and `Copier`: frames read back without waiting |
| `convert/` | `Nv12Converter`: sRGB output to NV12, left-sited chroma, limited or full range |
| `downscale.rs` | `Downscaler`: a smaller copy of a drawn frame for a preview stream |
| `model/` | 3D models: upload, the shared scene pass, lights, shadows, surfaces, MSAA, FXAA and temporal AA (`smooth.rs`), depth of field (`focus.rs`) |
| `sky.rs`, `sky*.wgsl` | A 3D scene's sky backdrop: gradient or panorama, baked nebulae, stars, warp, pinned pictures |
| `ground.rs` | A 3D scene's ground plane, shaded as a scene-lit model, mirrored where glossy |
| `probe.rs`, `panorama_blur.rs` | A reflection probe's six faces to a panorama; a panorama's blurred levels |
| `filter/` | Built-in video filter kinds (`pack`, `aspect`, `multipass`, `assets`, `depth`), the harness, pack seams and shader-source programs |
| `transition.rs`, `turn.rs` | What a transition draws at a moment; orientation as one rotation |
| `spans.rs`, `timer.rs` | GPU time of a frame's units, and of pack passes and 3D extras |
| `error.rs` | `RenderError` |

<a id="invariants"></a>
## Invariants

- **Real-time.** `render` does no file or network I/O and never waits on the control
  plane ([R-RT-002](../../docs/RULES.md#R-RT-002)). What the cache frees comes back as
  `Reclaimed` for the caller to drop off the render thread
  ([R-RT-003](../../docs/RULES.md#R-RT-003)). The only thread this crate starts is a
  `Copier`'s `jstream-readback`.
- **Premultiplied linear light everywhere a filter reads.** Uploads are premultiplied
  before any filtering, so scaled and rotated edges don't darken
  (`a_two_pass_copy_round_trips_through_the_harness` and the blend tests in
  `src/tests/blend.rs`).
- **Nothing is freed while the GPU may still read it.** `ResourceCache` retires an image
  until the frame fence of the last frame that used it.
- **A shortcut never changes a pixel** ([D-095](../../docs/DECISIONS.md#D-095)): a kept
  layer, a patched redraw, a one-layer resolve, a kept sky or ground, a kept model draw.
  Each has a test that compares it with the long way, such as
  `a_layer_is_redrawn_only_where_its_items_changed` and
  `a_scene_of_one_whole_layer_is_resolved_straight_from_it`.
- **Every write into an image marks it** (`Image::mark_changed`). Mip chains and kept
  layers trust the change count.
- **A refused draw fails before any GPU work.** Non-finite placement, opacity outside
  `[0, MAX_OPACITY]`, an image from another compositor, a depth draw into a colour layer:
  `RenderError::Invalid`. A placement too large for `f32` draws nothing rather than
  failing the frame.
- **A pack's shader can't loop forever.** Before an effect pack's shader is built, every
  loop in it is bounded: an invocation runs at most `LOOP_LIMIT` loop iterations in all
  (`filter/bound.rs`, `a_pack_shader_s_endless_loop_ends_at_the_limit`).
- **A lost device never panics.** The uncaptured-error handler keeps the first error and
  `render` returns `RenderError::Uncaptured`; the caller opens a new compositor.
- **Bounded filters keep their promise.** A kind that reports a reach draws nothing
  outside it (`src/tests/content.rs` draws each bounded and whole).
- **Filter settings are reviewed like an API.** `tests/kinds.rs` snapshots every built-in
  kind's descriptor in `schema/kinds.snap`.

<a id="testing"></a>
## Testing

```
cargo test -p jstream-render
cargo test -p jstream-render --test kinds      # the descriptor snapshot
INSTA_UPDATE=always cargo test -p jstream-render --test kinds   # rewrite it
cargo bench -p jstream-render                  # composite and filter benches
```

CI has no GPU ([R-TEST-004](../../docs/RULES.md#R-TEST-004)). The tests open the
compositor hardware first, so a developer machine runs them on its GPU; CI runs them on
the software adapter, lavapipe on Linux and WARP on Windows. On Linux, install Mesa's
Vulkan drivers (lavapipe) or every GPU test fails with `RenderError::NoAdapter`.

The tests render offscreen and check pixels with a tolerance, so one test passes on
lavapipe, WARP and real GPUs. There are no golden image files. The kinds of check:

- **Pixel checks.** Flat, channel-pure colours round-trip exactly; a few codes of
  tolerance cover partial-alpha blends, which rasterizers round differently.
- **Grids.** Placements (`tests.rs`) are sampled every few pixels and classified by
  colour into a text grid written in the test, so a reviewer reads the expected layout.
- **CPU references.** Blend modes (`src/tests/blend.rs`) against the W3C composite; 3D and
  minified items (`src/tests/three_d.rs`, `src/tests/minified.rs`) against a supersampled CPU
  reference, asserting a mean and a p99 error per channel.
- **Goldens by feature.** Models (`model/tests.rs`), sky (`sky/tests.rs`), ground
  (`ground/tests.rs`), probes and each filter kind (`filter::testing` runs one filter
  over a small image and reads it back).

`ground_previews` is ignored by default; run it with `--ignored` to write each ground
surface to `target/ground-previews/` for a person to look at. The NV12 conversion has a
CPU reference in `convert/reference.rs`.

<a id="pitfalls"></a>
## Pitfalls

- **The output texture is reused.** A texture `render` returns is overwritten by the next
  `render`, even at the same size. Copy it if you need it later; readback bytes are
  already a copy.
- **An `Image` belongs to its compositor.** Drawing it in another is refused. Compositors
  on one context share pipelines and the device-loss watch, not images.
- **Forgetting `mark_changed`.** A write into an image's texels that doesn't mark it
  leaves stale mip chains and kept layers that still claim to hold the old draw.
- **Errors cross threads on a shared context.** Unless a compositor keeps its own errors
  (`Compositor::keeping_own_errors`), the next `render` on the device takes an error
  another thread raised.
- **A lost device leaves a small gap.** wgpu marks the device invalid before it calls the
  device-lost callback, so while a copy is under way a poll on another thread can free the
  buffer under it. Closing it would need every poll serialised against the reads, or
  `unsafe`; neither is done. Destroy a device deliberately only through
  `Compositor::destroy_device`.
- **Small sources still cost a chain.** A 2D item drawn small rebuilds a chain from its
  crop each time its source changes. Uploads held small (`upload_drawn`) keep that cheap;
  an import (a capture on the GPU path, a page) is held whole, so only `MAX_SKIP` levels
  are skipped. Several crops of one image drawn small at once can push each other's
  chains out.
- **Captured alpha is ignored.** `import_opaque` reads every texel's alpha as 1, which is
  right for a capture whose driver or HDR mode leaves alpha below 1.
- **Packed and compact formats.** A fully opaque sky may go into a packed layer
  (`Rg11b10Ufloat`, no alpha); a sky under full opacity drawn into one is refused.
  Compact uploads hold sRGB in 8 bits, so their darks keep the source's own steps.
- **Idle memory.** What 3D options hold goes only through `Compositor::end_tick`. A
  compositor that never ends a tick keeps it.
