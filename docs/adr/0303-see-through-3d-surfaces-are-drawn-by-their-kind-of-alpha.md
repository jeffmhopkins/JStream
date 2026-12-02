<!-- @doc
id = "ADR-0303"
title = "See-through 3D surfaces are drawn by their kind of alpha"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0303: See-through 3D surfaces are drawn by their kind of alpha

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A model's material is opaque, cutout (glTF `MASK`, kept where its alpha reaches a cutoff)
or blended (glTF `BLEND`). A shared scene pass
([ADR-0264](0264-the-shared-3d-pass-is-multisampled.md)) draws every opaque and cutout
primitive first, its depth in a prepass and its shading where that depth is equal. Then
it draws every transparent primitive far to near by its centre, depth tested and not
written: the blended primitives of every item, and every primitive of a faded or additive
item. The view depth keeps a blended fragment at half alpha or more
([ADR-0279](0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md)), and so does
a light's shadow map, which is drawn the same way.

That leaves five pictures wrong:

1. A cutout edge is cut per pixel, by the prepass's discard, so it is stepped and
   shimmers even when the pass draws 4 samples a pixel.
2. A faded model's primitives sort by their centres, so its far side can draw over its
   near side: a fading hull reads as an X-ray rather than one picture getting fainter
   (named as open in ADR-0264).
3. A double-sided blended surface draws its triangles in index order, so a closed glass
   shell can draw its far side over its near side.
4. A blended caster casts all of a shadow at half alpha or more and none below: a 30%
   tinted window casts nothing, a 60% one casts a full shadow.
5. Cards are all drawn after the shared pass, so a card behind glass draws over it
   (named as open in ADR-0264).

A trade study compared sorted blending, alpha to coverage, a plain alpha test, weighted
blended order-independent transparency, depth peeling, per-pixel fragment lists and
stochastic (hashed) transparency, for the picture they give, what each depth reader
sees, their cost on an integrated GPU (AMD 780M class, about 100 GB/s of memory it
shares with the CPU) and the code they need. Depth peeling and per-pixel lists cost
several times the opaque pass in memory traffic, and wgpu has no rasterizer-ordered views
for a bounded list. Weighted blended transparency blends strong layered colours to an
average, and needs the cards in it too. Hashed transparency is grainy without the
temporal pass, which most of the paths that draw models don't run. Sorting stays cheapest
and is exact for the common case of surfaces that don't cross, so this record keeps it
for blending and fixes the faults above where it can.

<a id="decision"></a>
## Decision
1. **Three kinds, as the material says.** A surface is drawn as its material's alpha mode
   says: opaque, cutout or blended. A built-in shape's transparency setting picks one of
   them, as a model file's material does. Nothing else changes how a surface is drawn.

