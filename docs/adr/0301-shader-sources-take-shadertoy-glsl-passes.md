<!-- @doc
id = "ADR-0301"
title = "Shader sources take Shadertoy GLSL passes"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0301: Shader sources take Shadertoy GLSL passes

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A shader source ([ADR-0093](0093-shader-sources-from-effect-packs.md)) is a program of WGSL
passes, and the custom shader editor writes one from Add source
([ADR-0135](0135-a-shader-source-from-add-source.md)). Most shaders people find and want
to show are written for Shadertoy: GLSL defining
`void mainImage(out vec4 fragColor, in vec2 fragCoord)`, reading `iTime`, `iResolution`,
`iFrame` and up to four `iChannel` textures, and spread over Buffer A to D tabs that
read each other and themselves. Porting one to WGSL by hand is mechanical but slow, and
the result no longer pastes back.

The two models line up. A Shadertoy buffer reading a buffer drawn before it this frame,
or itself or a later one from the frame before, is exactly ADR-0093's rule for a pass
reading a pass. An `iChannel` is a pass's input: another pass, an image, a scene or the
audio, whose image already has Shadertoy's sound texture's layout (spectrum on the first
row, waveform on the second). naga, which already validates every pack shader, has a
GLSL front end and a WGSL back end behind features of the version the workspace pins.

The ways Shadertoy differs: its rows count up from the bottom, its canvas and textures
hold sRGB code values where JStream's images hold premultiplied linear light, its
canvas ignores alpha, `sampler2D` values are passed to functions, and Shadertoy names
such as `noise` or `hash` are common in shaders and some are defined by JStream's shader
prelude, whose WGSL forbids redefining them.

**Tier.** Agent tier under [ADR-0043](0043-narrow-maintainer-tier.md) and R-GOV-005: it
adds a pass language to a pack format ADR-0093 accepted, and a protocol addition
(`pack.write` and `pack.read` carry `.glsl` files) that bumps the minor version only. It
makes no compatibility promise about Shadertoy, whose features are matched as far as
the decision below says and no further, and changes no security posture: the GLSL
becomes WGSL that passes the same validation, contract and memory caps as any pass.

<a id="decision"></a>
## Decision
1. **A source's pass may be a `.glsl` file,** a Shadertoy shader. Its `inputs` are its
   channels in order, `iChannel0` to `iChannel3`, at most four; an empty name leaves a
   channel unbound, reading transparent black. A channel on `daw`
   ([ADR-0304](0304-shaders-read-the-song-and-a-daws-data.md)) reads the DAW data image
   as stored, as one on `audio` reads the audio image. A source's `common` file may be `.glsl`
   too, and goes into the source's GLSL passes only, as a WGSL `common` goes into its
   WGSL passes only. An effect stays WGSL.
2. **It becomes WGSL when the pack loads.** A generated GLSL prelude declares
   Shadertoy's inputs, the source's uniform settings as globals named by their IDs, and
   the channels; `sampler2D` is a channel number, and `texture`, `textureLod`,
   `textureGrad`, `texelFetch` and `textureSize` take one. naga reads the GLSL and writes
   it out as WGSL, every function, global and constant of it renamed with a `glsl_`
   prefix so none meets a prelude name, and a generated `fs` sets the inputs from `sys`,
   `p` and the channels and calls `mainImage`. A problem in the GLSL names its file and
   line, as a WGSL one does.
3. **It reads and draws as Shadertoy does.** `fragCoord` and every channel count rows up
   from the bottom, so passes, images and scenes are the right way up whichever language
   reads them. The last pass writes sRGB code values and is opaque; an earlier pass is a
   buffer and keeps exactly what it writes. Images and scenes read as straight-alpha
   sRGB code values. Images repeat and the rest clamp to the edge. Reads are at level 0:
   a source's images and passes have no mip levels. `iMouse` is 0, `iDate` holds only
   the media clock's seconds, `iTimeDelta` is 1/60 and `iFrameRate` 60; cube maps, 3D
   textures, keyboard input and `mainSound` have no counterpart, and buffers hold 16-bit
   floats.
4. **The shader editor writes one.** Text that defines `mainImage` is written as
   `shader.glsl` for a shader source, and a filter refuses it, pointing to Add source.
   `// @iChannel<n> <name>` lines (0 to 3; `previous`, `audio` or a `scene` setting) set
   the channels in order; without them a GLSL source reads what a WGSL one would. Every
   other annotation means what it does for WGSL.
5. **Protocol 0.221:** `pack.write` accepts, and `pack.read` returns as text, `.glsl`
   files.

<a id="consequences"></a>
## Consequences
- A Shadertoy shader pastes into Add source › Shader and runs as written; a multi-buffer
  one becomes a pack with one pass per tab, written by hand or by an agent over MCP.
- The workspace's naga gains the `glsl-in` and `wgsl-out` features, which add one crate,
  `pp-rs` (BSD-3-Clause), the GLSL preprocessor.
- A WGSL shader that redefines a prelude name, such as its own `noise`, is now told the
  name is built in.
- GLSL that naga's front end does not read fails to load with naga's message, naming
  the line, and the engine keeps drawing the version that loaded last.
- `crates/jstream-effects/src/glsl_tests.rs` draws GLSL passes on the test adapter and
  checks their orientation, colour, buffers, images, scenes and settings.
