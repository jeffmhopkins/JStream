<!-- @doc
id = "ADR-0269"
title = "A model's textures are compressed as it loads"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0269: A model's textures are compressed as it loads

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context

A 3D model's textures are most of its memory. A loader decodes each PNG or JPEG to
straight RGBA8 and builds its mips: four bytes a texel, and a third more for the mips.
The renderer compressed them on upload, BC1 for an opaque texture and BC3 for one with
alpha. It did so only where the device had `TEXTURE_COMPRESSION_BC`, and never for a
normal map, because BC1's four colours a block bend normals into steps the light shows.

Three things kept that from saving much:

- The engine's devices on Windows, Linux and macOS never asked wgpu for
  `TEXTURE_COMPRESSION_BC`, though every desktop GPU has it. Only the test device did.
  So in the app every texture went up as RGBA8. A model of 21 textures of 2048 texels a
  side took about 440 MiB of GPU memory, which on an integrated GPU is system memory.
- Normal maps stayed RGBA8 even where compression ran. In typical PBR models they are
  about two thirds of the memory a compressed upload leaves.
- The model on the CPU kept its RGBA8 levels as long as its source lived.
  `Model::with_materials` (a look change: a tint, a lighting switch) copied them, and
  every vertex. Each upload compressed them again, and there is one upload for each
  compositor that draws the model. The model memory limit (`model_max_mib`) counted the
  RGBA8 bytes, so a model whose textures would fit compressed still had them halved.

Other ways to get there were weighed:

- **KTX2 with Basis Universal (`KHR_texture_basisu`).** It helps only files authored
  with it, and models are commonly shipped with PNG and JPEG. Transcoding needs the
  Basis transcoder, which is C++ (or a young port), a dependency for files few have. A
  file that uses the extension with a PNG or JPEG fallback already loads the fallback.
  One without a fallback is drawn without that texture, with a warning.
- **A disk cache of compressed textures.** Compressing a 2048 texture on all cores
  takes tens of milliseconds, off the render thread. A cache would add a folder to
  manage and invalidate, for little gained.
- **BC7 for colour.** It looks better than BC1, but a good BC7 encoder is far larger
  than a BC1 one. BC1 is what the renderer already used for colour.

<a id="decision"></a>
## Decision

1. **The loader compresses, once.** The glTF loader compresses each texture after it
   builds the mips, on the loader's thread, and the model holds the blocks
   (`ModelTexture::compress`). Colour or data whose every texel is opaque becomes BC1,
   one with alpha BC3, and a normal map BC5 (red and green). A texture whose sides
   aren't whole 4 × 4 blocks stays RGBA8. Each level is compressed on all cores. The
   encoder (`jstream-media`'s `model/bc.rs`) is the renderer's, moved, with BC5 added.
   BC5 is two BC4 channels with eight steps between each block's ends, so a normal
   keeps about the precision RGBA8 gave it.
2. **The memory limit counts what is held.** `model_max_mib` counts each texture's
   compressed bytes, which are what the GPU holds. A model's textures are halved to fit
   only when they don't fit compressed. Halving a compressed texture drops its top
   level, as for RGBA8. If its new level 0 isn't whole blocks (a side of a few texels),
   it is decoded to RGBA8.
3. **The renderer uploads what it is given.** A texture goes up in the format it is
   held in. It is decoded to RGBA8 on upload, as a GPU would sample it, on a device
   without BC sampling, or when a short-of-memory retry leaves a level 0 that isn't
   whole blocks. Every engine device asks for `TEXTURE_COMPRESSION_BC` where the
   adapter has it.
4. **A normal map's z is made where it is sampled.** The model shader reads only a
   normal map's red and green, and takes z as `sqrt(1 − x² − y²)`. BC5 has no blue. An
   RGBA8 map's blue is the same z for a unit normal, as glTF requires.
5. **A model shares its meshes and textures.** `Model` holds its primitives and textures
   behind an `Arc`, so a look change copies its materials, not its texels or vertices.
6. **It is a rendering setting, on by default.** `RenderFeatures::model_compress_textures`
   (protocol 0.211) turns compression off for anyone who wants every texel as the file
   has it, at up to eight times the memory. Settings › 3D rendering › 3D model limits
   shows it as "Compress model textures". A change rebuilds every model source, as a
   limit change does.

<a id="consequences"></a>
## Consequences

- A model of 21 textures of 2048 texels a side, six of them normal maps, takes 73 MiB
  where it took 437 MiB on the CPU, and as much on the GPU of a device that never
  sampled BC. One of 11 such textures takes 32 MiB where it took 213 MiB. A model whose
  4096 textures took 853 MiB as RGBA8, halved twice to fit 512 MiB, now fits whole at
  about 128 MiB.
- Loading takes longer by the compression: about a second more for the larger model on
  four cores. Uploads no longer compress, so a second compositor or a look change costs
  no more compression.
- BC1 and BC5 are lossy. A texture with fine colour gradients may band a little up
  close, which the setting can turn off.
- A normal map whose normals aren't unit length is drawn as if they were.
- KTX2 and Basis Universal, a disk cache, and BC7 stay open. Each would be its own ADR
  if a file or a measurement calls for it.
- Other GPU memory (the compositor's frame mip chains, image sources, a sky) is not
  touched here.
