<!-- @doc
id = "ADR-0266"
title = "Temporal anti-aliasing of the shared 3D pass"
kind = "adr"
status = "superseded"
tier = "agent"
superseded_by = "docs/adr/0277-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md"
-->

# ADR-0266: Temporal anti-aliasing of the shared 3D pass

<!-- @generated begin adr-status -->
> **Superseded** by [ADR-0277: Temporal anti-aliasing steadies still texels and multisamples what it leaves](0277-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md). This decision no longer applies.
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0264](0264-the-shared-3d-pass-is-multisampled.md) draws a scene's shared 3D pass at
the models' samples, and [ADR-0265](0265-post-process-anti-aliasing-of-3d-models.md) adds
FXAA over it. Samples cost memory traffic in proportion to their count, and FXAA can't
join a strip thinner than a pixel that one sample breaks into dashes. A temporal pass
spreads the samples over frames instead: each frame draws one sample, moved by a
different sub-pixel offset, and blends it into what the frames before drew there. A
still edge settles on its mean coverage over the offsets, as 8 samples would, for the
cost of one sample, one motion buffer and one full-screen pass.

ADR-0265 left temporal anti-aliasing to a later value of the same switch.

<a id="decision"></a>
## Decision
1. **A value of the switch.** `model_post_antialiasing` gains `temporal`, and the
   rendering switches gain `model_temporal_history`: how much of each frame is taken
   from the frames before, 70, 80, 90 (the default) or 95 percent. The protocol's minor
   version rises. An older client reads `temporal` as `unknown` (ADR-0265 decision 1).
2. **Where it runs.** On the shared scene pass drawn over its target
   (`draw_shared_models_over`), with or without a surface buffer: the pass is drawn with
   one sample, whatever `model_antialiasing` is, and the temporal pass runs once its
   models are drawn, before the cards are composited over it. A model in its own layer,
   a mirror and a probe's faces keep `model_antialiasing` and are not temporal: their
   layers are transparent around the model, and a history of a picture filters then
   move would smear.
3. **Offsets.** Each target counts its own temporal passes, so a frame that draws
   several 3D scenes steps each through every offset and gives each its own frame
   before. Each pass moves the models' clip transform by the next of 8 Halton (2, 3)
   offsets inside the texel, by its target's count. The models' lighting, depth and reflections
   are drawn from the moved transform; nothing else in the scene moves.
4. **Motion.** The depth prepass of a temporal pass writes each texel's screen motion
   (`Rg16Float`) from the model's clip transform this frame and the one before, both
   without the offset. The transform before is kept for each model by its place in the
   pass, the model and the target, and forgotten 600 temporal passes after it was last
   used. A model drawn for the first time, or not on its target's pass before, has no
   motion. A texel no model drew takes a
   neighbour's motion, so a silhouette's edge moves with its model; one with no model
   near it keeps no history.
5. **History and ghosting.** Each target keeps two pictures of its history, read and
   written in turn, for 4 targets at most (the one used longest ago makes way). The
   history is read along the motion, clipped to the mean and spread of the texel's 3×3
   neighbourhood this frame (in YCoCg, within its least and greatest), and weighed less
   the faster the texel moves. A history of another size, one read off the picture, or
   one whose target was not drawn on the compositor's tick before (its scene hidden a
   while, or the pass off) starts again, and so does its models' motion. Setting another pass keeps the
   histories, so a passing change (a probe's capture draws with no post pass) doesn't
   start them again; the histories and the motion buffer are let go once no pass has
   used them for a while, as the model targets are.

<a id="consequences"></a>
## Consequences
- **Easier:** a GPU short of memory bandwidth smooths still and slow edges as well as 8
  samples for about the cost of one sample and two full-screen passes, and thin strips
  join over a few frames.
- **Harder:** a fast-moving edge is smoothed less than a still one, and something that
  changes with no motion (a card's texture on a model, an animated material) shows a
  little of its last frames. The history costs two pictures of the scene's size for each
  target (32 MB at 1080p), and the motion buffer 8 MB more. A 3D model's pixels shift a
  fraction of a texel from frame to frame before the history settles them.
- **Not decided here:** SMAA, and a temporal pass for a model's own layer.
- **Follow-up:** none. The pass, the values, the app's option and the tests land with
  this record.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
