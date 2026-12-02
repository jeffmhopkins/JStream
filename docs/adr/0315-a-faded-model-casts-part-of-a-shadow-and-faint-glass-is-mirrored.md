<!-- @doc
id = "ADR-0315"
title = "A faded model casts part of a shadow, and a floor mirrors faint glass"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0315: A faded model casts part of a shadow, and a floor mirrors faint glass

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A light's shadow map and a floor's mirror each draw a view depth of the scene's models
through another camera: the light's, or the scene's camera mirrored in the floor
([ADR-0151](0151-the-rest-of-richer-3d-scenes.md) decisions 3 and 4). Both took the
scene's own rules for which models and fragments a view depth keeps: a model whose item
is at least half opaque, and a blended fragment at half alpha or more
([ADR-0279](0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md)), except that
a shadow map keeps a blended fragment where its alpha is above a fixed per-texel noise
([ADR-0303](0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md) decision 4).

That left two pictures wrong, both seen in the alpha.18 smoke test:

1. **A faded model's shadow.** A model faded by its item's opacity is drawn fainter, but
   its opaque surfaces kept all of their fragments in the shadow map. At half opaque or
   more it cast a full shadow; under half, none. A fading model's shadow snapped off
   halfway through the fade instead of fading with it.
2. **Glass in a floor's mirror.** The floor filter reflects a pixel only where the
   mirror's view depth holds something there: that depth tells it how high above the
   floor the reflected thing is, which fades the reflection and drops what is under the
   floor. Glass under half alpha, and a model faded under half, wrote no mirror depth. The
   mirror drew them, but the filter found nothing under them and left the floor as it
   was, so they were missing from the reflection.

<a id="decision"></a>
## Decision
1. **A shadow map hashes a caster by its item's opacity too.** Drawn into a light's
   shadow map, every fragment of a model is kept where its alpha (a blended material's,
   else 1) times its item's opacity (held to 1) is above the map texel's noise. The map's
   filtered lookup ([ADR-0294](0294-a-shadow-reads-every-filtered-tap-of-its-disc.md)) then
   shades about that fraction of a receiver: a model faded to 30% casts about 30% of its
   shadow, and 60% glass faded to half about 30%. A shadow map takes every model that
   casts shadows at any opacity above 0, and is drawn again when a caster's opacity
   changes. An unfaded model's opaque and cutout surfaces are kept whole, as before.
2. **A floor's mirror keeps every fragment that shows in its view depth.** Drawn for a
   floor's mirror (a `floor_reflection`'s or a glossy ground's,
   [ADR-0312](0312-a-glossy-ground-mirrors-the-scene.md)), the view depth keeps a blended
   fragment at any alpha of at least one step of an 8-bit picture (1/255), and takes every
   model at any opacity above 0. Glass in front of a solid surface then gives the filter
   the glass's height, which fades the reflection there by that height rather than the
   surface's behind it.
3. **The scene's own view depth is unchanged.** Through the scene's camera, fog, ambient
   occlusion, depth bloom, depth of field and the floor's own test of which pixels are
   floor keep ADR-0279's half-alpha rule and its half-opacity models.

<a id="consequences"></a>
## Consequences
- **Easier:** a model fades out with its shadow, and glass and faded models are seen in
  a floor's reflection.
- **Harder:** a faded model's shadow is grainy at its edge where the filter's disc is
  small, as a hashed glass shadow is (ADR-0303). A shadow map is drawn again on each frame
  of a fade, which it was not while the opacity stayed on one side of a half. A mirror's
  depth under faint glass in front of a solid surface is the glass's, so that surface's
  reflection is faded by the glass's height, a little more than its own when the glass
  stands in front of it.
- **Unchanged:** the shadow stays uncoloured; a card's shadow and a card in the mirror's
  depth keep the half-alpha rule; an additive item's shadow is hashed by its opacity like
  a faded one's.
- **Amends:** ADR-0303 decision 4 (which fragments a shadow map keeps) and ADR-0279, whose
  half-alpha rule now holds for the scene's own view depth only. Their other decisions
  stand.
