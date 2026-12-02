# jstream-media

## Purpose

Layer-0 media value types: timestamps and time bases, pixel formats, CPU video frames,
audio buffers, encoded packets, and 3D models with their rigs. It is plain data and the
invariants that keep it consistent. It must never do I/O, hold GPU handles, call platform
code, use `unsafe`, or depend on another JStream crate: its only dependencies are
`thiserror` and `bevy_mikktspace`. Capture, render, audio, encode and output code all
share these types, so a change here reaches every layer above.

## Map

| Module | What it holds |
|---|---|
| `time.rs` | `Timebase` (a positive, reduced `num/den`) and `MediaTime`, checked arithmetic and exact `rescale` |
| `pixel.rs` | `PixelFormat`, `PlaneGeometry`, `ChromaSubsampling`, `FrameSize` |
| `color.rs` | `ColorInfo`: colour space and range, BT.709 limited by default |
| `video.rs` | `VideoFrameInfo`, `VideoFrame` and `Plane`, owned or shared without a copy |
| `audio.rs` | `AudioFormat`, `ChannelLayout`, `SampleFormat`, `AudioBuffer` |
| `packet.rs` | `Packet` and `Codec`, with each codec's payload framing |
| `error.rs` | `MediaError`, one `thiserror` enum |
| `model.rs` | `Model`, `Primitive`, `Material`, `ModelTexture`, `ModelLimits`, `Object`, `ObjectPose` |
| `model/bc.rs` | BC1, BC3 and BC5 block compression of model textures, and their decoders |
| `model/pick.rs` | `Model::ray_hit`: where a ray first meets a model, through a shared BVH |
| `model/rig.rs` | `Rig`: node tree, palette slots, clips, morph weights; `pose`, `pose_into`, `skin` |
| `model/shapes.rs` | The built-in plane, cube, sphere, cylinder and cone, and `compute_tangents` |

## Invariants

- **Layer 0, no JStream dependencies.** Layering allows only strictly lower layers
  ([R-ARCH-002](../../docs/RULES.md#R-ARCH-002)), so this crate cannot use `jstream-types`
  (also layer 0); `Timebase` is its own type rather than a `Rational`. `cargo xtask
  lint-deps` checks it.
- **No `unsafe`.** `#![forbid(unsafe_code)]` in `lib.rs`.
- **Values are valid once built.** A `Timebase` is positive and reduced, a `FrameSize`
  non-zero, a `VideoFrame`'s planes match its format, an `AudioBuffer` holds whole
  frames, and a `Model` or `Rig` has passed its index, reference and ceiling checks.
  Constructors return `MediaError` or `ModelError` naming the offending values
  ([R-RS-003](../../docs/RULES.md#R-RS-003)).
- **Time is exact.** Arithmetic needs one time base and checks for overflow; only
  `rescale` changes base, and it rounds as its `Rounding` says.
- **Packet framing is a convention, not checked.** H.264 and HEVC are Annex B, AV1 one
  temporal unit of low-overhead OBUs, AAC raw access units. Muxers convert.
- **Posing a rig allocates nothing** once its buffers have grown (`Rig::pose_into`), and
  `Model::ray_hit` on an unposed model allocates nothing per ray.

## Testing

`cargo test -p jstream-media`. Every test is a unit test beside its module (the rig's
are in `model/rig/tests.rs`). Nothing needs hardware, a GPU or a fake: the crate has no
I/O. The colour-table tests (`an_srgb_byte_is_found_as_computed`) check the sRGB tables
against `powf`; the BC tests decode what they encode and compare.

## Pitfalls

- A vertex the mesh shares across a UV mirror seam keeps the last face's tangent from
  `compute_tangents`, so a normal map can show a seam there unless the file splits those
  vertices or ships its own tangents.
- A model's axes are a scene's (y down), while glTF's are y up: the rig is kept in glTF's
  axes and each slot is flipped on both sides. Mixing the two turns a model upside down.
- `NANOS` is a convenient time base for clock values, not the media clock's unit.
