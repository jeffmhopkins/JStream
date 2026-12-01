<!-- @doc
id = "ADR-0295"
title = "A lone shadowed sun draws a second, sharper map near the camera"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0295: A lone shadowed sun draws a second, sharper map near the camera

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A directional light's shadow map is one 2048-texel view along its aim, fitted to the
sphere around every caster in the scene
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 3). Over a large model seen
from inside, such as a room a few thousand scene pixels across, one map texel
is several scene pixels, and close up it spans several screen pixels. The shadows of
small casters, such as switches, bezels and ledges on a panel, then fall as coarse,
stepped patches over flat surfaces, softened by the filter into blotches, and they move
whenever the light's direction does.

Measured on the scene that showed it: turning shadows off removed the blotches, a hard
shadow (`shadow_softness` 0) showed the map's texels as stair-steps, and reading every
filtered tap of the disc ([ADR-0294](0294-a-shadow-reads-every-filtered-tap-of-its-disc.md))
left them as they were. The map is too coarse where the camera looks.

A scene has two map slots (`MAX_SHADOW_MAPS`), and a scene with one shadowed light, the
usual case of a sun, leaves one unused.

<a id="decision"></a>
## Decision
1. **A scene whose only shadowed light is directional draws it two maps.** The second is
   its map of the whole scene, as before. The first, the **near map**, covers the sphere
   around the camera's view from its eye to a depth of a quarter of the casters' radius,
   seen from the whole map's own eye through a narrower view. The two maps then cast each
   shadow from the same point, so they put it in the same place and only its sharpness
   changes where one hands over to the other. A scene with two shadowed lights, or a spot
   light, keeps one map each.
2. **It is drawn only where it is sharper**: not when that sphere is more than 0.6 of the
   casters' radius, or misses them.
3. **It stays put while the camera barely moves.** Its middle turns across the light in
   whole map texels, and its distance from the eye moves in quarters of its radius,
   so a small move of the camera keeps the same view, and the map is kept as any map is
   when nothing that casts into it has changed. A larger move moves its texels by whole
   texels.
4. **Its shadows are as soft in the scene as the whole map's.** Its disc is widened by
   how many of its texels make one of the whole map's, up to the 12 texels a disc reads.
5. **A fragment reads the first of its light's maps that holds its whole disc**: the near
   map near the camera, the whole map elsewhere, and the whole map's answer, lit outside
   it, where neither does. Volumetric fog's march reads the near map where it holds the
   point.

<a id="consequences"></a>
## Consequences
- Close up inside a large lit model, a sun's shadows are several times sharper (about 4×
  to 5× finer texels for a model 5000 scene pixels across), and small casters' shadows
  keep their shape.
- Past the near map's sphere the whole map takes over, so a shadow's edge is sharper
  near the camera than far from it. The two are equally soft in the scene, so the seam
  shows only as detail.
- A scene with one shadowed directional light holds a second 2048² map (8 MB), and while
  the camera moves the near map is drawn again each frame its view changes: one more
  depth draw of the scene's casters. A still camera draws it once.
- `near_light_camera`'s tests hold the near map to being much sharper, to keeping its
  view for a sub-texel camera move, and to being left out where it would not help.
