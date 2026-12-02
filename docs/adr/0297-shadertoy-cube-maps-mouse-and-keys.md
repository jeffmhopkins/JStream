<!-- @doc
id = "ADR-0297"
title = "Shadertoy cube maps, mouse and keys"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0297: Shadertoy cube maps, mouse and keys

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0301](0301-shader-sources-take-shadertoy-glsl-passes.md) lets a shader source run
Shadertoy GLSL, and left three Shadertoy inputs without a counterpart: cube maps,
`iMouse` (always 0) and the keyboard texture. Many shaders use one of them: a sky or
reflections from a cube map, a camera or a light steered by the mouse, a key that
switches a mode.

JStream draws a source for a programme, not for a viewer with a pointer on the canvas,
so there is no mouse or keyboard over the picture to read. What an operator has is a
source's settings, which they set from the Properties dialog, from a control surface or
from an automation. Reading the operator's actual keystrokes while a shader runs would
be a new privacy posture, so it is not done here.

**Tier.** Agent tier under [ADR-0043](0043-narrow-maintainer-tier.md) and R-GOV-005: it
widens ADR-0301's GLSL passes with three inputs inside the pack format ADR-0093
accepted, adds no protocol message and changes no security or privacy posture, since
the mouse and keys are ordinary settings and no input device is read.

<a id="decision"></a>
## Decision
1. **A source may have cube maps:** `cubes = { <name> = [six face images] }`, faces in
   the order +X, −X, +Y, −Y, +Z, −Z, square and all one size, at most 1024 pixels, each
   face as a cube map's face is seen from inside. They count towards the source's image
   limit with its `images`. A GLSL pass reads one on a channel with a direction
   (`texture(iChannel0, dir)`, `textureLod`, `textureGrad`); a WGSL pass reads it as
   `<name>_cube(dir)`. The engine lays the faces out as one image, three across and two
   down, and reads it at level 0 with linear filtering, kept half a texel inside each
   face, so a seam may show where faces meet.
2. **`mouse = true` gives a source the mouse settings** `mouse_x`, `mouse_y` (0 to 1,
   across and up from the bottom, 0.5 at first), `mouse_down` (a switch) and `click_x`,
   `click_y`. A GLSL pass reads them as `iMouse`, as Shadertoy sets it: `xy` the pointer
   in pixels, `zw` the click in pixels, `z` negative while the button is up and `w`
   negative always, since a setting has no first frame of a click. They are live
   settings like any other, so a control surface or an automation can move them.
3. **`keys = { "<code>" = "<label>" }` gives a source a switch setting `key_<code>` per
   key,** codes 0 to 255 as Shadertoy's keyboard numbers them, at most 32. A GLSL pass
   reads them through a channel named `keyboard`, Shadertoy's 256 × 3 keyboard texture:
   row 0 is the switch, row 2 (toggled) is the switch too, and row 1 (pressed this
   frame) is always 0. A key no `keys` entry declares reads 0. A WGSL pass reads
   `p.key_<code>`, and may not name `keyboard` as an input. The operator's keyboard is
   never read.
4. **The settings these add take their IDs,** so a parameter may not declare them.
5. **The shader editor writes them:** `// @mouse` sets `mouse = true`, each
   `// @key <code> "Label"` line adds a key, and `// @iChannel<n> keyboard` reads the
   declared keys. Cube maps need image files, so they come with a pack written by hand
   or over MCP.
6. **A GLSL struct gets the `glsl_` prefix** as its functions and globals do, so a
   shader may name one `VsOut` or `System`, as the prelude does.

ADR-0301 decision 3's list of what has no counterpart shrinks to 3D textures and
`mainSound`.

<a id="consequences"></a>
## Consequences
- A Shadertoy shader with a sky, a mouse-driven camera or key toggles runs after its
  channels and settings are declared; its mouse and keys show as settings in the
  Mouse and Keys groups.
- A shader that relies on a click's first frame (`iMouse.w > 0`) or on a key's press
  edge never sees one.
- `crates/jstream-effects/src/glsl_tests.rs` draws a cube map's faces from GLSL and
  WGSL, the mouse and keys through `iMouse` and the keyboard channel, and checks the
  manifest rules.
