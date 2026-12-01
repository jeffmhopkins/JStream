<!-- @doc
id = "ADR-0310"
title = "A floor's mirror is drawn single-sampled, at half size when blurred, and only when the floor is in view"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0310: A floor's mirror is drawn single-sampled, at half size when blurred, and only when the floor is in view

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
([ADR-0265](0265-post-process-anti-aliasing-of-3d-models.md)) smoothed it again. Under
the temporal pass it was drawn with at least 4 samples
([ADR-0284](0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)
decision 2), since the temporal pass doesn't reach it. It was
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
   again after it. The scene's own picture keeps them. For the mirror this replaces
   ADR-0284 decision 2's "no fewer than 4" and ADR-0242's switch count. A model in its
   own layer keeps both.
2. **No mirror is drawn for a frame whose camera can't see the floor.** If no ray
   through the canvas, widened by a few pixels each way, heads towards the plane
   `y = floor_y_px`, no pixel can be on the floor, so the filter would read none of the
   mirror. It isn't drawn, and the filter leaves the picture as it is, as it does where
   no pixel is on the floor.
3. **A blurred mirror is drawn at half the canvas each way.** With `blur_px` 2 or more,
   the mirror's picture, its depth and each model's mirrored layer are drawn on a canvas
   half the size each way (rounded up), a quarter of the pixels. Seen through a camera,
   a smaller canvas draws the same picture smaller, since a camera's focal length and
   centre follow the canvas, so what is placed stays in the scene's own pixels. The
   filter reads the mirror's texel under each picture pixel, and takes the mirror's
   depth with the mirror's own focal length. A sharp mirror keeps the canvas size.

<a id="consequences"></a>
## Consequences
- A floor costs about a quarter of its mirror's samples at 4×, a quarter again when
  blurred, and nothing while the camera looks away from it.
- A sharp mirror (`blur_px` 0) at full strength shows its models' edges aliased, as a
  probe's faces would if seen sharp. Its fade and strength dilute that, and a rough
  floor's blur hides it.
- A blurred mirror's disc reads texels two pixels apart, so a blur of 2 to 4 shows a
  little blockier than it did at full size. From 2 the disc's taps already spread over
  a texel.
- A glossy ground's mirror ([ADR-0312](0312-a-glossy-ground-mirrors-the-scene.md)) is drawn by the
  same code and is skipped the same way when its plane isn't in view (decision 2). It is
  read sharp, so it keeps the frame's anti-aliasing and the canvas size. A
  `floor_reflection` on the same plane that frame reads that mirror instead of drawing
  its own, whatever its blur.
- Not decided here: scissoring the mirror to the part of the screen the floor covers.
  The mirror's models are drawn by the shared scene pass, which #1994 is reworking, so
  a scissor across its views is left for the extra views drawn as passes (#1983).
