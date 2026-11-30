<!-- @doc
id = "ADR-0264"
title = "The shared 3D pass is multisampled"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0264: The shared 3D pass is multisampled

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0263](0263-reflections-draw-models-in-one-shared-pass.md) draws the models of a 3D
scene that share it into the scene's colour and depth in one pass, reflecting models
included. Its decision 6 drew that pass with one sample per pixel, because the depth the
cards test is the scene's single-sample target, and it listed a multisampled scene target
under *Not decided here*.

That left the anti-aliasing switch of
[ADR-0242](0242-3d-models-are-drawn-multisampled.md) applying to the wrong models
(#1866):

- A scene with one model drew it at the switch's samples. Adding a second model moved
  both into the shared pass, and their edges became hard steps. The setting silently
  stopped applying.
- The cost of the setting was still paid by every model that kept a private layer, each
  with its own multisampled colour, depth and resolve. A profile showed "anti-aliasing
  costs X ms" while most of the picture was not anti-aliased.

A multisampled colour and depth for the shared pass, resolved once after its last step,
gives every sharing model the setting's edges for one set of targets and one resolve,
however many models there are.

R-DOC-009 lets an accepted record change only by a new one, so this record restates
ADR-0263 with decision 6 changed. Every other decision is ADR-0263's, word for word.

<a id="decision"></a>
## Decision
**Models in a 3D scene that can share it are drawn into the scene's colour and depth, in
one pass, not into a layer each, and only an item that is fully drawn with the `normal`
blend writes that depth. A model that reflects its scene shares the pass too, which
writes the scene's surface buffer as it shades, and a floor's mirror and a probe's face
draw their models the same way.**
[ADR-0263](0263-reflections-draw-models-in-one-shared-pass.md) is
superseded. There is still no scene or camera option.

1. **Who shares.** A model seen through the scene camera, with no item filters, no filters
   on its source, no depth of field (`blur_px` above 0, or a fixed aperture), and the
   `normal` or `additive` blend, and only when another model in that scene shares too.
   Whether it reflects its scene does not matter (decision 9). One model keeps its layer. The
   others keep the private layer and the composite test of
   [ADR-0256](0256-models-in-one-scene-share-a-depth.md), including its half-opacity
   limit: a fragment under half opacity is not in that layer's depth. A filter, a blur or
   a blend that reads the picture under the model needs an image of that model alone. A transition that composites the layer still draws it; the scene pass
   draws the shared geometry as well.
2. **Opaque, then transparent.** For an item at full opacity with the `normal` blend,
   every opaque or masked primitive is drawn first, depth tested and written (`Greater`
   on the reversed `Depth32Float`), whichever other materials that model has, and shaded
   where that depth is equal. A canopy does not stop the hull writing depth. Then every
   transparent primitive is drawn far to near by its centre, across models, depth tested
   and not written: the blended primitives of every item, and every primitive of an item
   under full opacity or with the `additive` blend. There is no alpha cutoff: a fragment
   at opacity 0.2 is tested at the rasterizer's depth.
3. **The item stays the item.** Opacity (colour by the whole value, alpha by at most 1),
   the blend (`additive` adds and keeps the coverage under it; `normal` is source-over)
   and the material drives are applied in that pass, per model.
4. **Order around them.** The sky and any item with no camera that sorts before the first
   camera item are drawn first, untested. The shared pass loads that colour and clears
   the depth. Cards and the private model layers follow, testing the same depth; a card
   does not write it. An item with no camera drawn after that is untested, so it stays
   on the screen. Flat cards in the scene use this depth, as they did.
5. **View depth.** After the cards' view depth is drawn, the scene depth is max-blended
   into it as `1 / w`. Opaque models are there without being drawn again. A transparent
   fragment wrote no scene depth, so fog does not see it, as a private layer's view depth
   ignores one under half opacity. A private layer's depth is still copied as before.
6. **Samples.** The shared pass draws at the samples
   [ADR-0242](0242-3d-models-are-drawn-multisampled.md) sets for models, the count a
   private layer draws with, and one while the GPU is short of time, as a private layer
   does. Above one sample:
   - The pass's steps draw into one multisampled colour, one multisampled depth and, when
     it writes the scene's surface buffer (decision 9), one multisampled buffer of three
     targets, all of the scene target's size. They are kept from step to step and
     resolved once, after the last.
   - A pass drawn over what its target already holds (a sky) first copies that picture
     into every sample of its colour. Where no model covers a sample, the resolve then
     averages the same picture back.
   - The colour's samples are averaged into the scene target. The surface buffer keeps
     the nearest sample of each texel, as a private layer's does (ADR-0242 decision 3).
   - The depth resolves into the single-sample scene depth that the cards test and that
     the view depth folds in (decision 5), each texel the **farthest** of its samples. A
     card behind a model's soft edge then still draws over that edge's texel, as it did
     with one sample, instead of leaving a seam of whatever the pass drew over between
     them. Inside a model every sample agrees, so the depth is the one a one-sample pass
     keeps.

   A floor's mirror is multisampled the same way. A probe's faces stay at one sample
   (ADR-0242 decision 4).
7. **Windowed layers.** [ADR-0251](0251-a-models-layer-holds-only-its-part-of-the-canvas.md)
   sizes a private layer to the model's box. A model alone keeps that window. The shared
   pass, used when two or more models share, draws into the scene target, which is the
   canvas, so the window does not apply to those models. Their texture slots
   ([ADR-0250](0250-a-model-shows-a-live-texture-on-each-part-it-names.md)) still apply
   in the shared pass.
8. **Program's layer.** A program scene drawn at the output's size composites straight to
   the output, as before, unless two or more of its models share. Then it is drawn into
   program's layer first, which the frame claims with the others and keeps between frames.
9. **The surface buffer.** When the scene's chain reads a surface buffer for its
   screen-space reflections, the shared pass writes the buffer's three targets beside its
   colour, cleared with its depth. Only the opaque shading writes them, as a private
   layer's shading writes its own: a model that reflects its scene (lit by it, its
   reflections not turned off) writes its surface where it is the nearest fragment of all
   the sharing models, and one that doesn't writes none there, as though the buffer were
   cleared at that texel. A transparent fragment writes nothing. A model whose surface
   the pass did not write (a faded or additive item of the pass, or a model with a layer
   of its own) goes into the buffer afterwards as before, merged or drawn again, and is
   kept only where it is nearer than what the buffer holds: the buffer's own `1 / w` is
   the depth it starts from. The reflections read the buffer as they did.
