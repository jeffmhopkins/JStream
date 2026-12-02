<!-- @doc
id = "ADR-0306"
title = "A scene can have a size of its own"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0306: A scene can have a size of its own

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0298](0298-a-scene-can-be-drawn-with-pixels-of-its-own.md) lets a nested scene be
drawn with pixels of its own, but it is still a picture of the canvas's shape. A scene
built as a texture for a model is often square or of another shape: a 1024 × 1024 screen,
a tall sign. Drawn as a wide picture and squeezed onto the model's texture coordinates,
its layout is stretched, and an item placing it in a 2D scene fits a 16:9 picture.

Giving a scene a canvas of its own, laid out in its own coordinates, would touch every
place that assumes one canvas: the canvas editor, snapping, the live picture, item
effects in canvas space, cameras. A scene's picture can have its own size without that.

<a id="decision"></a>
## Decision
1. **A scene option.** `SceneOptions` gains `size` (`PixelSize`, each side 16 to 4096,
   none by default), set with `scene.set_options` and saved in the collection (schema
   version 27). A keyframe scene has its parent's, so `scene.set_options` refuses it
   there.
2. **The box of that size centred on the canvas is its picture.** Its items are laid out
   on the canvas as before. Where the scene is nested, which ADR-0298 decision 2's
   layers are, its layer stands for the box of its size centred on the canvas: it is
   placed and fitted as any source of that size, and what lies outside the box isn't
   shown. The box may be larger than the canvas. Its layer has that many pixels unless
   the scene's `resolution` says otherwise.
3. **How it is drawn.** As ADR-0298 decision 3, with the items moved by the box's
   top-left first.
4. **Where it doesn't apply.** The program scene, a scene a projector, monitor or the
   canvas shows by itself, a 3D scene, and a scene ADR-0298 decision 2 keeps at the
   canvas's pixels show the whole canvas, as before. A scene with a size is never drawn
   straight into the scene that places it.
5. **Clients.** A scene source's own size is its scene's size, else the canvas. The
   canvas editor outlines the box while it shows the scene, dimming what is outside it.

Without a size, nothing changes.

<a id="consequences"></a>
## Consequences
- **A square screen is square.** A scene sized 1024 × 1024 is a square texture on a
  model and a square picture in another scene, laid out with the editor's outline.
- **One layout for every use.** The scene on program shows the whole canvas, so what is
  outside the box is still seen there; a scene made only as a texture can leave the
  rest empty.
- **3D scenes and models are not covered.** A nested 3D scene, and a 2D scene that shows
  a 3D model in a layer of the canvas's own pixels, still show the whole canvas. The
  editor neither outlines the box nor gives a 3D scene's source the box's shape.
- **Its pixels are its own.** Without a resolution, a sized scene is drawn with its
  size's pixels wherever it is nested, however small it is shown (ADR-0249's smaller
  layers don't apply to it): a 4096 × 4096 size shown as a thumbnail still draws 4096²
  pixels. A resolution sets fewer.
