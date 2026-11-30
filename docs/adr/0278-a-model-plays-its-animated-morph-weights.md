<!-- @doc
id = "ADR-0278"
title = "A model plays its animated morph weights"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0278: A model plays its animated morph weights

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

Amends [ADR-0275](0275-a-model-takes-its-morph-targets-default-weights.md) decision 3.
Its decisions 1 and 2 stand for every node whose weights no animation moves.

<a id="context"></a>
## Context
ADR-0275 blends a mesh's morph targets in once, at load, by their default weights, and
skips an animation channel on `weights`. A file whose animation moves those weights (a
blink, a mouth that opens, a panel that flexes) then holds one shape while its node
animations and skins play, and its load is reported as partial. Playing the weights
needs the targets kept apart from the base shape and the weights read at every draw,
which is what ADR-0275's consequences left open.

<a id="decision"></a>
## Decision
**1. A node whose weights an animation moves keeps its targets apart.** In a rigged
file (ADR-0151 decision 7), each node that draws a mesh with morph targets and that a
`weights` channel targets gets one set of weights in the rig, one a target, at rest the
node's own weights, else the mesh's, else 0. Its primitives' vertices hold the shape
with every weight 0, and keep each target's position, normal and tangent deltas
beside them. Any other node's targets are blended in at load, as ADR-0275 has it. A
file that isn't rigged blends every node's at load.

**2. The weights are part of the pose.** A clip's `weights` channels are sampled like
any other (step, linear or cubic spline, one value a target each key) and the rig's
palette holds the weights after its slots, sixteen to a matrix. A palette is written
and compared as before, so a frame whose weights didn't change keeps its layer
(ADR-0246), and the rest pose holds the default weights.

**3. Blended on the GPU, before skinning.** Each such primitive uploads its deltas in a
storage buffer of its own, bound beside the palette. The vertex shader adds each
target's deltas times its weight to the vertex's position, normal and tangent
direction (its handedness stays), then skins or places it as before. Picking, a
primitive's sorting centre and a model's bounds take the same blend on the CPU.

**4. Bounded.** A node's animated mesh may have at most 64 targets, a rig at most
16,384 weights, and each target's attribute one finite element per vertex. A target's
deltas take 48 bytes a vertex and count toward the model's memory. A primitive with no
normals keeps its flat ones, which its targets don't move.

<a id="consequences"></a>
## Consequences
- A model's animated morphs play with its clip, at the cost of one loop over its
  targets per vertex per draw for the primitives that have them; every other model
  draws as before.
- A target the file gives no animated weight for still costs its memory, as a clip
  may weigh it.
- A load with animated weights is no longer reported as partial for them.
