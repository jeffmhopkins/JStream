<!-- @doc
id = "ADR-0313"
title = "A 3D scene's ground is in its view depth"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0313: A 3D scene's ground is in its view depth

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0308](0308-a-3d-scenes-environment-can-lay-a-ground.md) draws a 3D scene's ground
as a layer under its items with no view depth, so the depth-aware scene filters
([ADR-0143](0143-scene-lights-and-depth-aware-scene-filters.md) decision 4) don't see it.
Under `depth_fog` the items fade into the fog while the ground behind them stays sharp
and unfogged right up to the horizon. Ambient occlusion finds no surface under a model's
foot. A camera's depth of field, which blurs each item by its own depth
([ADR-0165](0165-depth-of-field-on-models.md)), leaves the far ground perfectly sharp. A
ground looks pasted in under exactly the effects that make a 3D scene read as a place.

The view depth is a one-channel layer holding `1 / w` (`f / D`) of the nearest thing at
each pixel, 0 where nothing is, which cards and models max-blend into. The ground is a
plane, so its `1 / w` at each pixel is known exactly from the ray it already meets the
plane with.

It is agent tier ([R-GOV-005](../RULES.md#R-GOV-005)): it changes no licence, security or
privacy posture, compatibility promise or spending, and adds no setting or protocol
field. It amends ADR-0308's consequence that the ground has no view depth;
[ADR-0312](0312-a-glossy-ground-mirrors-the-scene.md) still holds.

<a id="decision"></a>
## Decision
**1. The ground writes its depth.** When a scene's chain reads its view depth and the
scene drew its ground that frame, the ground's `1 / w` is max-blended into that view
depth after the items' are, through the scene's own camera. It is one more full-canvas
pass of the ground's shader with no shading. A shadow map's view and the mirrored view
`floor_reflection` and ADR-0312 draw leave it out, since the ground casts no shadow and
is not above its own plane.

**2. Where it counts.** Only where the ground is at least half opaque, after its
distance fade and its item's opacity, as a card or a model counts only at half opacity
or more (ADR-0143 decision 4). Past that, at the horizon, the depth is empty, so a fog's
`background` setting decides it there, as it does for the sky.

**3. The filters see it as they see a card.** Fog fogs it by its distance, ambient
occlusion darkens it where items stand on it, and screen-space reflections can hit it. `floor_reflection` mirrors items onto it where
its plane is the ground's. Over a ground that mirrors the scene itself (ADR-0312), the
items then show twice, so the guidance says to use one or the other.

**4. Depth of field blurs it by its own distance.** A camera's depth of field isn't a
filter: each card is blurred at its depth and each model's layer per pixel by its own
view depth ([ADR-0165](0165-depth-of-field-on-models.md)). Through a camera with depth
of field the ground is drawn as a focused model is: it and its depth go into the layers a
model with depth of field is drawn into first, and ADR-0165's passes blur them into the
ground's layer, so the far ground softens while the ground at the focus stays sharp.

<a id="consequences"></a>
## Consequences
- A ground sits in a fogged, occluded or focused scene as its items do.
- A scene whose chain reads depth pays one more full-canvas pass for its ground each
  frame, a few instructions a pixel, with no texture reads. A scene that reads no depth
  pays nothing.
- A ground through a camera with depth of field is drawn and blurred every frame, as a
  model with depth of field is: its still-ground skip (ADR-0308 decision 6) can't hold
  across the shared layers the focus passes read.
- The ground's blur doesn't see the items in front of it, nor theirs the ground: each
  is blurred in its own layer, as cards and models already are, so a soft near item's
  edge spreads over the ground and a sharp one keeps its edge.
- `depth_fog_sees_the_ground` holds the far ground fogged and the near ground clear;
  `golden_ground_is_blurred_by_the_cameras_depth_of_field` holds the far grid softened;
  `ground_shots` also writes grass and the grid under a depth fog.
