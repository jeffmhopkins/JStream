<!-- @doc
id = "ADR-0275"
title = "A model takes its morph targets' default weights"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0275: A model takes its morph targets' default weights

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

Amends [ADR-0107](0107-3d-models.md) decision 2 and
[ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 7 for morph targets. The rest
of both is unchanged.

<a id="context"></a>
## Context
glTF's morph targets are per-vertex deltas of a mesh's positions, normals and tangents,
blended in by weights. A mesh sets its default weights, a node that draws it may set its
own, and an animation may move them. ADR-0107 decision 2 ignores morph targets, and
ADR-0151 decision 7 keeps them ignored when it plays animations: a file with them loads,
draws its base shape, and logs them. A file exported with a face or a soft shape posed by
its weights (a smile, a dented panel) then draws in a shape its author never saw.

<a id="decision"></a>
## Decision
**1. Default weights are blended in at load.** The loader blends each primitive's
targets into its vertices by the weights of the node that draws it, else the mesh's,
before any other step: positions, normals and tangents (a tangent's delta moves its
direction; its handedness stays). A target with no weight, or a weight of 0, adds
nothing and isn't read. So a mesh two nodes draw with different weights draws in each
node's shape.

**2. Bounded and checked.** At most 64 targets with a weight may be blended into one
primitive; more is an error naming the count. A weighted target's attribute must have
one element per vertex, and a weight must be finite.

**3. Animated weights stay ignored.** An animation channel on `weights` is skipped, and
listed among what the loader ignored, as ADR-0151 decision 7 has it. The model holds the
default shape while its node animations and skins play.

<a id="consequences"></a>
## Consequences
- Files posed by their morph weights draw as their tool shows them, at no cost per
  frame: the blend happens once, on the CPU, and the vertices upload as before.
- A morph that animates (a blink, a talking face) still doesn't move. Playing one needs
  the deltas on the GPU and the weights in each draw, which is left for when a scene
  needs it.
