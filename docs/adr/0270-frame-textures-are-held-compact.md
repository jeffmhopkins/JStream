<!-- @doc
id = "ADR-0270"
title = "Textures made from frames are held compact"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0270: Textures made from frames are held compact

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context

[ADR-0269](0269-model-textures-are-compressed-as-they-load.md) cut a 3D model's
textures. The rest of what the compositor holds was untouched. On an integrated GPU
whose memory is system memory, a 3D scene measured about 330 MiB of mip chains, 114 to
134 MiB of uploaded pictures and 144 MiB of a sky's baked nebulae, besides its models.

Each of those was held as half floats:

- **Uploads** (pictures, and CPU video frames) are converted on upload to premultiplied
  linear light in `Rgba16Float`, eight bytes a texel. Their bytes were 8-bit sRGB, so
  half of those bits hold nothing the picture had.
- **Mip chains** of an item placed in 3D or drawn small, and of a model's live texture,
  are `Rgba16Float` with every level down to 1 × 1, whatever they are built from. A
  1920 × 1080 chain is 21 MiB.
- **A sky's bake** (ADR-0174) is two cube maps of 1024 texels a face for each seed: the
  nebulae's four weights in `Rgba16Float` (48 MiB) and the band in `R16Float`. Up to
  four seeds are kept.
- On D3D12, each level of a chain had a bind group with a sampler that `mip.wgsl` never
  reads, and wgpu keeps a small buffer for each such group's samplers: about 300 of them
  in that scene.

Other ways were weighed:

- **Block compression (BC1, BC3, BC7) of chains and uploads.** A chain is rebuilt on the
  GPU whenever its source changes, every frame for a camera or a scene, so it would need
  a GPU encoder run each time. That is a much larger change than a format, for a
  quarter of the memory instead of a half. It stays open for still pictures.
- **Starting a 3D item's chain levels down**, as a 2D item drawn small already does
  (#1217). A 3D item's texel density changes across its surface and as the camera moves,
  so its chain would be rebuilt as it moves. Not done.
- **Fewer kept bakes.** A transition and a nested scene each need their own seed; the
  idle limit already lets an unread one go.

<a id="decision"></a>
## Decision

1. **Uploads are 8-bit sRGB.** A compact upload is `Rgba8UnormSrgb`: the same
   premultiplied linear light, encoded as sRGB as it is written and decoded by the
   sampler before it filters, so every pass that reads it sees what it saw before. The
   conversion draws a triangle into it (`ingest.wgsl`'s `fs_compact`) rather than
   writing it as storage, which an sRGB format can't be. A texel with alpha 1 holds the
   byte it was given. Data uploaded as floats (`upload_unit_f16`) stays `Rgba16Float`.
2. **Chains are 8-bit sRGB.** A compact chain is `Rgba8UnormSrgb`, written by the same
   passes; each level reads the one above with `textureLoad`, which decodes it. A chain
   made from a scene then holds light past 1 as 1. A panorama's chain, which a surface
   reflects, is always kept `Rgba16Float`, as reflections of a sun need light past 1.
3. **A sky's nebulae are packed.** A compact bake's nebulae are `Rg11b10Ufloat`, four
   bytes a texel: each colour's light and how pale its heart is, which `sky.wgsl` makes
   back into the four weights. The band stays `R16Float`. A device that can't draw into
   `Rg11b10Ufloat` (`RG11B10UFLOAT_RENDERABLE`, asked for by every engine device where
   the adapter has it) bakes full.
4. **A chain's levels bind no sampler.** Level 0 reads its source through the image's
   own group; each further level reads the one above through a group with its texture
   alone.
5. **It is a rendering setting, on by default.** `RenderFeatures::compact_textures`
   (protocol 0.212) is "Compact textures" in Settings › 3D rendering › Texture memory.
   The engine sets it on each frame's compositor (`Compositor::set_compact_textures`).
   A chain or bake made the other way is made again as it next draws, and an upload is
   uploaded again rather than rewritten when its pixels are at hand. A new compositor
   holds them full, so a caller that never sets it draws as before.

<a id="consequences"></a>
## Consequences

- Each kind takes half: on lavapipe a 1920 × 1080 upload 15.8 → 7.9 MiB, its chain 21.1
  → 10.6 MiB, and a seed's nebulae 48 → 24 MiB. For the scene in the context that is
  about 300 MiB less (165 of chains, about 60 of pictures, 72 of nebulae).
- A compact chain is as close to the box-filtered reference as a full one (the goldens
  of `tests/minified.rs` measure the same means and 99th percentiles), and a packed
  bake's sky is within 3 sRGB steps a channel of a full one's.
- A scene placed in 3D or shown on a model whose light goes past 1 is held at 1 in its
  chain, so a dimmed or bloomed copy of it is a little duller. The setting turns it off.
- A partly transparent texel of an upload is quantized after it is premultiplied, so a
  faint one is held to a little less precision than its straight colour had.
- Block compression of still pictures and a 3D item's chain starting levels down stay
  open, each its own ADR if a measurement calls for it.