2. **A cutout edge is soft and still writes depth.** A cutout primitive stays with the
   opaque ones. Its prepass turns its alpha into a coverage that rises from 0 to 1 over
   about one pixel around the cutoff, `saturate((alpha − cutoff) / fwidth(alpha) + 0.5)`,
   the plain cut where the alpha is flat across the pixel. When the pass draws more than
   one sample a pixel, that coverage is the samples the fragment covers (alpha to
   coverage). At one sample (the temporal pass, the anti-aliasing switch off, the GPU
   short of time, a probe's faces) a pixel is kept where its coverage is above a fixed
   per-pixel noise (interleaved gradient noise), which the temporal pass smooths where it
   runs. Only the prepass cuts: the shading after it draws where the prepass left the
   surface's depth. Depth, motion, the surface buffer and shadows see it as a solid
   surface. A cutout primitive drawn as transparent (its item faded or additive) and the
   depth draws keep the plain cut.

3. **Blending stays sorted, with two fixes.**
   - *A faded item is one picture.* An item under full opacity with the `normal` blend
     and an opaque or cutout material is drawn, in the shared pass's transparent phase,
     as one step sorted by its centre among the transparent primitives. The step is a
     render pass of its own over a copy of the scene depth: its opaque and cutout
     primitives' depth, then their shading where that depth is equal, faded by the
     item's opacity, then its own blended primitives, far to near. Only its nearest
     surface shows, and it writes no scene depth, as before. An additive item, and a
     faded item with only blended materials, is still sorted by primitive.
   - *Back faces first.* A double-sided material drawn blended (a blended material, or any
     material of a faded item's blended phase) draws each primitive twice: its back
     faces, then its front faces. A closed glass shell shows its far side behind its near
     side whatever order its triangles are in. An additive primitive draws once, since
     adding is the same in any order.

4. **A shadow map hashes a blended caster.** Drawn into a light's shadow map, a blended
   fragment is kept where its alpha is above the map texel's noise, instead of at half
   alpha or more. The map's filtered lookup
   ([ADR-0294](0294-a-shadow-reads-every-filtered-tap-of-its-disc.md)) then shades about
   that fraction of a receiver: a 30% window casts a light shadow. The shadow stays
   uncoloured. A view depth keeps ADR-0279's half-alpha rule, so fog, ambient occlusion,
   depth bloom, the floor reflection and depth of field see glass as they did.

5. **Cards are drawn between the transparent steps.** The cards after a scene's own
   shared pass (not a floor's mirror or a probe's face), those of the first run seen
   through the scene's camera that sorts, are sorted with
   the pass's transparent primitives and faded items by how far in front of the camera
   each is along its axis, a card by its origin as a run of cards sorts
   ([ADR-0094](0094-scene-cameras.md) decision 4), a primitive by its centre. A model's own
   layer that hides what is behind it (ADR-0256 decision 1) still goes first. The pass
   then draws its opaque steps and its sky, is resolved, and draws the rest in that
   order into the resolved target: each run of transparent steps at one sample,
   testing the resolved scene depth as the cards do, and each run of cards as before.
   Items after that run (another camera, a stinger's run, an item with no camera) are
   drawn after all of them. A card behind glass is under it; one in front is over it. A
   pass drawn for the temporal pass, whose steps carry its jitter, a pass under depth of
   field, and a pass with no card or no transparent step to sort, draw as before, the
   cards after the whole pass.

6. **What isn't used.** Depth peeling, per-pixel fragment lists, and hashed transparency
   for glass. Weighted blended order-independent transparency is left for a scene that
   shows sorting is not enough; it would be a render switch, off by default.

<a id="consequences"></a>
## Consequences
- **Easier:** a cut-out logo, leaves or a fence on a model have soft, steady edges at the
  default 4 samples at no cost, and are a solid surface to every depth reader and to
  shadows. A fading model fades as one picture. A closed glass shell layers its two
  sides. A tinted window casts a partial shadow. A card behind glass is seen through it.
- **Harder:** a faded item costs a render pass, a copy of the scene depth and a prepass
  of its own, for as long as it is faded (at 1080p, 8 MB copied at one sample and 33 MB
  at 4); the copy is kept while faded items draw and let go once none has for a while. A scene of N faded items has N more render passes than its opaque phases. A
  double-sided blended primitive is drawn twice. At one sample a cutout edge is dithered
  over one pixel, which shows without the temporal pass. A hashed shadow's edge is
  grainy where the filter's disc is small. Where cards are drawn between them, the
  transparent steps are drawn at one sample after the pass is resolved and smoothed, so
  neither the samples nor the post-process anti-aliasing (FXAA) reach them: a glass edge
  over an opaque one is stepped, a card between two runs of them costs a
  render pass and a submit of its own, and under the temporal pass or depth of field a
  card still draws over glass in front of it.
- **Unchanged:** the scene depth a card tests (a blended or faded fragment writes none),
  the view depth's half-alpha rule, the surface buffer (blended fragments write none) and
  the temporal pass's motion (only the prepass writes it). Crossing glass panes are still
  wrong where they cross.
- **Not decided here:** weighted blended transparency as a switch; drawing cards between
  the transparent steps under the temporal pass (it would need the steps drawn without
  its jitter) or depth of field.
- **Amends:** ADR-0264 decision 2 (how cutout and faded items are drawn in the shared
  pass) and decision 4 (cards no longer all follow the pass), and ADR-0151 decision 3 with ADR-0279 decision 1 (how a shadow map keeps a
  blended caster). Their other decisions stand.