10. **Mirrors and probe faces.** A floor's mirror draws the models that share the scene
    pass in one shared pass of its own through the mirrored camera, cut at the floor,
    with their items' opacity and blend; a model that keeps its layer is mirrored into a
    layer as before. A probe's face draws every model the scene shows in one shared pass
    through the face's camera. In both, the cards are composited over the models after,
    tested against that pass's depth, and the whole draw stays in linear light, as the
    scene's own does. A model is placed there as its layer would be, whether or not the
    scene pass drew that layer. The compositor keeps the scene depth of the last two
    sizes it drew, so a frame that draws the canvas and a probe's face doesn't make one
    again for each.

A 2D scene is unchanged.

<a id="consequences"></a>
## Consequences
- **Easier:** a faint additive plume in front of a hull shows, and the part behind the
  hull is hidden, at opacity 0.2 as at 1. A faded or additive model never hides what is
  behind it. Two transparent models interleave by primitive. Opaque models occlude per
  pixel in either centre order. One depth clear serves every model that shares, instead
  of a layer and a depth each. Turning screen-space reflections on keeps the models in
  the pass: no layer, depth and three surface layers of the canvas's size for each
  reflecting model, no second shading of one for the buffer, and no merge of each into
  it. The switch changes the picture only where a reflection is found, not the models'
  edges. A floor mirrors a model that shares the scene pass, which it used to leave out,
  and neither a mirror nor a probe keeps a layer for each model. Models occlude one
  another per pixel in a mirror and in a capture.
- **Harder:** a faded model's own surfaces do not hide each other while it fades: its
  primitives are sorted by their centres, so a part of it behind another part can show
  through until it is fully drawn again. It is several submits (one frame uniform), grouped so a run
  of one model's transparent primitives is one submit. A model with filters, depth of
  field or a blend that reads under it is still a layer, and a
  fragment of that layer under half opacity is still far. Fog does not see a transparent
  fragment of a shared model. An item with no camera that used to sit between two models
  is drawn with the backdrop or after every shared model, not between their fragments. A
  card drawn after the models is drawn over their transparent fragments, wherever its
  centre sorts. While the GPU is short of time, a shared model is still drawn at the
  scene's resolution; the smaller layer
  [ADR-0197](0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md)
  describes is the private one. At a reflecting surface beside a model that hides it, the
  reflections' resolve no longer weighs in the hidden surface behind that model, which the
  buffer no longer holds: the found reflection there can be a little stronger along the
  hiding model's edge. A probe's models are one sample. A faded model that reflects is still shaded a second time for the
  buffer, and the buffer's depth is set from it in one full-screen pass first. A probe
  face draws every model in its shared pass, which knows only the `normal` and `additive`
  blends and no item filters: a model kept out of the scene pass for an item filter or
  another blend is captured without them, where its face layer used to be composited with
  both. The floor mirror keeps such a model as its own mirrored layer.
- **Multisampling (decision 6):** the anti-aliasing switch applies to every model the
  scene draws, shared or not, and adding or hiding a second model no longer changes how
  edges look. A scene of N sharing models pays for one multisampled colour and depth and
  one resolve, not N, and a profile of the switch measures what it shows. The pass costs
  its multisampled targets while models share (at 1080p and 4 samples, about 66 MB of
  colour and 33 MB of depth, and three times the colour again with screen-space
  reflections on), and one copy pass when it draws over a sky. Where a model's soft edge
  meets a card behind it, the card covers the edge's texel, so that edge is as stepped as
  it was with one sample.
- **Not decided here:** post-process and temporal anti-aliasing; a lighter multisampled
  format; sorting transparent fragments
  rather than primitives; interleaving cards with the transparent primitives; a faded
  model drawn opaque into a layer of its own and faded as one picture.
- **Follow-up:** none. The multisampled pass, its resolve and the tests land with this
  record.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
