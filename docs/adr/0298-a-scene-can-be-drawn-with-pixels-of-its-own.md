<!-- @doc
id = "ADR-0298"
title = "A nested scene can be drawn with pixels of its own"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0298: A nested scene can be drawn with pixels of its own

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
Almost every source kind already has a size of its own: the drawn kinds (`browser`,
`color`, `shape`, `backdrop`, `grid`, the scopes, the MIDI kinds, shader sources) take a
`width` and `height`, text sizes to its content, an image or a video has its file's
size and a capture its device's. A scene source does not. A nested scene is a picture of
the canvas's size, and its layer has as many pixels as the scenes that place it show it
with, up to the canvas's
([ADR-0249](0249-a-nested-scene-is-drawn-at-the-size-it-is-shown.md)). Nobody can choose
them, and a layer a video chain, a filter or a model's reflection reads as texels keeps
all of the canvas's pixels, since its filters work in them.

That is the costly case for a small scene shown on a 3D model's surface or behind a
filter: a 512-pixel screen on a model with a glow or a colour grade on it draws and
filters a whole 1080p or 4K layer every frame. Choosing its pixels, as every other
source's, is what a person building such a set needs.

<a id="decision"></a>
## Decision
1. **A scene option.** `SceneOptions` gains `resolution` (`PixelSize`, each side 16 to
   4096, none by default), set with `scene.set_options` like the scene's other options
   and saved in the collection (schema version 26). A keyframe scene is drawn as its
   parent, which decides it, so `scene.set_options` refuses it there. It is an option of
   the scene, not of each scene source, since a scene's layer is drawn once for every
   item that places it.
2. **Which layers.** A layer drawn for the scene below the program, in 2D, that places
   no layer drawn in the canvas's own pixels, has exactly that many pixels, whoever
   reads it: an item of another scene, a video mix, a transition's track, a model's
   texture or reflection, its own video chain, its scene source's filters, or another
   filter's scene. The program scene, a 3D scene, and a scene that draws a view depth,
   a reflection, a surface buffer or shadow maps for a filter keep the canvas's pixels,
   as ADR-0249 decision 1 keeps them.
3. **How it is drawn.** As ADR-0249 decision 3 draws a smaller layer: placed at the
   canvas's size whatever its pixels, its items laid out on the canvas, then scaled onto
   the layer's pixels each axis by its own ratio. A resolution of another shape than the
   canvas changes only how many texels stand for each axis, so nothing moves or
   stretches wherever it is placed. Its filters work in its pixels, as they work in any
   other source's frame, so a blur radius or a glow counts in them.
4. **Always one picture.** A scene with a resolution is never drawn straight into the
   scene that places it, as a nested scene covering the canvas otherwise may be, and is
   never placed as the one capture or picture it shows (ADR-0249 decision 4): what it
   shows is drawn with the pixels it asks for.

Without a resolution, nothing changes.

<a id="consequences"></a>
## Consequences
- **A small scene on a model or behind a filter costs its pixels.** A scene that is a
  512 × 512 screen on a model, filtered, draws and filters a quarter of a megapixel a
  frame instead of the canvas's two or eight.
- **What a person chooses is what is drawn.** A resolution larger than the scene is shown
  at costs more than ADR-0249 would spend; smaller, it is soft or blocky, which can be
  the look wanted.
- **Still the canvas's shape.** A scene is still laid out on the canvas and placed at
  its size; a square resolution makes a square texture of a wide layout. Laying a scene
  out on a canvas of its own shape is a separate step.
- **3D scenes are not covered.** A nested 3D scene still draws with the canvas's pixels.
