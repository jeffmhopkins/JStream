<!-- @doc
id = "ADR-0265"
title = "Post-process anti-aliasing of 3D models"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0265: Post-process anti-aliasing of 3D models

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0242](0242-3d-models-are-drawn-multisampled.md) smooths a 3D model's edges by
multisampling, and [ADR-0264](0264-the-shared-3d-pass-is-multisampled.md) draws the shared
scene pass at the same samples. On a GPU that shares its memory with the CPU, 8 samples
cost several milliseconds a frame at 1080p, almost all of it memory traffic: every sample
of the colour and the depth is written and read again by the resolve.

ADR-0242 weighed a post-process pass (FXAA or SMAA) and set it aside as the *only*
smoothing, for two reasons: a model's own layer is transparent around it, so a silhouette's
edge is in the alpha, and a strip thinner than a pixel is already broken into dashes in a
one-sample picture. Both still hold for a pass alone. Neither stops a pass from adding to
fewer samples: a cheap pass over 2 or 4 samples looks close to 8 for a fraction of the
memory traffic, and since ADR-0264 most models are drawn over the scene's opaque sky, not
into a transparent layer.

<a id="decision"></a>
## Decision
1. **A rendering switch.** The rendering switches
   ([ADR-0170](0170-generic-reflections-and-3d-rendering-switches.md) decision 1) gain
   `model_post_antialiasing`: the pass 3D models are smoothed with after they are drawn,
   `off` (the default, what a file or client that leaves it out reads as) or `fxaa`. It is
   independent of `model_antialiasing`: either, both or neither. The protocol's minor
   version rises. A value the server doesn't know parses as `unknown`, so a later pass
   doesn't break an older client's `studio.get`, and `studio.set_rendering` refuses it.
2. **Where it runs.** Over the models' picture, before anything else is drawn over it:
   - the shared scene pass, once its models are drawn (and resolved, when multisampled:
     the colour resolves into the pass's scratch target, which the pass reads into the
     scene target, so no extra copy), before the cards are composited over it;
   - a model's own layer, once it is drawn, before its filters run.

   So cards, text and 2D items are never smoothed, and a bloom glows the smoothed edges.
   A probe's faces are not smoothed (ADR-0242 decision 4). A model's kept layer
   ([ADR-0246](0246-a-models-layer-is-drawn-again-only-when-its-draw-has-changed.md)) is drawn
   again when the pass changes.
3. **FXAA on a premultiplied picture.** The pass is FXAA's "quality" path: edges found by
   luma contrast, their direction from the 3×3 neighbourhood, a walk along the edge to
   its ends, and one bilinear read part of a texel across it. Its luma is half the
   colour's (of the square root of linear light, so a highlight above 1 doesn't swamp
   the rest) and half the alpha, so a model's silhouette over nothing is an edge as its
   silhouette over a sky is. Colour and alpha are read together, premultiplied.

<a id="consequences"></a>
## Consequences
- **Easier:** a GPU short of memory bandwidth can draw models at 2 or 4 samples, or none,
  and still smooth their edges for about a millisecond at 1080p, instead of paying for 8.
  The pass is one full-screen draw and one scratch target of the scene's size (16 MB at
  1080p) while it is on.
- **Harder:** FXAA softens fine texture and thin highlights a little along with the
  edges, and it can't join a strip already broken into dashes: samples still do that. A
  card behind a model's edge is drawn after the pass, so that edge is not smoothed by it.
- **Not decided here:** SMAA and temporal anti-aliasing, each a later value of the same
  switch.
- **Follow-up:** none. The pass, the switch, the app's option and the tests land with
  this record.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
