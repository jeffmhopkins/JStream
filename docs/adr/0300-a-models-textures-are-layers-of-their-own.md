<!-- @doc
id = "ADR-0300"
title = "A model's textures are layers of their own"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0300: A model's textures are layers of their own

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A `model` source's texture slots ([ADR-0107](0107-3d-models.md) decision 5,
[ADR-0250](0250-a-model-shows-a-live-texture-on-each-part-it-names.md)) put another
source's picture, after its own filters, in place of the base-colour texture of the parts
a slot names. A slot can hold a scene, so a picture made of layers, animation and shaders
can already be shown on a model.

What a slot can't do is start from the model's own texture. The file's texture isn't a
picture anywhere in JStream, so it can't be filtered, tinted, run through a shader or
have something layered over it: a slot only replaces it. Nothing lists a model's
materials either, so a slot's material is typed by name, read from the file in another
tool. `source.sizes` lists a model's named objects (since 0.198) and the Sources panel
shows them under the model's row, but not its materials or textures.

<a id="decision"></a>
## Decision
1. **A source of one texture.** A new `model_texture` source kind shows one material's
   base-colour texture of a glTF file as a still picture: its `file` is the model file and
   its `material` the material's name in it (empty for the first material that has one).
   It reads the file as the `model` kind does, with its textures kept as the file has
   them (not block compressed, [ADR-0269](0269-model-textures-are-compressed-as-they-load.md)),
   and shows the full-size texture, straight sRGB RGBA8 like an image. A name with no
   such material fails the source with a setting error naming the file.
2. **The textures are listed.** `source.sizes` and `source.size_changed` list a model's
   materials that have a base-colour texture, in the file's order, each with the
   texture's size (`SourceSize::textures`, protocol 0.221), at most 256. A material the
   file leaves unnamed is listed as `material <n>`, its index in the file, the name
   loading gives it and a texture slot can name it by.
3. **A texture is a layer.** The Sources panel lists those textures under the model's row,
   beside its objects. A click on one opens the scene that layers it: the scene a scene
   source shows in the model's texture slot that is on that material. The first click on
   a texture that has none makes it, in one batch and one undo step: a scene named for
   the model and the material, a `model_texture` source of the model's file and that
   material stretched over its whole canvas, a scene source showing the scene, and that
   source in the model's first free slot, on the material. The scene opens with the
   texture's item selected. A model with no file or no free slot has nothing to open.
4. **The round trip keeps texels in place.** A slot stretches its picture over the
   material's texture coordinates, and the texture's item is stretched over the scene's
   canvas, so with nothing added the model shows its own texture again, at the resolution
   ADR-0249 draws the nested scene at. Filters, layers, animation, keyframes and shader
   sources added in the scene change what the model shows, live.

<a id="consequences"></a>
## Consequences
- **A texture takes everything a scene does.** Filters, masks, other sources layered over
  it, animation and a shader all reach a model's surface with no new mechanism: the slot,
  the nested scene and the source kind already existed.
- **No model edits.** The material is the one the file names, so no slot names are typed
  and the file isn't changed.
- **Base colour only.** A slot replaces the base-colour texture, so only those are listed
  and layered. Emissive, normal and other maps would need slots that replace them first.
- **One slot each.** A layered texture takes one of the model's sixteen slots.
- **A second read of the file.** A `model_texture` source reads its file again for its
  texture, and holds that texture uncompressed while it runs. The model's own textures
  are unchanged.
- **Protocol 0.221.** One field is added to `SourceSize` and to `source.size_changed`;
  older clients ignore it.
