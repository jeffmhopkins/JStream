<!-- @doc
id = "ADR-0279"
title = "A scene's filters see a shared model's blended fragment at half alpha or more"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0279: A scene's filters see a shared model's blended fragment at half alpha or more

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0263](0263-reflections-draw-models-in-one-shared-pass.md) decision 5 (carried over
from ADR-0259 decision 5) says of the view depth a scene's depth-reading filters get: "A
transparent fragment wrote no scene depth, so fog does not see it, as a private layer's
view depth ignores one under half opacity." Its consequences repeat "Fog does not see a
transparent fragment of a shared model."

The two halves of that sentence disagree. The first says no transparent fragment is
seen. The second compares it with a rule that only leaves out fragments under half
opacity. The code follows the second, before and after the unified engine (#1871, #1874):

- `draw_view_depth` (`jstream-core`'s `snapshot.rs`) draws each shared model shown at
  half opacity or more. A fully drawn one has only its blended primitives drawn
  (`draw_model_blended_depth`), since its opaque and masked ones are in the scene depth
  `blend_scene_depth` folds in. A faded or additive one wrote no scene depth, so it is
  drawn whole (`draw_model_depth`).
- Both draw with `model.wgsl`'s `fs_depth`, which discards a fragment whose material
  alpha is under one half.
- A model that keeps its layer gets the same: its layer's view depth holds its blended
  fragments at half alpha or more, and `render_view_depth` writes that layer only at half
  opacity or more.

The other choice was to make the view depth of a shared scene the scene depth alone:
one fewer pass for every model with a blended material, and what is behind glass fogged
at its own distance. Private layers would then want the same rule, or a model would be
fogged differently by whether it shares.

<a id="decision"></a>
## Decision
1. **Keep the code.** A scene's view depth holds a shared model's blended fragment where
   its material alpha is at least one half and the item is at half opacity or more, as a
   private layer's view depth does. A fragment under half alpha, and a model under half
   opacity, are not in it. Glass at half alpha or more is fogged at its own distance, and
   stops ambient occlusion, depth bloom, the floor reflection and the other depth reads
   at its surface.
2. **What it amends.** This replaces ADR-0263 decision 5's "A transparent fragment wrote
   no scene depth, so fog does not see it" and the consequence "Fog does not see a
   transparent fragment of a shared model". The rest of ADR-0263, including how the scene
   depth itself is written (decision 2: a transparent fragment is tested, not written),
   is unchanged.

<a id="consequences"></a>
## Consequences
- **Easier:** a model is seen the same by fog and the other depth-reading filters
  whether it shares the scene pass or keeps its layer. Nothing in the code changes.
- **Harder:** the view depth of a scene with shared glass still takes a depth draw of
  each such model's blended primitives. What is behind glass at
  half alpha or more is fogged at the glass's distance, not its own.
- The READMEs that describe the view depth
  (`crates/jstream-core/README.md#snapshots`, `crates/jstream-render/README.md#purpose`)
  point here.
