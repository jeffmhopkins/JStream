<!-- @doc
id = "ADR-0308"
title = "A 3D scene's environment light can lay a procedural ground under it"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0308: A 3D scene's environment light can lay a procedural ground under it

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A 3D scene can draw a sky behind it
([ADR-0167](0167-a-sky-backdrop-for-3d-scenes.md)), but nothing to stand on. Today a
floor is a `model` of shape `plane` or a `lit` card laid flat
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decisions 3 and 10), with a picture on
it. Both are finite, so their edge shows against the sky as the camera turns or rises;
a picture stretched over a plane large enough to reach the horizon shows its texels
near the camera and shimmers far away; and the line where the floor ends never meets the
sky's horizon, so a sky and a floor don't read as one world. The maintainer asked for
built-in grounds to go with the skies: a few looks a scene can pick, as it picks a sky.

What exists to build on:
- **The environment light** (ADR-0151 decision 9, ADR-0167): the first `environment`
  light of a scene is its sky; it lights `scene`-lit models and lit cards, and, with
  `backdrop` on, is drawn behind the scene through its camera into a layer placed under
  every item.
- **Scene lights and shadow maps** (ADR-0151 decision 3): up to 8 shading lights and two
  shadow maps, which a `scene`-lit model shades with in `model.wgsl`.
- **The camera's view** ([ADR-0094](0094-scene-cameras.md)): each canvas pixel has a ray.

The forces:
- A scene that doesn't use it draws and costs exactly as today, and every golden image
  stays as it is.
- It is a setting that `kind.describe` describes, so the UI's properties and the MCP
  tools take it with no hand-written code.
- It stays cheap on an integrated GPU: one pass over the canvas, no geometry, no
  textures to load.
- JStream stays general: grounds are kinds of surface, with nothing that knows what a
  scene depicts.

