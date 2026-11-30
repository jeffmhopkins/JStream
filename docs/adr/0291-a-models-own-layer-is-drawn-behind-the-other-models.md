<!-- @doc
id = "ADR-0291"
title = "A model's own layer is drawn behind its scene's other models"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0291: A model's own layer is drawn behind its scene's other models

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A model with item filters, filters on its source, or a blend that reads the picture under
it needs an image of that model alone, so it keeps a layer of its own
([ADR-0264](0264-the-shared-3d-pass-is-multisampled.md) decision 1, as
[ADR-0287](0287-depth-of-field-blurs-a-scenes-shared-models-once.md) left it). Such a layer
still met the scene's other models through
[ADR-0256](0256-models-in-one-scene-share-a-depth.md)'s composite test: the layer's colour
was placed with the depth of its view-depth image at each texel, tested against the scene
depth, and written where it occluded. That test is the last part of ADR-0256 still in use,
and it has these limits (#1867 part 3):

- **Half opacity.** The view depth holds a fragment only where it is at least half
  opaque. A fainter fragment was far, so any model behind it hid it: a faint blended plume
  in front of a hull disappeared.
- **Texels, not samples.** The test ran on the composite's texels with one depth per
  layer texel, so an occluding edge was a hard step even where the layer was multisampled
  ([ADR-0242](0242-3d-models-are-drawn-multisampled.md)), and a step of the layer's own
  texels where the governor drew it with fewer pixels
  ([ADR-0197](0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md)).
- **Its own pipelines.** The composite kept a second set of blend pipelines for model
  layers (`share_test`, `share_write`) and a shader path that turned a texel into a depth.

The issue proposed drawing such a layer against the shared scene depth instead. Four things
make that harder than it reads:

1. A model's layer is drawn in the chain phase, before its scene's pass draws the shared
   models into the scene depth, so that depth doesn't exist yet when the layer is drawn.
2. A layer often holds only the part of the canvas its model covers
   ([ADR-0251](0251-a-models-layer-holds-only-its-part-of-the-canvas.md)), and may hold it
   with fewer pixels, while the scene depth is the canvas at one sample.
3. The layer may be multisampled when the scene depth is not.
4. A filter that spreads the model (a blur, a glow) runs on the layer after it is drawn,
   so a draw-time test can't decide where the spread colour goes.

<a id="decision"></a>
## Decision
**A model drawn into a layer of its own, seen through its 3D scene's camera, is drawn
behind the opaque depth of that scene's other models, per sample, at its layer's size,
part and pixels. Its layer then holds only what is in front of them, and is placed
without a depth test.** There is no new option.

1. **What it goes behind.** Each other model of the scene's pass that writes the scene
   depth where it is drawn: a model the shared pass draws, at full opacity with the
   `normal` blend (ADR-0264 decision 2), and a model with a layer of its own that occludes,
   with the `normal` blend at half opacity or more (ADR-0256 decision 2). Only their opaque
   and masked primitives count, placed and posed as the pass places them this frame. One
   whose box on the layer misses the model's box, or that is wholly farther than the
   model, can't hide any of it and is left out; with none left, the layer is drawn and
   kept as before. A model a transition's track draws is seen through the track's camera and is not drawn
   behind anything; nor is any model in a 2D scene. A model alone in its scene has nothing
   to go behind and is drawn as before.
2. **How.** Their view depth (`1 / w`) is drawn, in one pass and one submit, into a
   depth layer the compositor keeps,
   of the model's layer's size, through the whole canvas's camera cut to the layer's part
   of the canvas, as the layer itself is (ADR-0251 decision 2). Before the model is drawn,
   that depth is written into every sample of the model's own depth buffer over the
   model's box, instead of clearing it, so a fragment of the model they hide fails the pass's nearer-wins test,
   whatever its alpha. The model's view depth is then read from its depth as before,
   leaving out every sample still at what was written there: it holds the model, not
   the others.
   This answers the four problems: the other models' depth is drawn in the chain phase,
   not taken from the scene pass (1); it is drawn at the layer's part and pixels (2); it
   is written into each of the layer's samples (3); and the filters still run on the
   layer, which now holds only what shows (4).
3. **Placed untested.** In the composite, a model's layer seen through the camera is
   drawn with no depth test. It then writes its view depth into the scene depth where it
   occludes, `normal`, at half opacity or more, as it wrote before, so a card drawn after
   it is still hidden behind it ([ADR-0107](0107-3d-models.md) decision 7). Occluding layers are still drawn
   first in their depth run (ADR-0256 decision 1), so the cards of the run are tested
   against them. The composite's `share_test` and `share_write` pipelines and their
   shader path are removed.
4. **Kept layers.** A layer drawn behind other models that can hide it is drawn again
   every frame: what hides it moves with them, which [ADR-0246](0246-a-models-layer-is-drawn-again-only-when-its-draw-has-changed.md)'s comparison of the draw doesn't see.
5. **Spreading filters.** A filter that spreads the model's colour spreads what is in
   front of the other models, and the spread colour is placed untested, so a glow can
   reach over the edge of a nearer surface, as a lens's bloom would. Under ADR-0256 the
   spread colour had no depth and was hidden wherever anything was nearer. A layer's
   own depth, which cards test, is still the model's sharp depth from before its filters.

This amends ADR-0264 decision 1 where it says that the models that keep a private layer
keep ADR-0256's composite test and its half-opacity limit: they keep the private layer,
and are drawn behind the other models instead.

<a id="consequences"></a>
## Consequences
- **Easier:** a faint fragment of a filtered or backdrop-blended model shows in front of
  another model, at any alpha, and is hidden behind one, per sample, with the edge the
  layer's own anti-aliasing gives it. Two such models hide each other per sample too,
  each drawn behind the other's depth, whatever order their layers are placed in.
- **Harder:** each model with a layer of its own, in a scene with other models that write
  depth and can hide it, draws those models' opaque primitives once more (one depth-only
  pass at its layer's size and part), and is no longer kept from frame to frame. A
  filtered model's layer holds the whole canvas (ADR-0251 decision 3), so drawing every
  other model of the scene, one submit each, cost about 4 ms of GPU and 8 ms of CPU a
  frame on a 780M with 6 such layers among 24 models. Leaving out the models whose box
  misses the model's or that are wholly behind it, drawing the rest in one pass, and
  seeding only the model's box keeps the cost to the models actually over it. The depth it
  goes behind is a depth layer's half float, so where two models meet, the line between
  them is as exact as that depth, as it was under ADR-0256. A depth-only draw takes both
  faces of every triangle, so the back face of a one-sided surface hides what is behind it
  there. A card still doesn't write depth, so a model's layer placed after a card in front
  of it (by the card's centre, the run's order) still covers it, as before.
- **Not decided here:** drawing the model behind the cards too, and making the
  layer's own depth image unnecessary. Cards drawn after a model's layer still test the
  depth it writes, so `Item::depth`, the depth-layer writer, `GpuKey::ModelDepth` and
  `record_view_depth` stay.
- **Follow-up:** none. The draw behind the other models, the composite without the test,
  the engine's choice of which models a layer goes behind, and the tests land with this
  record.
