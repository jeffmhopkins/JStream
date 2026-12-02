<!-- @doc
id = "ADR-0316"
title = "A nested 3D scene is drawn at its own size"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0316: A nested 3D scene is drawn at its own size

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0298](0298-a-scene-can-be-drawn-with-pixels-of-its-own.md) and
[ADR-0306](0306-a-scene-can-have-a-size-of-its-own.md) let a nested scene have its own
pixels and its own size, but left 3D scenes out: a nested 3D scene is drawn with the
canvas's pixels and shows the whole canvas. A 3D scene shown as a screen on a model, or
small inside another scene, then costs a canvas-sized pass, view depth, sky, ground,
mirror and surface buffer every frame, and a square 3D screen is a wide picture squeezed
square.

A 2D scene is drawn at fewer pixels by scaling its items onto them. A 3D scene can't be:
its items are placed in its space and projected by its camera, and its extras (view
depth, sky, ground, floor mirror, surface buffer, shadow maps, the models' own layers)
each build their view from the canvas they are drawn on. A camera's focal length and
centre follow that canvas, as a floor mirror drawn smaller already relies on
([ADR-0310](0310-a-floor-mirror-is-drawn-single-sampled-and-only-when-the-floor-is-seen.md)
decision 3).

<a id="decision"></a>
## Decision
1. **Which scenes.** A 3D scene with a `resolution` or a `size` that is drawn only
   nested this frame (by another scene, a video mix, a transition's track, a filter, a
   model's texture or reflection) is drawn at its own size wherever it is nested. A 3D
   scene that is the program, a video mix's scene, the show scene or an end of a running
   transition shows the whole canvas with the canvas's pixels, as before, wherever else
   it is placed that frame.
2. **Its pixels have its box's shape.** Its box is its `size`, else the canvas. Its
   pixels are its `resolution`, else its `size`, when they have the box's shape to a
   pixel; a resolution of another shape gives as many pixels in the box's shape, each
   side 16 to 4096, since a camera can't be stretched one way. Its pass, view depth,
   sky, ground, floor mirror (divided as ADR-0310 divides it), surface buffer and its
   models' own layers have those pixels, and its layer is placed at its box's size.
3. **Its camera sees its box.** Seen on its pixels, its camera is framed so that it
   shows what the canvas shows inside the box centred on it (ADR-0306 decision 2): the
   tangent of half its field of view is multiplied by the box's height over the
   canvas's. Its depth of field's blur, in canvas pixels, is counted in its pixels (a
   fixed aperture's by the same ratio of heights, since that blur grows with the square
   of the focal length). Its items, models and lights stay where they are in its space.
   What reports the cameras a frame drew reports the scene's own.
4. **Clients.** A 3D scene's source takes its scene's size as a 2D scene's does, and the
   canvas editor outlines its box while it shows it.

Without a resolution or a size, nothing changes.

<a id="consequences"></a>
## Consequences
- **A small 3D screen costs its pixels.** A 3D scene on a model at 512 × 512 draws its
  pass and extras at a quarter of a megapixel, not the canvas's two or eight.
- **A square 3D screen is square.** A 1024 × 1024 3D scene is seen through its camera in
  that shape, as its outline in the editor shows it.
- **One scene, two pictures.** A 3D scene with a size that is also on program shows the
  whole canvas everywhere that frame, its nested copies too, since its models' own
  layers are drawn once a frame at one size.
- **A resolution of another shape is reshaped.** A 64 × 128 resolution on a 960 × 1080
  box draws 85 × 96 pixels.
