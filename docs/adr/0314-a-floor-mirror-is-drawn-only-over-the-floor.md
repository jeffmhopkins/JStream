<!-- @doc
id = "ADR-0314"
title = "A floor's mirror is drawn only over the floor"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0314: A floor's mirror is drawn only over the floor

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
`floor_reflection` reads the scene drawn a second time through its camera mirrored in the
floor ([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decision 4).
[ADR-0310](0310-a-floor-mirror-is-drawn-single-sampled-and-only-when-the-floor-is-seen.md)
draws that mirror with one sample, at half size when blurred, and not at all while the
camera can't see the floor. It left cutting the mirror to the part of the screen the floor
covers for later (#1987 step 3b), because the shared scene pass that draws most of its
models was being reworked (#1994). That rework has landed: a shared pass now records one
render pass for each phase.

The filter reads the mirror only at a pixel whose ray reaches the floor, plus its blur
disc around it. Those pixels are the canvas on one side of the horizon line. Above that
line, a level camera still draws half of the mirror for nothing.

<a id="decision"></a>
## Decision
1. **A filter's mirror draws its shared pass only over the floor.** The box is around the
   canvas cut by the horizon line, widened by four pixels and by the filter's reach (its
   blur radius and a texel). The filter reads a pixel's mirror at `2 cx - x` on its own
   row, so the box is turned about the principal point. It is then taken in the mirror's
   texels and set as a scissor on each render pass of the mirror's shared scene pass
   (`Compositor::set_model_clip`). Outside the box the mirror stays cleared, transparent
   and infinitely far, which the filter never reads.
2. **Only that pass is cut.** A model drawn into a layer of its own, the cards and the
   mirror's view depth are drawn whole. The shared pass is most of the mirror's cost, and
   the others are left as they are.
3. **A glossy ground's mirror is drawn whole**
   ([ADR-0312](0312-a-glossy-ground-mirrors-the-scene.md)). Its relief moves where each
   pixel reads, so no box is known.

<a id="consequences"></a>
## Consequences
- A floor costs only the fragments of the screen it covers. A level camera saves about
  half of the mirror's shading. A camera looking down at the floor saves nothing.
- The clip is compositor state, set and put back around the mirror's draw as its sample
  count is (ADR-0310 decision 1). Any shared pass drawn while it is set is cut, so it must
  never be left set.
- Vertex work isn't cut. Every model is still drawn in full for the mirror.