It is agent tier ([R-GOV-005](../RULES.md#R-GOV-005)): the feature was asked for, and it
changes no licence, security or privacy posture, compatibility promise or spending. It
adds settings that `kind.describe` lists and no protocol field. It extends ADR-0151
decision 9 and ADR-0167 and contradicts none of their decisions.

<a id="decision"></a>
## Decision
**1. The environment light can lay a ground.** The `light` kind's `environment` type
gains:

| Setting | Meaning | Default |
|---|---|---|
| `ground_surface` | What the ground is covered with: `none`, `grass`, `sand`, `water`, `rock`, `snow`, `studio` or `grid` | `none` |
| `ground_height_px` | Where it is: the plane `y = ground_height_px` of the scene's space (y runs down) | 1080, the bottom of a 1080p canvas |
| `ground_scale_px` | How big its pattern is: about a metre of the surface, or one grid cell, in scene pixels | 300 |
| `ground_tint` | What its colours are multiplied by, the grid's lines included | white |
| `ground_fade_px` | How far across it reaches before it has faded out | 60000 |
| `ground_reflection` | How strongly a glossy ground mirrors the scene's items, 0 to 1 (decision 8) | 1 |

Settings saved before these read as their defaults, so an existing environment light
lays no ground. It is a setting of the environment light, not of the scene, because it
belongs with the sky: the same light lights it, it hazes into that sky's horizon, and a
scene's look is picked in one place.

**2. What it draws.** In a 3D scene whose first environment light has a ground, each
canvas pixel's ray from the camera meets the plane, and the surface there is worked out
from where on the plane it is: procedural noise in the shader, with no texture, so it
never repeats or shows texels and costs the same at any size. It is drawn into a layer of
the canvas size, placed over the sky backdrop and under every item. Where the ray misses
the plane (above the horizon), and everywhere while the camera is below the plane, it is
transparent. Its item's opacity is its opacity, as a backdrop's is.

**3. The surfaces.** Each is a material, as a model's is: a colour, a roughness, a
reflectance and a normal bent by the surface's relief.
- `grass`: turf in patches of lusher and drier, with fine blades.
- `sand`: a desert floor in wind ripples over long, low dunes.
- `water`: open water in swells and chop that move with the media clock, nearly black
  and glossy, so it is mostly the sky and the items it reflects. Only water moves.
- `rock`: bare stone cracked into uneven slabs, weathered in patches.
- `snow`: soft drifts, with a faint sparkle near the camera.
- `studio`: an even grey gloss, as a stage's floor.
- `grid`: glowing lines every `ground_scale_px`, every fifth brighter, over a dark gloss
  floor. The lines give their own light.

A pattern finer than a pixel fades to its average by the pixel's footprint on the
ground, so the far ground doesn't shimmer.

**4. Lit as a scene-lit model is.** It is shaded with the scene's lights and the shadow
maps of those that cast them, as `model.wgsl` shades a `scene`-lit surface, and with the
environment's sky for its ambient light and its reflections. It receives shadows and
casts none. A scene whose ground needs shadow maps draws them before any model does,
and the models drawn after it read the same maps.

**5. It meets the sky at the horizon.** Over the last part of `ground_fade_px` it fades
out, and while the light is a backdrop it also hazes toward the sky just above the
horizon behind it on the way, so a ground under a backdrop runs into the sky's horizon
with no edge, and one without a backdrop fades into the scene's background.

**6. A still ground is drawn once.** A layer that still holds the same ground, drawn
through a camera that hasn't moved, with the same lights and unchanged shadow maps and
sky picture, is not drawn again. Water moves, so it is drawn each frame, as is a ground
that mirrors the scene (decision 8).

**7. Transitions.** A transition between two scenes draws each end's ground through its
end's camera, as their skies are drawn (ADR-0167): the one it leaves stays whole under
the one it shows when that has a ground too, and fades out otherwise.

**8. Glossy grounds mirror the scene.** Water, the studio floor and the grid's floor
mirror the items standing above them, at `ground_reflection`'s strength. Before such a
ground is drawn, its scene is drawn through its camera mirrored in the ground's plane, as
the engine draws it for `floor_reflection` (ADR-0151 decision 4): its models cut at the
plane and lit as they are but unshadowed, its cards with their cameras mirrored. Each
ground pixel reads that picture at its mirror pixel, moved by how its relief turns the
reflected ray and spread by its roughness, both less with distance; where an item shows
there it covers the sky the ground would reflect, through the same Fresnel weight. A
`floor_reflection` mirroring in the same plane in the same frame reads the same picture
rather than drawing it again. A `ground_reflection` of 0, or a matte surface, draws no
mirror. The mirror is drawn each frame the scene is, so a mirroring ground is too.

<a id="consequences"></a>
## Consequences
- A 3D scene gets an endless floor in one setting, which meets its sky at the horizon,
  takes its sun's shadows and is lit as its models are.
- It is a layer under every item, so it hides nothing placed above it, but it doesn't
  hide what is below it either: a model sunk into the ground shows its buried part.
  For the same reason the view depth, and so the depth-aware filters (fog, ambient
  occlusion, depth of field and `floor_reflection`), don't see it: it hazes and fades on
  its own instead of through fog, and mirrors the items itself (decision 8) rather than
  through `floor_reflection`. Writing the ground into the view depth is left for later.
- A mirroring ground draws its scene a second time each frame, as `floor_reflection`
  does, with that picture's view depth (which `floor_reflection` reads and the ground
  doesn't). The mirror is planar, so a ripple moves a reflection only as far as a pattern's
  height would, not as a true bent ray. A card that shows a nested scene is mirrored with
  the picture that scene had when the ground was drawn, before this frame's pass.
- A scene with a ground costs one full-canvas pass while its camera or lights move, and
  every frame for water or a mirroring ground: a few dozen noise reads a pixel and the shadow maps' taps.
- A ground that needs shadow maps draws them even where no model is lit by the scene.
- `ground.rs`'s goldens hold each surface to covering only below the horizon, hiding
  from below and at no opacity, fading and hazing far away, water moving and the rest
  holding still, being lit and shadowed by a scene light, a still ground being drawn
  once, and glossy surfaces alone mirroring the scene; `light`'s tests hold the settings;
  the engine's hold a ground drawn under a scene's items, none drawn by an environment
  light without one, and a studio floor reflecting a card standing on it.
