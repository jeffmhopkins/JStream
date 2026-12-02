<!-- @doc
id = "CRATE-jstream-media"
title = "jstream-media"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-media

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-media/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-media", "docs/adr/0140-source-types-and-decoding-scope-v3.md", "docs/adr/0014-media-clock.md"]
-->

Layer-0 media value types: plain data and the invariants that keep it consistent. No I/O,
no GPU handles, no platform code, no `unsafe`, and no dependencies on other JStream
crates (its dependencies are `thiserror` and `bevy_mikktspace`). Layering allows only strictly lower layers
([R-ARCH-002](../../docs/RULES.md#R-ARCH-002)), so this crate can't use
`jstream-types` (also layer 0); `Timebase` is its own type rather than a `Rational`.

Contents:
- **Time:** `Timebase` (a positive, reduced `num/den` seconds per tick, with constants for
  nanoseconds, microseconds, milliseconds and 90 kHz) and `MediaTime` (signed ticks in a
  time base). Media-clock timestamps ([ADR-0014](../../docs/adr/0014-media-clock.md)) are
  carried as `MediaTime`; `NANOS` is a convenient base for clock values, but the clock's
  unit is decided with spike S3 and `jstream-core`, not here. Arithmetic needs one
  time base and checks for overflow; `rescale` converts exactly, with explicit
  `Rounding`. Comparison is by value across time bases.
- **Pixels:** `PixelFormat` (NV12, P010, I420, BGRA8, RGBA8) with plane count, chroma
  subsampling, component size and `PlaneGeometry` per plane. Odd sizes round chroma up.
  `FrameSize` is non-zero.
- **Color:** `ColorInfo` (BT.601/709/2020, limited or full range), defaulting to BT.709
  limited, the engine's default output ([ARCH › Data model](../../docs/ARCHITECTURE.md#data-model)).
- **Video:** `VideoFrameInfo` (size, format, color, pts) and a CPU-backed `VideoFrame`
  whose plane count, strides and buffer lengths are checked against the format. A
  `Plane` owns its bytes or is a range of a buffer shared with other planes and frames
  (`Plane::shared`), so one frame can go to several readers without a copy; writing a
  shared plane copies it first. A frame gives up its planes (`into_planes`) and a plane
  its buffer (`Plane::into_data`), for a producer that fills them again; a plane still
  shared gives none, so nothing is copied for it.
- **Audio:** `AudioFormat` (non-zero sample rate, `ChannelLayout`, `f32` interleaved or
  planar `SampleFormat`) and `AudioBuffer`, whose sample count is always whole frames.
- **3D models** (`model`, [ADR-0107](../../docs/adr/0107-3d-models.md)): a checked
  `Model` of triangle `Primitive`s in a scene's axes (x right, y down, z toward the
  viewer), each with its node's and mesh's names from the file, which a live texture
  names it by ([ADR-0250](../../docs/adr/0250-a-model-shows-a-live-texture-on-each-part-it-names.md)), metallic-roughness `Material`s and `ModelTexture`s, each with its mips built
  on construction (in linear light for sRGB, weighted by alpha when it is coverage,
  `TextureAlpha::Coverage` for `ModelTexture::new`, else each texel alike,
  `ModelTexture::with_alpha` with `TextureAlpha::Ignored`; a byte's linear value
  and the byte of a linear value come from tables, which give what `powf` does,
  `an_srgb_byte_is_found_as_computed`), so the render thread
  only uploads them. `ModelTexture::fill_transparent`, for a base colour whose alpha
  is coverage, gives each fully transparent texel of every level the colour of the
  texel over it one level smaller, and mixes it into one under `NEARLY_TRANSPARENT`
  alpha by its alpha, so a sampler filtering straight colour adds no hidden colour to
  the edges that show
  (`a_transparent_texel_takes_the_colour_that_shows_near_it`,
  `a_nearly_transparent_texel_mixes_its_colour_by_its_alpha`). A `TextureRef` carries
  its `Wrap` modes along u and v (`Repeat`, `Clamp`, `Mirror`;
  [ADR-0305](../../docs/adr/0305-a-models-alpha-is-shown-as-its-material-says.md)). `Model::new` checks every index and reference and the ceilings: 20,000,000
  triangles, 512 textures, 16384 px a side, 8 GiB in all. A loader holds a model to
  `ModelLimits`, at most those (`ModelLimits::capped`): `DEFAULT` is 2,000,000
  triangles, 64 textures, 4096 px a side and 512 MiB, and the engine's 3D rendering
  settings change them, `compress_textures` among them. `ModelTexture::compress` block
  compresses a texture's levels in place
  ([ADR-0269](../../docs/adr/0269-model-textures-are-compressed-as-they-load.md),
  `model/bc.rs`, each large level on all cores): BC5 for a normal map
  (`TextureUse::Normal`), else BC1 when every texel is opaque and BC3 when not, a
  texture whose sides aren't whole 4 × 4 blocks left RGBA8. `ModelTexture::encoding`
  says which, and `ModelTexture::rgba` decodes a level as a GPU samples it (a BC5
  texel's blue the z of a unit normal). `ModelTexture::halve` drops a texture's top
  level, so a loader can shrink it to fit without filtering again (a compressed one
  whose new level 0 isn't whole blocks is decoded to RGBA8 first), and
  `ModelTexture::bytes` counts its levels as held. A `Model` shares its primitives and
  textures with each copy `Model::with_materials` makes (a posed copy,
  `Model::with_object_poses`, holds its own primitives). `model::shapes` builds the
  built-in plane, cube, sphere, cylinder and cone, a unit across, and `compute_tangents`
  fills tangents from texture coordinates by MikkTSpace (`bevy_mikktspace`), the tangent
  space normal-map bakers assume; a vertex it gives none gets any tangent perpendicular
  to its normal. A vertex the mesh shares across a UV mirror seam keeps the last face's
  tangent, so a normal map can show a seam there unless the file splits those vertices
  or ships its own tangents, as exporters do. `Lighting` (`studio`, `unlit` or `scene`, by
  the lights of its 3D scene, [ADR-0143](../../docs/adr/0143-scene-lights-and-depth-aware-scene-filters.md)) is how a model
  is lit, which the `model` source sets and the renderer draws. A vertex also names up
  to four palette slots with weights (`joints`, `weights`), all zero for a model without
  a rig, and a second texture coordinate `uv1` (`uv` again for a mesh without one); 96
  bytes on the GPU, `VERTEX_BYTES`. A `TextureRef` names the set it reads (`set`, 0 or
  1) and a 2 × 3 `transform` of its coordinates (`UV_IDENTITY` moves nothing;
  [ADR-0274](../../docs/adr/0274-a-model-reads-its-second-texture-coordinates-and-texture-transforms.md)).
- **Rigs** (`model::rig`, [ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
  decision 7): a `Rig` is a node tree (parents first, each node's rest translation,
  rotation and scale or a fixed matrix), palette `Slot`s (a node, times an inverse bind
  matrix for a skin's joint) and named `Clip`s of `Channel`s (translation, rotation or
  scale, with step, linear or cubic-spline keys). `Rig::new` checks parents, nodes and
  keys against their times, and the caps: 256 joints a skin, 4096 nodes, 4096 slots,
  16 Mi key values. `Rig::pose(clip, seconds)` works out the palette for a time (a
  rotation slerped, the short way), and `Rig::rest` the rest pose's, both in the scene's
  axes; `Rig::pose_into` is the same pose into buffers its caller keeps (a `rig::Posing`
  and the palette), which allocates nothing once they have grown to the rig (#2054): kept in glTF's y up, each slot turned by the flip on both sides. `rig::skin`
  places one vertex as the GPU does. `Rig::with_morphs` adds `MorphWeights`, one set
  of morph weights a node, which a clip's `Path::Weights` channels move (one value a
  target each key, at most 64 targets a node and 16 Ki weights a rig): the palette holds
  them after the slots, sixteen to a matrix (`Rig::palette_len`, `Rig::weight_base`,
  `rig::weight`), and a `Primitive`'s `Morph` keeps the deltas its set blends in;
  `Primitive::posed` places one vertex, its targets blended in, as the GPU does
  ([ADR-0278](../../docs/adr/0278-a-model-plays-its-animated-morph-weights.md)).
  `Model::rigged` builds a model with its rig, its
  bounds those of its rest pose, and refuses a weighted vertex naming a slot it hasn't
  (`ModelError::Joint`), so a model without a rig weighs nothing, and a `Morph` that
  doesn't match its set or its vertices (`ModelError::Morph`); its deltas count 48
  bytes a vertex a target (`MORPH_DELTA_BYTES`) toward the model's memory. It also lists the
  model's named objects (`Model::objects`, `Object`): each primitive's first name (its
  node's, else its mesh's) with the union of those primitives' rest-pose boxes, in file
  order, at most `MAX_OBJECTS` (256), for an editor to list and outline.
  `Model::with_object_poses` draws an unrigged model with some of those objects moved
  ([ADR-0268](../../docs/adr/0268-a-models-objects-move-and-turn-on-their-own.md)): each
  `ObjectPose` turns its object's vertices, normals and tangents about the centre of its
  box (z, then y, then x, `ObjectPose::matrix`) and moves them by its offset, in model
  units. The model's bounds and objects stay those of the file, and its version and
  picking hierarchy are new; `None` when nothing moves or the model is rigged.
- **Ray picking** (`model::pick`, [ADR-0218](../../docs/adr/0218-autofocus-meets-a-model-at-its-surface.md)):
  `Model::ray_hit` is where a ray in the model's own space first meets the surface it
  draws, beyond a minimum distance: blended triangles are seen through, masked ones
  count as opaque, and a single-sided triangle counts only from its front, its outward
  side in model space (a mirroring placement doesn't change it). An unposed model, or a
  rigged one at its rest palette, is searched through a bounding volume hierarchy over
  its rest pose, allocation-free per ray, shared by its clones and built on a thread of
  its own after the first ask (until then `ray_hit` meets nothing; `prepare_picking`
  builds it at once); another pose is skinned by its palette and searched triangle by
  triangle. Autofocus measures a model by it.
- **Packets:** `Packet` (codec, keyframe flag, pts, dts no later than pts, non-empty
  shared payload). `Codec` covers the [ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)
  baseline, H.264 and AAC, plus HEVC and AV1, the video codecs enhanced RTMP carries
  ([ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md)). Payload framing is a
  convention this crate doesn't check: H.264 and HEVC payloads are Annex B (start codes,
  as OS encoders emit them), AV1 payloads are one temporal unit of low-overhead OBUs, and
  AAC payloads are raw access units without ADTS. Muxers convert to the container's
  framing ([`jstream-mux`](../jstream-mux/README.md#purpose)).
- **Errors:** one `thiserror` enum, `MediaError`, whose variants carry the offending
  values ([R-RS-003](../../docs/RULES.md#R-RS-003)).
