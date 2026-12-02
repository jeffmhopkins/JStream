<!-- @doc
id = "ADR-0311"
title = "3D render target formats: a smaller surface buffer and a packed opaque sky"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0311: 3D render target formats: a smaller surface buffer and a packed opaque sky

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
Every colour target the 3D engine made was `Rgba16Float`, 8 bytes a texel, whatever it
held (#1990, from the performance review of the 3D engine, #1991). The largest per-pixel
target is the surface buffer a screen-space reflection reads
([ADR-0170](0170-generic-reflections-and-3d-rendering-switches.md) decision 4): three
such layers, 24 bytes a pixel (about 50 MB at 1080p), and as many again per sample in a
multisampled draw. On an integrated GPU the memory and the bandwidth to write and read it
are the limit. The sky backdrop
([ADR-0167](0167-a-sky-backdrop-for-3d-scenes.md)) is a canvas-sized layer too, 16 MB at 1080p, and
mostly fully opaque.

The layouts were:

| Layer | Held | Format |
|---|---|---|
| Surface 0 | the shading normal (xyz), `1 / w` | `Rgba16Float` |
| Surface 1 | the BRDF (rgb), the roughness | `Rgba16Float` |
| Surface 2 | the environment's reflection (rgb), whether one found on screen may replace it | `Rgba16Float` |
| Sky | the sky, premultiplied by its opacity | `Rgba16Float` |

<a id="decision"></a>
## Decision
**1. The surface buffer is 16 bytes a pixel.** Its layers become:

| Layer | Held | Format |
|---|---|---|
| Surface 0 | the shading normal folded onto the octahedron (two values in -1..1), `1 / w`, whether the reflection may be replaced | `Rgba16Float` |
| Surface 1 | the BRDF and the roughness, which lie in 0..1 | `Rgba8Unorm` |
| Surface 2 | the environment's reflection | `Rg11b10Ufloat`, or `Rgba16Float` on a device that can't draw and multisample into it |

The flag moves beside `1 / w`, so the reflection's layer needs no alpha. A device without
`RG11B10UFLOAT_RENDERABLE`, or that multisamples a colour layer at a count it can't
multisample the packed format at, keeps the reflection in half floats: 20 bytes a pixel.
The formats are the device's, from one function every pipeline that writes the buffer
(the surface, the layer pipelines with a surface, the merge, the multisampled resolve)
and every layer made for it take; a layer of another format given as a surface target
is refused. A multisampled draw's surface set follows them.

**2. A fully opaque sky goes in a packed layer.** A sky backdrop drawn at full opacity
(its item's opacity times any fade is 1) is drawn into a packed layer: `Rg11b10Ufloat`,
4 bytes a texel and no alpha, which reads as 1. One drawn under full opacity, and the
sky a warp cross-fades from, keep a plain layer. The engine draws only an opaque sky
into a packed layer and refuses any other draw into one. Like the sky's packed nebula
bake ([ADR-0270](0270-frame-textures-are-held-compact.md)), it packs only while the
`compact_textures` rendering switch is on: a smooth gradient in five or six bits of
mantissa can show steps of two or three 8-bit levels, and turning the switch off gives
the full-precision sky back.

**3. The floor mirror keeps its format.** The floor reflection filter
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 4) lays the mirrored picture
over the floor by its alpha, which is 0 where nothing was drawn, so it can't go in a
format without alpha.

**4. Idle targets go as they do now.** The review asked that targets a scene stopped
using go sooner. The stage's cache retires a layer the first frame nothing asks for it,
and the compositor's own targets (multisampled targets, depth buffers, depth of field's
layers, the scene depth, the surface depth, and #1983's depth-test buffers) go after
the same idle window, so nothing is changed.

<a id="consequences"></a>
## Consequences
- A surface buffer takes 16 bytes a pixel where the device packs, 20 where it doesn't,
  against 24: about 33 MB at 1080p against 50, and the same share less for each sample
  of a multisampled draw's set. A fully opaque sky takes 8 MB at 1080p against 16.
- The normal is quantised to the octahedron's two half floats, well under a degree; the
  BRDF to 1/255; the reflected light and an opaque sky to six or five bits of mantissa,
  within about 1.6 % and 3 % of each value. No golden moved on lavapipe.
- The readers of the surface buffer (`surface_resolve.wgsl`, `surface_merge.wgsl`,
  the screen-space reflection's `trace.wgsl` and `resolve.wgsl`) read `1 / w` from the
  first layer's third value and the flag from its fourth, and unfold the normal.
- A sky that fades in or out moves between a plain and a packed layer as it reaches or
  leaves full opacity, making the layer again once each way.
