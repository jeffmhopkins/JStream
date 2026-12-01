<!-- @doc
id = "ADR-0297"
title = "A floor's mirror is drawn single-sampled, and only when the floor is in view"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0297: A floor's mirror is drawn single-sampled, and only when the floor is in view

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
`floor_reflection` ([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 4) reads
the scene drawn a second time through its camera mirrored in the floor. That second
drawing took the frame's model anti-aliasing: a scene drawn at 4 samples
([ADR-0242](0242-3d-models-are-drawn-multisampled.md)) drew its mirror at 4 and
resolved it, and post-process anti-aliasing
([ADR-0265](0265-post-process-anti-aliasing-of-3d-models.md)) smoothed it again. It was
drawn every frame, whether or not any of the floor was on screen.

On a 780M at 1080p with 24 models at 4 samples, the mirror was the dearest single 3D
extra after screen-space reflections: 4.5 ms of GPU a frame with the extras off,
11.3 ms with only the floor on while the camera moves (#1987).

The filter reads the mirror faded by height and by its strength, and blurred over a
disc when `blur_px` is above 0. A reflection probe's faces, also read softened, already
draw single-sampled and unsmoothed (ADR-0242 decision 4).

<a id="decision"></a>
## Decision
1. **The mirror's models draw single-sampled, with no post-process anti-aliasing.**
   As a probe's faces do. The frame's models are drawn with the switches' settings
   again after it. The scene's own picture keeps them.
2. **No mirror is drawn for a frame whose camera can't see the floor.** If no ray
   through the canvas, widened by a few pixels each way, heads towards the plane
   `y = floor_y_px`, no pixel can be on the floor, so the filter would read none of the
   mirror. It isn't drawn, and the filter leaves the picture as it is, as it does where
   no pixel is on the floor.

<a id="consequences"></a>
## Consequences
- A floor costs about a quarter of its mirror's samples at 4×, and nothing while the
  camera looks away from it.
- A sharp mirror (`blur_px` 0) at full strength shows its models' edges aliased, as a
  probe's faces would if seen sharp. Its fade and strength dilute that, and a rough
  floor's blur hides it.
- Not decided here: drawing the mirror at a smaller size when it is blurred, and
  scissoring it to the floor's box on screen. Both are left in #1987.
