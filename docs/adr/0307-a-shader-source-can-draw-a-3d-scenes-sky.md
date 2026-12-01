<!-- @doc
id = "ADR-0307"
title = "A shader source can draw a 3D scene's sky, as the panorama an environment light reads"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0307: A shader source can draw a 3D scene's sky, as the panorama an environment light reads

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A 3D scene's sky is its environment light's backdrop ([ADR-0167](0167-a-sky-backdrop-for-3d-scenes.md)):
each canvas pixel shows the sky along its ray from the camera, so the sky turns as the
camera looks around and never moves as it travels. The engine draws two kinds of sky: a
gradient with its own stars, nebulae, galaxy band and warp, or a source's picture read as
an equirectangular panorama (the light's `image`), which also lights and reflects on the
scene's models ([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 9).

People want skies that move: drifting cloud, rain, a storm with lightning, a sunset. A
shader source ([ADR-0093](0093-shader-sources-from-effect-packs.md),
[ADR-0135](0135-a-shader-source-from-add-source.md)) is the place for a look someone
writes, shares and changes, but nothing tells its author how the backdrop reads a
panorama, so a shader drawn for a sky has to work out the projection, and get its
direction right, by itself.

The options:
- **Rewrite the built-in starfield and warp as shader sources.** They would lose what
  makes them cheap and smooth: the nebulae and band baked once per seed
  ([ADR-0174](0174-a-sky-backdrops-nebulae-and-galaxy-band-are-baked-once-per-seed.md)),
  a still camera's sky kept rather than drawn again, one sky shared by a scene's views
  ([ADR-0238](0238-a-scenes-views-share-one-sky.md)), and the warp's travel integrated in
  `f64` as its speed ramps ([ADR-0186](0186-the-sky-eases-out-of-warp-toward-rest.md),
  [ADR-0187](0187-a-warp-can-travel-straight-ahead.md)), which a shader seeing only the
  clock and its settings can't do without its streaks jumping. Existing scenes would change.
- **Draw a sky shader per canvas pixel through the camera.** The sharpest result, but a
  source is drawn once a frame for everything that shows it, apart from any camera; the
  backdrop would have to compile each sky shader into its own pipeline with the source's
  settings, and the light would still need a panorama of it to light models.
- **Have the shader draw the panorama the light already reads.** The light's `image`
  already takes any live source as its sky and its lighting. The author only needs each
  panorama pixel's direction.

<a id="decision"></a>
## Decision
1. **The shader-source prelude has sky helpers.** `sky_dir(uv)` gives the unit direction
   the panorama pixel at `uv` shows, and `sky_uv(dir)` is its inverse (a zero direction is
   straight ahead). They are exactly how the backdrop and a model's reflections read a
   panorama: its centre straight ahead (-z), its top straight up, three quarters across
   to the right (+x). A direction has y up, unlike a 3D scene's own coordinates, so a
   shader's sky is above `dir.y > 0` as its author expects.
2. **A sky shader is an ordinary shader source.** It is sized 2:1 (`// @size 2048x1024`,
   or larger for finer detail), draws what `sky_dir(in.uv)` looks toward, and becomes a
   scene's sky by being picked as an environment light's Image with Backdrop on. Nothing
   in the light, the backdrop or the protocol changes. Its settings are the source's, so
   value bindings, channels and MIDI drive them as any setting
   ([ADR-0178](0178-value-bindings-drive-any-number.md)).
3. **The built-in sky stays as it is and stays the default.** Its gradient, stars,
   nebulae, band and warp are not rewritten as shaders, and a scene that doesn't pick a
   sky shader draws exactly as before. The two combine: the light's own stars, nebulae,
   warp and pinned pictures draw over a shader's panorama, so a shader can give a sky its
   cloud and colour while the engine draws sharp stars and the warp.
4. **JStream ships sky shaders** (night sky, cloudy, rainy, sunset and storm) as
   built-in entries of the shader library under a Sky category, written as above, each
   with settings for its sun or moon, cloud, rain and colours.

<a id="consequences"></a>
## Consequences
- A sky shader turns with the camera, lights and reflects on models, and changes the
  scene's light as it moves: a storm's lightning lights the set.
- Its detail is the panorama's: a 2048 by 1024 panorama has about a sixth of a degree a
  texel, coarser than a 1080-line canvas's pixel at a 60 degree view, so fine points such
  as stars read soft. The built-in stars draw per canvas pixel and stay sharp; a sky
  shader can leave its stars to them. The whole panorama is drawn every frame, seen or
  not, at about the cost of a full-canvas shader of the same pixel count.
- Rain and lightning drawn in the sky are infinitely far away: they read as weather in
  the distance, not as drops passing the camera.
- A shader that defines its own `sky_dir` or `sky_uv` no longer compiles; a shader made
  before the helpers can rename its function.
- A sky drawn per canvas pixel through the camera stays open: if a panorama's detail
  proves too coarse, a later ADR can run a shader's sky function in the backdrop's own
  pass, with these helpers' convention.
