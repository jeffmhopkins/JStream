<!-- @doc
id = "ADR-0268"
title = "A model's objects move and turn on their own"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0268: A model's objects move and turn on their own

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A `model` source draws one 3D file as one item ([ADR-0107](0107-3d-models.md)). Since
protocol 0.198 `source.sizes` lists the file's named objects with their boxes, and the
Sources panel shows them under the model's row. An object can be pointed at, but it moves
only with the whole model: a door can't open, a lid can't lift and a part can't be set
aside without editing the file.

An item's placement is the model's pose, and the canvas already moves and turns an item
with its gizmos. An object needs the same, inside the model, and it has to work through
everything a model's settings already go through: live values during a drag, one undo step
on the drop, saved collections and any client of the protocol.

[ADR-0250](0250-a-model-shows-a-live-texture-on-each-part-it-names.md) already matches a
file's parts by the names of their nodes and meshes.

<a id="decision"></a>
## Decision
1. **A setting of the model.** A `model` source has an `object_poses` setting, live and
   advanced, in the group `Objects`. Its value is an object that maps an object's name, as
   `source.sizes` lists it, to `{"offset": [x, y, z], "rotation": [x, y, z]}`, either field
   left out for zero. An object it names is drawn at that pose; one it doesn't is drawn as
   the file has it. The setting's type is the new `ParamType::ObjectPoses`, which bounds
   the number of objects, the length of a name, the offset and the angles.
2. **The model's pixels and its own centre.** The offset is in the model's pixels, the
   size and depth `source.sizes` reports, along the model's x (right), y (down) and z
   (toward the viewer), so it scales with the model as its item does. The rotation is in
   degrees about the centre of the object's box: z (roll), then y (turn), then x (tilt), the
   order an item's angles have, so a ring of an object's gizmo is one of its angles, as it
   is for an item.
3. **Drawn on the CPU.** The engine moves the posed objects' vertices, normals and tangents
   when the setting changes, as it recolours a model live. The model's box and its objects'
   boxes stay as the file has them, so the item's fit doesn't shift as an object moves. A
   rigged model's objects are not posed: its skeleton moves its parts.
4. **Picked in the Sources panel.** A click on an object's row picks it while its model
   item is the only one selected. The Inspector shows its position and rotation, a Reset and
   a way back to the whole model; the canvas draws its posed box, and the move and turn
   gizmos act on it, along the model's axes as its item places them. Each drag sends live
   values and commits one `source.set_settings`, one undo step.

<a id="consequences"></a>
## Consequences
- **Parts of a model move without editing its file**, and the pose is saved with the
  collection and undone like any setting.
- **Every client gets it.** Since it is a setting, MCP and any protocol client can pose an
  object with `source.set_settings`, and a sequence or a scene's settings can carry it like
  any other.
- **One source, one pose.** Two items of one model source show its objects at the same
  pose, since the pose is the source's. A second pose of the same file is a second source.
- **An object is its own parts only.** A part belongs to the object its own node or mesh
  is named for, as `source.sizes` groups the boxes, so posing a parent node leaves its
  named children where they were: a door's handle that is a node of its own moves with it
  only when it is posed too.
- **Moved objects can leave the model's box.** The item's outline and hit test keep the
  file's box, so an object moved far from it is drawn outside the outline.
- **A move re-uploads the model.** Each live value rebuilds the posed vertices, which is
  cheap for a few objects and costs more for a large file.
