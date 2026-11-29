<!-- @doc
id = "ADR-0274"
title = "A model reads its second texture coordinates and texture transforms"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0274: A model reads its second texture coordinates and texture transforms

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

Amends [ADR-0107](0107-3d-models.md) decision 2 for texture coordinates. The rest of
ADR-0107 is unchanged.

<a id="context"></a>
## Context
ADR-0107 decision 2 reads one texture-coordinate set, `TEXCOORD_0`: a texture that names
another set is drawn with the first, and the loader logs it. Two common export patterns
fall outside that. Baked occlusion and light maps are usually laid out on a second set
(`TEXCOORD_1`) so they can overlap nothing while the colour maps tile. And many exporters
write glTF's `KHR_texture_transform` extension (an offset, rotation and scale on a
texture's coordinates) for tiling and atlases. Either one loaded as a model that looked
wrong, with no error.

<a id="decision"></a>
## Decision
**1. Two sets.** A vertex has a second texture coordinate, read from `TEXCOORD_1`, or
the first again for a mesh without one. Each texture a material reads names its set, 0
or 1, from the file's `texCoord`. A texture naming a later set is drawn with the first
and listed among what the loader ignored, as before. A vertex takes 96 bytes on the GPU
in place of 88, which ADR-0107's memory cap counts.

**2. Texture transforms.** `KHR_texture_transform` is a supported extension: on any of a
material's five textures, its `offset`, `rotation` and `scale` become a 2 × 3 matrix
(`T × R × S`, as the extension defines it) that moves that texture's coordinates before
it is read, and its `texCoord`, when present, picks the set in place of the texture's
own. A file that requires the extension loads.

**3. Live textures.** A live texture on a model's base colour (ADR-0107 decision 5,
[ADR-0250](0250-a-model-shows-a-live-texture-on-each-part-it-names.md)) still reads the
first set within its region, whatever set and transform the file's own base colour
texture had: it replaces the file's picture, so the file's layout of that picture
doesn't apply to it.

<a id="consequences"></a>
## Consequences
- Files with baked occlusion on the second set, and files that tile or atlas their
  textures with the extension, draw as their authoring tool shows them.
- Vertex memory grows by a ninth for every model, set or no set. A model near the
  512 MiB cap reaches it a little sooner.
- A rotated texture transform on a normal map turns the map's texture space but not the
  mesh's tangents, so such a map tilts its normals in the wrong direction by that
  rotation. The extension allows this, and exporters rotate normal maps rarely. Turning
  the tangent frame with the transform is left for when a file needs it.
