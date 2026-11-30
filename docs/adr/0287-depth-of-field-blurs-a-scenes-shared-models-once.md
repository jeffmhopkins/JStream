<!-- @doc
id = "ADR-0287"
title = "Depth of field blurs a scene's shared models once"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0287: Depth of field blurs a scene's shared models once

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0165](0165-depth-of-field-on-models.md) blurs a model by its own depth as its layer is
drawn: the model and its view depth go into layers of their own, and six fullscreen
passes fill the item's layer from them
([ADR-0193](0193-depth-of-field-on-models-gathers-at-half-size.md)).
[ADR-0264](0264-the-shared-3d-pass-is-multisampled.md) decision 1 (as
[ADR-0263](0263-reflections-draw-models-in-one-shared-pass.md) stated it) keeps every model
off the shared scene pass while the camera has depth of field (`blur_px` above 0, or a
fixed aperture), because those passes need an image of the model alone.

So turning depth of field on changed how the whole scene is drawn, not only what is
blurred (#1867):

- every model went back to a private layer, depth image and multisampled targets,
- N models ran the six passes N times,
- models hid each other through [ADR-0256](0256-models-in-one-scene-share-a-depth.md)'s
  composite test again, with its half-opacity limit and whole-model order, and
- one model's blur couldn't spread over a neighbouring model, since each was blurred
  alone.

The focus passes don't need one model. They need a premultiplied picture with empty
texels where nothing is drawn, which they treat as infinitely far, and a view depth of
the same size. The shared pass can supply both for all its models at once.

<a id="decision"></a>
## Decision
1. **Depth of field no longer stops a scene's models sharing.** Who shares is as ADR-0264
   decision 1 says, without the camera condition: a 3D scene's camera lets its models
   share whether or not it has depth of field. Item filters, source filters, a blend
   that reads the picture under the model, a track that draws the model, and a model
   alone in its scene still keep a private layer, and a private layer still blurs as
   ADR-0165 says.
2. **The shared models are blurred once.** When the scene's camera has depth of field,
   the shared pass draws its models into a transparent layer the compositor keeps,
   instead of over the sky and the items drawn before the first camera item. The scene
   depth it writes is what the cards test, as before.
   - A view depth of that layer's size is made from the scene depth (`1 / w`). Each
     model's blended primitives are drawn into it, and each faded or additive model
     whole, at half alpha and half opacity or more. That is how a scene's view depth is
     made ([ADR-0279](0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md)).
   - ADR-0165's passes blur that layer by that depth into a second kept layer.
   - That layer is placed flat over the scene layer, under the items seen through the
     camera, which are then drawn testing the scene depth.
3. **What stays sharp** is as ADR-0165 decision 4 says: the scene depth the cards test,
   the scene's view depth that its filters read, the shadow maps and the surface buffer.
4. **Temporal anti-aliasing.** A pass drawn into a transparent layer isn't drawn over its
   sky, so the temporal pass ([ADR-0266](0266-temporal-anti-aliasing-of-the-shared-3d-pass.md))
   doesn't run over it, and it is multisampled at the models' samples instead, as
   [ADR-0284](0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)
   decision 2 does for what the temporal pass leaves.

<a id="consequences"></a>
## Consequences
- **Easier:** N shared models under depth of field cost the six passes once, not N
  times, with no private layer, depth image or multisampled targets for each. A blur
  spreads over a neighbouring model as a lens's would, and models interleave per pixel
  as they do without depth of field. Turning depth of field on no longer switches the
  scene to another way of drawing it.
- **Harder:** the shared pass under depth of field takes two kept layers and a view
  depth of the scene's size. The sky and the items before the first camera item are not
  blurred, as they weren't before. The temporal pass doesn't smooth a scene with depth
  of field, which is multisampled instead.
- Not decided here: a model alone in its scene, and a model with a filter or a
  reading blend, keep their private layers (#1867's other two parts).
