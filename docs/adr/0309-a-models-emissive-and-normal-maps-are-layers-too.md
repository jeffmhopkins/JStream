<!-- @doc
id = "ADR-0309"
title = "A model's emissive and normal maps are layers too"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0309: A model's emissive and normal maps are layers too

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0300](0300-a-models-textures-are-layers-of-their-own.md) made a model's base-colour
textures layers of their own: listed under the model's row, opened as a scene, and shown
back on the model through one of its texture slots
([ADR-0250](0250-a-model-shows-a-live-texture-on-each-part-it-names.md)). A slot replaces
only the base colour, so a material's emissive map (what glows) and normal map (what
shapes the light) could be neither shown live nor layered. Those two maps are where much
of a model's look lives: screens, lights and panel lines glow from the emissive map, and
relief is drawn by the normal map.

The base colour is a picture as JStream holds every other: premultiplied linear light. An
emissive map is the same kind of picture. A normal map isn't a colour: its texels are
directions, stored as a file's image holds them (sRGB-encoded bytes read as numbers, each
channel `0..1` mapped to `-1..1`).

<a id="decision"></a>
## Decision
1. **A slot names its map.** Each texture slot gains a `texture_map` setting
   (`texture_map_2` to `texture_map_16`): `base_color` (the default, and what a slot saved
   before has), `emissive` or `normal`. A part takes one texture for each map, chosen
   among that map's slots as ADR-0250 chooses among all of them: the first that names its
   material, node or mesh, else the first that names nothing. One part can so show three
   pictures at once, one on each map, each with its own region.
2. **An emissive picture glows.** A picture in place of the emissive map is read as the
   base colour's is, premultiplied linear light, through the first set of coordinates
   within its region. A material whose emissive factor is zero, which wouldn't glow at
   all, glows at full strength instead; one with a factor keeps it.
3. **A normal picture is read back to the file's numbers.** A picture in place of the
   normal map is unpremultiplied and encoded to sRGB again before it is read as a normal
   map, so a picture of a normal map shows as that normal map does, and a clear texel is
   the flat normal. A material with no normal map of its own takes it at full scale.
4. **The maps are listed and layered.** `source.sizes` and `source.size_changed` list each
   material's emissive and normal maps after its base colour's, and each
   `MaterialTexture` says which map it is (`map`, `TextureMap`, protocol 0.223). The
   `model_texture` source gains a `map` setting that picks which of the material's maps it
   shows, each as the file holds it (a normal map's bytes as they are). The Sources panel
   lists every map as a row of its own under the model's (`hull`, `hull · emissive`,
   `hull · normal map`), and the layering batch of ADR-0300 decision 3 sets the slot's
   map and the source's to the row's.
5. **A smaller texture says so.** A `model_texture` source reads its file uncompressed, so
   near the model memory limit its textures may be halved to fit. It then warns, as
   `source.sizes`' `warning`, that the texture may show smaller than the file has it, and
   how to show it whole.

<a id="consequences"></a>
## Consequences
- **Glow and relief are live.** A screen texture can be lit by its own emissive layer, and
  a normal map can be animated or masked, with no change to the file.
- **The round trip holds for each map.** An emissive map left alone glows as the file's
  does (at full strength where the file's factor was zero, decision 2); a normal map left
  alone shades as the file's does, to within the rounding of an sRGB round trip.
- **A slot each.** Each layered map takes one of the model's sixteen slots.
- **Other maps stay the file's.** Metal and roughness, and occlusion, are not replaced or
  listed; the same setting could take them later.
- **Protocol 0.223.** `MaterialTexture` gains `map`; a client older than 0.223 ignores it
  and the emissive and normal entries read to it as more base colours of the same
  material, which it would offer twice. A server older than 0.223 sends no `map`, which
  reads as `base_color`.
