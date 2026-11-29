<!-- @doc
id = "ADR-0280"
title = "Temporal anti-aliasing steadies still texels and multisamples what it leaves"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0280: Temporal anti-aliasing steadies still texels and multisamples what it leaves

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0266](0266-temporal-anti-aliasing-of-the-shared-3d-pass.md) adds a temporal pass
over a scene's shared 3D pass. On the streaming PC (a Radeon 780M, 1080p) a cockpit
orbit at 90°/s showed no ghosting, and it cost about 4 ms a frame less than 8 samples,
but showed two gaps:

- **Still shimmer.** With the camera still, about 5,400 texels a frame changed by more
  than 8 levels at 90% history, about 22,400 at 70%, against about 420 at 8 samples (the
  scene's animated screens). Each frame's sample of an edge adds a tenth of its value at
  90%, so the edge swings by a tenth of its contrast between offsets. The clip to a
  one-sample neighbourhood also makes edges jump when that neighbourhood misses one of
  the edge's colours.
- **A lone model is left aliased.** A scene's only model draws into its own layer, which
  the temporal pass doesn't reach, so 1 sample with `temporal` looked like 1 sample with
  nothing.

Review of the merge train that carried ADR-0266 also noted that a model the shared pass
leaves out while it is off its target would, coming back, read the history in place (no
motion), which decision 6 below would keep most of.

This record restates ADR-0266 in full, changing decisions 2, 4 and 5 and adding 6, and
supersedes it.

<a id="decision"></a>
## Decision
1. **A value of the switch.** `model_post_antialiasing` gains `temporal`, and the
   rendering switches gain `model_temporal_history`: how much of each frame is taken
   from the frames before, 70, 80, 90 (the default) or 95 percent. The protocol's minor
   version rises. An older client reads `temporal` as `unknown` (ADR-0265 decision 1).
2. **Where it runs.** On the shared scene pass drawn over its target
   (`draw_shared_models_over`), with or without a surface buffer: the pass is drawn with
   one sample, whatever `model_antialiasing` is, and the temporal pass runs once its
   models are drawn, before the cards are composited over it. A model in its own layer
   (a scene's only model) and a mirror are not temporal: their layers are transparent
   around the model, and a history of a picture filters then move would smear. They are
   drawn with `model_antialiasing`'s samples, but no fewer than 4 (every device draws 4),
   so turning `temporal` on never leaves a model aliased. A GPU short of time still
   draws every model with one sample (ADR-0245), and a probe's faces keep one.
3. **Offsets.** Each target counts its own temporal passes, so a frame that draws
   several 3D scenes steps each through every offset and gives each its own frame
   before. Each pass moves the models' clip transform by the next of 8 Halton (2, 3)
   offsets inside the texel, by its target's count. The models' lighting, depth and reflections
   are drawn from the moved transform; nothing else in the scene moves.
4. **Motion.** The depth prepass of a temporal pass writes each texel's screen motion
   (`Rg16Float`) from the model's clip transform this frame and the one before, both
   without the offset. The transform before is kept for each model by its place in the
   pass, the model and the target, and forgotten 600 temporal passes after it was last
   used. A model drawn for the first time, or not on its target's pass before (a model
   the shared pass left out, off its target), keeps no history at its texels this frame:
   its transform before is given as one far off the picture, so its texels' history lies
   outside it. A texel no model drew takes a
   neighbour's motion, so a silhouette's edge moves with its model; one with no model
   near it keeps no history.
5. **History and ghosting.** Each target keeps two pictures of its history, read and
   written in turn, for 4 targets at most (the one used longest ago makes way). The
   history is read along the motion, clipped to the mean and spread of the texel's 3×3
   neighbourhood this frame (in YCoCg, within its least and greatest), and weighed less
   the faster the texel moves.
6. **Still texels.** A texel that moved less than a pixel since the frame before keeps at
   least 98% of its history, whatever `model_temporal_history` asks, and is clipped to
   its neighbourhood's whole range and 0.1 (linear light) past it rather than to its
   spread: what one offset's sample adds is then too little to see, and an edge whose
   one-sample neighbourhood misses one of its colours doesn't jump. A history's first
   frames after it starts are their running mean, so it settles within a few frames
   though it keeps so much. The weight asked for applies to what moves. A history of another size, one read off the picture, or
   one whose target was not drawn on the compositor's tick before (its scene hidden a
   while, or the pass off) starts again, and so does its models' motion. Setting another pass keeps the
   histories, so a passing change (a probe's capture draws with no post pass) doesn't
   start them again; the histories and the motion buffer are let go once no pass has
   used them for a while, as the model targets are.

<a id="consequences"></a>
## Consequences
- **Easier:** a GPU short of memory bandwidth smooths still and slow edges as well as 8
  samples for about the cost of one sample and two full-screen passes, and thin strips
  join over a few frames. A still scene stays still
  (`a_still_scene_under_the_temporal_pass_does_not_shimmer`: 338 of a test scene's
  texels flickered a frame before decision 6, none after, at 90% and 70%), and a lone
  model under `temporal` is smoothed by its samples. A model back on its target starts
  its texels again (`a_model_back_on_its_target_starts_its_texels_again`).
- **Harder:** a fast-moving edge is smoothed less than a still one. Something that
  changes with no motion (a card's texture on a model, an animated material) shows a
  little of its last frames, and, standing still, more of them than before: within the
  clip's margin it fades over about 50 frames. A model in its own layer under `temporal`
  costs 4 samples' targets and time. The history costs two pictures of the scene's size
  for each target (32 MB at 1080p), and the motion buffer 8 MB more.
- **Not decided here:** SMAA, and a temporal pass for a model's own layer.
- **Follow-up:** none. The changes and their tests land with this record.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
