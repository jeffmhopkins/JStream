<!-- @doc
id = "ADR-0302"
title = "A shader library in the shader editor"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0302: A shader library in the shader editor

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
The custom shader editor writes a video filter from Add filter (#1232) and a shader source
from Add source ([ADR-0135](0135-a-shader-source-from-add-source.md)). Both start from a
short template, so a person who wants a common look (a colour grade, a chroma key, a CRT, a
blur) or a generative picture (plasma, a starfield, a raymarched scene, a spectrum) writes it
from nothing or pastes it from elsewhere, where its licence is unknown. There is also nowhere
to keep a shader of one's own to start the next one from, other than a pack that stays a kind.

The library has to answer four questions: where the built-in shaders live, how a person
picks one, where the person's own shaders are kept, and how an audio shader is told what to
hear.

**Tier.** Agent tier under [ADR-0043](0043-narrow-maintainer-tier.md) and R-GOV-005. It adds
a client feature over the pack format and the `pack.*` calls ADR-0093 and ADR-0097 accepted.
It changes no protocol message and no compatibility promise, and every built-in shader is
original work under the project's licence.

<a id="decision"></a>
## Decision
1. **The built-in shaders ship in the UI.** Each is one file,
   `crates/jstream-ui/shaders/library/<category>/<id>.wgsl`, written exactly as the editor
   writes a single-pass shader (its `// @name`, `// @param`, `// @size`, `// @feedback`,
   `// @audio` and `scene` lines), and one row of `shader_library::ENTRIES`. The comment
   paragraph after its `// @name` line is its description. The category says whether it
   is a filter or a source. Categories: for filters, Colour and looks, Blur and sharpen,
   Keying, Stylize, Distort, and Retro and glitch; for sources, Patterns and noise,
   Space, 3D (raymarched), Fractals, Particles, Feedback, Audio visualizers, Beat and DAW
   (shaders that follow the song and read the DAW data image,
   [ADR-0304](0304-shaders-read-the-song-and-a-daws-data.md)), Sky, Test patterns and
   Scene effects; and User, for both. Each has a preview,
   `shaders/shader-previews/<id>.png`, which trunk copies into the bundle.
2. **The editor picks from it.** The editor's header has Library…, which shows the library in
   place of the text: the categories its mode can use down the side, then User, and the
   open category's shaders as cards with their preview, name, description and what they
   need (hears audio, reads the DAW, trails, reads a scene). Picking a card puts its text in the editor,
   which writes the pack at once, so the canvas shows it; settings that keep their ID keep
   their values. Use this shader keeps it; Cancel puts back the text from before. A shader
   that is still the template, as a new one from Add filter or Add source is, opens on the
   library, where the button reads Start from the template.
3. **A person's own shaders are packs.** Save to library… in the editor's footer takes a
   name and writes the text, its `// @name` line set to that name, as a pack of its own,
   `library-<name as a-z, 0-9 and ->`, with `pack.write`. A name the library has already
   asks before it is replaced. User lists the loaded kinds of `library-*` packs of the
   editor's mode, reads one with `pack.read` when it is picked, and can delete one with
   `pack.delete`. So the library is kept on the engine's machine, in its packs folder,
   follows the person to every client, and needs no new protocol call; each saved shader
   is also a kind in Add filter or Add source. UI settings (ADR-0084) were the other
   choice, but they keep 64 values of 64 KiB for every client, which a few shaders would
   fill.
4. **An audio shader shows what it hears.** While a source's shader has a `// @audio`
   line, the editor shows a Hears picker under the text: Program mix, each bus and each
   other source with audio. It sets the source's `audio` and `audio_source` settings
   together with one `source.set_settings`, so the choice is one undo step and the two
   never disagree.
5. **Every built-in shader is checked.** `jstream-ui`'s test checks each entry's annotations
   and keeps `shaders/packs.snap`, the manifest the editor writes for each. `jstream-effects`
   loads each pack from that snapshot and draws it on the test adapter, with a made-up
   photograph for filters and scenes, made-up music for audio, a song at 120 BPM for all
   and a made-up arpeggio and Mods for the DAW data image, and fails if one draws a
   single flat colour. With `JSTREAM_LIBRARY_PREVIEWS` set it writes the previews again.

<a id="consequences"></a>
## Consequences
- No protocol change: the library uses `pack.write`, `pack.read`, `pack.list`,
  `pack.delete`, `kind.list` and `source.set_settings`.
- The built-in shaders add their text to the UI's WebAssembly (about 200 KiB) and their
  previews to the bundle (about 1.2 MiB, loaded only when shown).
- A library entry is one pass. A multi-pass shader, or one with images, stays a pack
  written by hand or by an agent.
- Adding a built-in shader is a file, a row, a blessed snapshot and a rendered preview; the
  tests say which is missing.
- A shader saved to the library and then added straight from Add filter or Add source is
  a kind of that pack: deleting it from User stops those drawing, which the delete asks
  about first.
- GLSL (Shadertoy) shaders save and load through the same calls once the editor writes
  `.glsl` passes; built-in entries are WGSL.
