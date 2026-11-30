<!-- @doc
id = "ADR-0290"
title = "A lone model shares where its own layer would fill the canvas"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0290: A lone model shares where its own layer would fill the canvas

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0264](0264-the-shared-3d-pass-is-multisampled.md) decision 1 lets a scene's models
share its pass only when two or more can. A model alone keeps a layer of its own, so that
the layer can hold only the part of the canvas the model covers
([ADR-0251](0251-a-models-layer-holds-only-its-part-of-the-canvas.md)).

#1867 asked whether a lone model should share too. That would leave one way of drawing
models instead of two. Measured on a Radeon 780M at 1920x1080 with one model and no floor
(`cargo xtask perf3d --lone`), GPU ms per frame, own layer → shared:

| State | Swaying | Still |
|---|---|---|
| no extras, 1 sample | 1.9 → 1.8 | 1.7 → 1.8 |
| no extras, 4x | 2.2 → 3.5 | 1.6 → 3.6 |
| no extras, 8x | 2.9 → 6.5 | 1.5 → 6.5 |
| shadows, floor reflection, probe and SSR, 4x | 13.1 → 9.8 | 10.4 → 6.2 |

- **Without extras**, the windowed layer is much cheaper. The shared pass multisamples
  the whole scene's size, and at 8x it holds about 200 MB more.
- **With the extras on**, the model's own draw cost 5.8 to 6.5 ms and the shared pass
  2.5 ms more than before. The model reflects its scene, and its scene's chain reads the
  surface buffer, so its layer drew its surface with it
  ([ADR-0170](0170-generic-reflections-and-3d-rendering-switches.md) decision 4). A layer that draws a surface
  can't be windowed (ADR-0251). So it held the whole canvas, multisampled, before being
  composited over the scene.

Depth of field does the same: a model's focus passes need the whole canvas, so its layer
isn't windowed either, while [ADR-0287](0287-depth-of-field-blurs-a-scenes-shared-models-once.md)
blurs a shared pass's models once.

<a id="decision"></a>
## Decision
1. **A model alone in its scene shares its pass where its own layer would hold the whole
   canvas anyway.** That is when it writes the scene's surface buffer (lit by the scene,
   its `reflections` on, and the scene's chain reads the buffer), or the scene's camera
   has depth of field. Everything else in ADR-0264 decision 1 is unchanged: a filter, a
   reading blend or a track still keeps a private layer, and two or more models still
   share.
2. **Otherwise it keeps its windowed layer**, and that layer stays the cheap case: it
   is smaller than the canvas, multisampled only over the model, and kept while
   nothing changes ([ADR-0246](0246-a-models-layer-is-drawn-again-only-when-its-draw-has-changed.md)).
3. The rule is worked out with the scene's models
   (`SceneModels::shares`). A model's window, which depends on the frame's pose, is not
   part of it, so a model doesn't switch between the two ways from frame to frame as it
   moves.

<a id="consequences"></a>
## Consequences
- **Easier:** a lone reflecting model, or one under depth of field, costs 3 to 4 ms less
  GPU time at 1080p on the 780M with the extras on. It also holds 250 to 480 MB less,
  and it looks as it would beside a second model.
- **Harder:** two ways of drawing a lone model remain. The switch between them now
  happens when reflections or depth of field are turned on, as well as when a second
  model is added. A lone model with a filter that reflects still draws its surface with
  its own layer (`a_metal_floor_reflects_a_card_on_screen` keeps that path covered).
- Not decided here: drawing a filtered model's layer against the shared scene depth
  (#1867 part 3).
