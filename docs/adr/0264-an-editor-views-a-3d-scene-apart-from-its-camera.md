<!-- @doc
id = "ADR-0264"
title = "An editor views a 3D scene apart from its camera"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0264: An editor views a 3D scene apart from its camera

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context

A 3D scene is seen through its camera ([ADR-0094](0094-scene-cameras.md)). The canvas
shows the scene through that same camera, so looking around it on the canvas (camera
mode's orbit, look, move and dolly drags, the wheel, fly mode) moves the scene's camera.
Since #1809 such a move is unsaved until Save, but it is drawn on output through a live
gesture held open: looking around a scene that is on program moves the picture viewers
see. There is no way to look at a scene from somewhere else, to see where its camera
stands and what it frames, or to place the camera as an object among the scene's items.

3D editors keep two cameras apart: the editor's viewport, which moves freely as the
person looks around, and the scene's camera, an object in the scene that the viewport
can look through. Moving the viewport never moves the camera; the camera moves when it
is edited, and the viewport can be set to look through it or the camera set to where
the viewport is.

The canvas picture comes from the engine as a preview stream of the scene
([ADR-0117 §6](0117-gpu-preview-on-the-program-stage.md)), drawn through the scene's
camera with everything that moves it (camera motion, a follow camera, a live aim, a 3D
group, a Move's glide, autofocus). An editor's view needs the engine to draw one stream
through another camera, without changing anything else that draws the scene.

<a id="decision"></a>
## Decision

1. **A preview stream can show its scene through an editor's view.**
   `preview.set_view {channel, view?}` (protocol 0.201) shows an open stream of a 3D
   scene through `view`, a `SceneCamera`, in place of the scene's camera. Only that
   stream changes: the program, outputs, other streams of the scene and
   `scene.drawn_camera` still see the scene's camera. Nothing is stored, undone or
   logged in the activity log or the audit log, since a view can move many times a
   second. Omitted `view` goes back to the scene's camera. `preview.show` to another
   picture drops the view, so a view never shows a scene it wasn't set for. A 2D scene
   keeps the view but is drawn as it is, and a stream of the program or a source has no
   view to set (`invalid_argument` on `channel`). A camera `scene.set_camera` would
   refuse is refused on `view`.
2. **A view is drawn as it is.** Nothing that moves the scene's camera moves the view:
   no camera motion, follow camera, live aim, 3D group, glide or autofocus. The view is
   where the editor put it; its own `focus_px` and `blur_px` give its depth of field. A
   scene nested in the viewed one is drawn through its own camera, as it is on program.
   The engine applies it where a pass's camera is resolved (`moved_camera`), for the
   pass of the scene the view names, and doesn't note that pass as the scene's drawn
   camera.
3. **The preview thread draws a viewed stream.** The program stage draws each monitored
   scene once per tick for every stream of it, through its camera. A stream with a view
   is drawn by the preview thread on its own compositor instead, as a source's stream
   is, with the live values the stage would use plus the view. It goes back to the stage
   once it has no view. Drawing views on the stage is an optimisation left for later; an
   editor has one or two such streams.
4. **The canvas looks around through an editor's view.** In a 3D scene, camera mode's
   drags, the wheel and fly mode move the canvas's view, not the scene's camera, and the
   canvas sends it with `preview.set_view`. The view starts at the scene's camera, and
   the canvas keeps one per scene while it is open. Nothing about looking around is an
   edit, and it never reaches output, so the Save bar for an unsaved camera move goes.
5. **The scene's camera is an object.** While the canvas looks through its own view, it
   draws the scene's camera where it is drawn now (`scene.drawn_camera`, else its
   stored camera): a camera body and the frustum its field of view frames at the
   canvas's aspect, in the scene's space through the view. It can be selected on the
   canvas or from its row in the Sources panel, and the move and rotate gizmos
   (#1863) move and turn it as they do an item; each drag is one `scene.set_camera`
   (on a keyframe scene, its override), one undo step, live on output while dragged as
   any edit's gesture is. Turning it turns its target about its position.
6. **Snap to camera and Align camera to view.** "Snap to camera" makes the canvas
   look through the scene's camera again: it clears the view, so the canvas shows
   exactly what program would, live aim and camera motion included. Looking around
   leaves it. "Align camera to view" sets the scene's camera to the view, keeping the
   camera's own depth of field and depth sort, as one undo step, and snaps to it. Save
   view (a keyframe from what the canvas shows) keeps working from the view.

<a id="consequences"></a>
## Consequences

- Looking around a scene that is on program no longer changes what viewers see.
  Moving the camera is an edit, made deliberately with a gizmo, Properties, Align
  camera to view, or a PTZ controller's live aim.
- A viewed stream costs a draw of its own on the preview thread, and its captures are
  taken again there while an output runs, as for any stream the preview thread draws.
- The canvas outlines and hits items through its view when it has one, and through the
  scene's drawn camera when it is snapped, so both must agree with what the stream
  shows.
- A later client (a projector, a multiview tile) can show a scene from any angle with
  the same action, without a scene or camera of its own.
