<!-- @doc
id = "ADR-0312"
title = "A glossy ground mirrors the scene's items"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0312: A glossy ground mirrors the scene's items

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0308](0308-a-3d-scenes-environment-can-lay-a-ground.md) lets a 3D scene's
environment light lay a procedural ground. Water, the studio floor and the grid's floor
are glossy, but they reflect only the sky and the scene's lights: an item standing on
them shows no reflection, so they read as a picture of a floor rather than one the scene
stands on. ADR-0308's consequences left mirroring the items for later. The maintainer
asked for it in the same release.

What exists to build on: `floor_reflection`
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 4) already draws a scene
through its camera mirrored in a level plane, with its models cut at the plane and lit
as they are but unshadowed and its cards' cameras mirrored, into a canvas-sized picture
whose pixel `(2 cx - x, y)` holds what the plane at `(x, y)` reflects.

The forces:
- A scene without a mirroring ground draws exactly as before, and a ground that doesn't
  mirror costs what it did.
- Drawing the scene a second time is the cost of any planar mirror. It should be paid
  once a frame however many things read the mirror, and be possible to turn off.
- No protocol field: it is one more setting `kind.describe` lists.

It is agent tier ([R-GOV-005](../RULES.md#R-GOV-005)): it was asked for, and it changes
no licence, security or privacy posture, compatibility promise or spending. It amends
ADR-0308, whose decisions all still hold.

<a id="decision"></a>
## Decision
**1. The setting.** The environment light gains `ground_reflection`, how strongly a glossy
ground mirrors the scene's items, 0 to 1, default 1. Settings saved without it read as
1. At 0 the ground mirrors only the sky, as under ADR-0308.

**2. Which grounds mirror.** Water, the studio floor and the grid's floor. Grass, sand,
rock and snow are matte and mirror nothing, whatever the setting.

**3. The mirror is `floor_reflection`'s.** Before a mirroring ground is drawn, its scene's
pass is drawn through its camera mirrored in the ground's plane, as the engine draws it
for `floor_reflection`, into the same picture. A `floor_reflection` mirroring in the same
plane in the same frame reads that picture rather than drawing it again.

**4. How the ground reads it.** Each ground pixel reads the mirrored picture at its mirror
pixel, moved by how its relief turns the reflected ray (as far as about half a pattern's
height would move it) and spread over a disc as wide as its roughness blurs it, both less
with distance. Where an item shows there, it covers the sky the ground would reflect,
through the same Fresnel weight, at `ground_reflection`'s strength.

**5. It is drawn each frame.** The mirror is drawn each frame the scene is, so a
mirroring ground is drawn each frame too, as water is (ADR-0308 decision 6).

<a id="consequences"></a>
## Consequences
- Water, a studio floor and a grid show the items standing on them, rippled and blurred
  as their surfaces are, and meet the sky's reflection with no seam.
- A mirroring ground costs a second drawing of its scene each frame, plus that picture's
  view depth, which `floor_reflection` reads and the ground doesn't. It is shared with a
  `floor_reflection` in the same plane, and `ground_reflection` at 0 removes it.
- The mirror is planar. A ripple moves a reflection only as far as a pattern's height
  would, not as a truly bent ray would.
- The ground is drawn before the scene's pass, so a card that shows a nested scene is
  mirrored with the picture that scene had then.
- `ground.rs`'s goldens hold that only the glossy surfaces mirror, that a strength of 0
  mirrors nothing, and that a new mirrored picture draws the ground again; the engine's
  test holds a studio floor reflecting a card that stands on it; `light`'s test holds
  the setting.
