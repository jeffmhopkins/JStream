<!-- @doc
id = "ADR-0263"
title = "Reflections draw a scene's models in one shared pass"
kind = "adr"
status = "superseded"
tier = "agent"
superseded_by = "docs/adr/0264-the-shared-3d-pass-is-multisampled.md"
-->

# ADR-0263: Reflections draw a scene's models in one shared pass

<!-- @generated begin adr-status -->
> **Superseded** by [ADR-0264: The shared 3D pass is multisampled](0264-the-shared-3d-pass-is-multisampled.md). This decision no longer applies.
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0259](0259-faded-and-additive-models-in-the-shared-pass-are-transparent.md) draws the
models of a 3D scene that can share it into the scene's colour and depth in one pass. Its
decision 1 kept out a model that reflects its scene whenever the scene's chain reads a
surface buffer for its screen-space reflections
([ADR-0170](0170-generic-reflections-and-3d-rendering-switches.md) decision 4), because
the shared pass wrote no surface. Turning screen-space reflections on therefore moved
every reflecting model back to a private multisampled layer, with its own depth, its own
view depth and three surface layers of the canvas's size, and merged each of those into
the scene's buffer. On a busy scene that was the most expensive single 3D extra, in time
and in memory, and it changed how the models' edges looked when the switch was turned.

The private layer already draws its surface in the same pass as its colour, as extra
targets that only the opaque shading writes. The shared pass can do the same.

The other two reflections drew each model on its own too. A floor's mirror
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 4) drew every model into a
mirrored layer of the canvas's size, multisampled, and composited those layers with the
cards by their centres; a model that shared the scene pass has no layer of its own to be
matched with, so the mirror left it out altogether. A reflection probe's face
([ADR-0170](0170-generic-reflections-and-3d-rendering-switches.md) decision 3) drew every
model into a layer of the face's size and composited those by their centres, so one
model never hid part of another inside a capture.

R-DOC-009 lets an accepted record change only by a new one, so this record restates
ADR-0259 with decision 1 changed and decisions 9 and 10 added.

<a id="decision"></a>
## Decision
**Models in a 3D scene that can share it are drawn into the scene's colour and depth, in
one pass, not into a layer each, and only an item that is fully drawn with the `normal`
blend writes that depth. A model that reflects its scene shares the pass too, which
writes the scene's surface buffer as it shades, and a floor's mirror and a probe's face
draw their models the same way.**
[ADR-0259](0259-faded-and-additive-models-in-the-shared-pass-are-transparent.md) is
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
6. **Samples.** The shared pass draws one sample per pixel, because the depth the cards
   test is the scene's single-sample target. A private layer stays at the samples
   [ADR-0242](0242-3d-models-are-drawn-multisampled.md) set. A slanted edge in the shared
   pass is a hard step.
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
  through until it is fully drawn again. The shared pass is one sample, so a slanted edge
  is harsher than a 4x layer, now with reflections on as well. It is several submits (one frame uniform), grouped so a run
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
  hiding model's edge. A mirror's and a probe's models are one sample, where a mirrored
  model's layer was multisampled. A faded model that reflects is still shaded a second time for the
  buffer, and the buffer's depth is set from it in one full-screen pass first. A probe
face draws every model in its shared pass, which knows only the `normal` and `additive`
blends and no item filters: a model kept out of the scene pass for an item filter or
another blend is captured without them, where its face layer used to be composited with
both. The floor mirror keeps such a model as its own mirrored layer.
- **Not decided here:** a multisampled scene target whose colour and depth resolve into
  the single-sample ones the cards and the filters read; sorting transparent fragments
  rather than primitives; interleaving cards with the transparent primitives; a faded
  model drawn opaque into a layer of its own and faded as one picture.
- **Follow-up:** none. The pass, the buffer it writes, and the tests land with this
  record.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
