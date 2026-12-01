<!-- @doc
id = "ADR-0294"
title = "A shadow reads every filtered tap of its disc"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0294: A shadow reads every filtered tap of its disc

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A model lit by a shadowed light finds how much of the light reaches each fragment by
comparing its shadow map over a disc whose size `shadow_softness` sets
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 3): 12 samples, the disc turned
per pixel. [ADR-0192](0192-cheaper-sampling-in-3d-scenes.md) decision 1 made that cheaper
by reading the disc's middle and four points of its rim first, and taking their answer
where all five agreed. Each sample read the one map texel under it.

A directional light's map covers every caster in the scene, so on a large model one map
texel spans several screen pixels close up. Two things then show on flat surfaces near
small casters, such as switches and bezels on a console:

- **The shortcut misses small shadows.** A shadow narrower than the disc can lie between
  the middle and the rim. Where it does, the five agree on "lit" and the pixel is fully
  lit, while its neighbour, whose turned rim touches the shadow, reads all 12 and is
  darkened. A soft shadow beside a thin caster became a scatter of fully lit and darkened
  pixels, which read as blotches and changed as the camera moved, since the disc's turn
  follows the screen pixel. Measured in the cockpit scene that showed it, turning shadows
  off removed the blotches and the light's softness changed them; no other rendering
  switch did.
- **A texel is a step.** Each sample was lit or not, so a hard shadow's edge was a
  staircase of map texels, and a sample crossing a texel edge flipped its answer.

<a id="decision"></a>
## Decision
This replaces ADR-0192 decision 1 and how ADR-0151 decision 3 reads a sample. The rest of
both stands.

1. **Every one of the 12 samples is read**, at every pixel a shadowed light reaches. There
   is no first pass of five.
2. **Each sample is filtered**: the four map texels around it are each compared with the
   fragment's depth, and the four answers blended by where the sample lies between their
   centres. A shadow's edge is a ramp across one texel, and a sample moving across the map
   changes its answer smoothly. Outside the map a texel is lit, as before.
3. The disc's size, its 12-sample spiral, its turn per pixel and the comparison's bias are
   unchanged.

<a id="consequences"></a>
## Consequences
- A shadow narrower than its disc darkens every pixel whose disc it crosses, and a hard
  shadow's edge is smooth across a texel. What is left of the disc's per-pixel turn is
  fine grain at a soft shadow's edge, not patches.
- A shadowed fragment reads 48 texels of its map, where it read 5 away from a shadow's
  edge and 17 at one. The texels are near one another, so most come from the cache, and
  the cost falls only on fragments a shadowed light reaches. It was not measured on a
  discrete or integrated GPU here.
- `golden_model_a_thin_soft_shadow_darkens_every_pixel_its_disc_crosses` holds a soft
  shadow beside a thin bar to darkening every pixel of its band.
