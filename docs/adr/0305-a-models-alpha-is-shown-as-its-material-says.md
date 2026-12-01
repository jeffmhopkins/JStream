<!-- @doc
id = "ADR-0305"
title = "A model shows alpha as its material says, and reads its textures as the file wraps them"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0305: A model shows alpha as its material says, and reads its textures as the file wraps them

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
An image source draws a PNG's transparency correctly: its picture is premultiplied on
upload, so filtering and mips mix only what shows. A 3D model did not always:

- A built-in shape (`plane`, `cube`, `sphere`, `cylinder`, `cone`) was always an opaque
  material ([ADR-0107](0107-3d-models.md) decision 1). A transparent picture on its
  texture slot showed black where it was clear, and the alpha of its `color` setting,
  which the setting takes, did nothing.
- The loader ignored a glTF texture's sampler, and every texture was read repeating. A
  texture the file clamps then took half a texel of its opposite edge at each border. On
  a picture with a transparent edge, that showed as a line of the other side's colour or
  as a faded border.
- A texture's mips weighed each texel's colour by its alpha, which is right only where
  alpha is coverage. An opaque material shows a texel's colour whatever its alpha, so a
  texture whose alpha is 0 somewhere, or holds something else, turned dark in its mips.
- A blended or masked material's transparent texels lend the edges they are filtered
  into their own hidden colour. Those that are exactly transparent take the colour that
  shows near them (#2006). One nearly transparent still lent its own.

A model's renderer reads straight colour from its textures, as glTF stores it, and a
blended material is drawn after the solid ones, far to near, and its depth is tested but
not written ([ADR-0263](0263-reflections-draw-models-in-one-shared-pass.md) decision 2).
Making every textured shape blended would move pictures that are opaque into that pass
in every saved scene. How to draw transparent models in general (premultiplied textures,
sorting within a model, order-independent transparency) is a study of its own, so this
ADR keeps to what the material already supports.

<a id="decision"></a>
## Decision
1. **A shape has a `transparency` setting.** `opaque` (the default, and what settings
   saved before it read as) draws it as before. `blend` shows the alpha of its colour and
   of its texture slots' pictures, partial alpha too, as a blended material. `cutout`
   makes it a masked material with a cutoff of a half, which sorts and casts shadows with
   the solid parts. The setting only picks the material's alpha mode: how a masked or
   blended material's edges are drawn is the renderer's, the same as for a file's. It is live, as the shape's
   other material settings are. A file's materials keep their own alpha mode.
2. **A texture is read with its sampler's wrap modes.** The loader reads glTF's
   `wrapS` and `wrapT` (clamp to the edge, mirrored repeat, else repeat) into each
   `TextureRef`, and the renderer binds each of a material's five textures with a
   sampler of those modes. A texture slot's picture on a material with a base-colour
   texture is read as that texture is; on one without (a shape), clamped, as its
   coordinates span the picture once. The filters stay the renderer's: linear, through
   every mip.
3. **Only coverage weighs a mip by alpha.** A blended or masked material's base colour
   builds its mips weighing each colour by its texel's alpha. Every other texture (an
   opaque material's base colour, emissive, metal and roughness, occlusion, normals)
   averages its texels alike, as they are drawn.
4. **A nearly transparent texel lends about what it shows.** Filling a coverage
   texture's transparent texels mixes the colour of one under alpha 16 (of 255) with the
   colour that shows near it, in proportion to its alpha. A texel at alpha 0 takes all of
   the latter, as before.
5. **One image is held once when it can be.** An image read in two roles (a base colour
   of an opaque and of a blended material) is built for each. When the two come out the
   same, the model keeps one. The texture count cap counts images, not roles.

<a id="consequences"></a>
## Consequences
- A transparent PNG, a browser page with a clear background or a keyed camera on a
  plane can show what is behind it, with `transparency` set to `blend` or `cutout`.
  Scenes saved before keep drawing their shapes opaque.
- A blended shape is drawn with the blended primitives. It writes no depth, autofocus
  sees through it, and two that cross may sort wrongly where their centres don't say
  which is nearer. Cutout avoids that, at the cost of a cut edge.
- A file's clamped and mirrored textures look as other glTF viewers show them. A
  material now binds five samplers where it bound two, from 18 the renderer makes once.
- Models whose opaque textures hold alpha 0 keep their colour at a distance.
- The textures of an image read in two roles still take twice the memory when they
  differ.
