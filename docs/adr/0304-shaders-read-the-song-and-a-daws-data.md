<!-- @doc
id = "ADR-0304"
title = "Shaders read the song's position and a DAW's data"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0304: Shaders read the song's position and a DAW's data

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
The maintainer wants shaders to follow a DAW: a JTunnel sender's 32 Mods
([ADR-0181](0181-jstream-names-a-jtunnel-senders-params.md)), its tempo and beat, the notes
it plays, and so on. What reaches JStream today, and how far each gets:

- **One setting at a time.** Every shader setting is a live setting, so a value binding or
  a `data` modifier ([ADR-0178](0178-value-bindings-drive-any-number.md),
  [ADR-0171](0171-live-data-from-a-daw-drives-scenes.md)) already maps it to a Mod, any
  field of a sender's live data, a MIDI control or a channel, in one click from Map
  control. That stays the way to drive a named setting. It doesn't scale to a shader that
  wants many values: 32 Mods, or a keyboard's 128 notes, would be 160 bindings.
- **The song's position.** The render thread reads the every-input MIDI clock's beat for
  filters that move in beats ([ADR-0148](0148-a-borders-speed-in-beats.md)), but no shader
  sees it, and a DAW that sends no MIDI clock gives none. A JTunnel sender's `clock` state
  key carries the host's tempo, beats, transport and time signature about 30 times a
  second, which only data bindings read.
- **Audio.** A shader source that hears audio (ADR-0093) gets a spectrum image. A JTunnel
  sender's tracks are audio sources (ADR-0276), so a shader already hears one track.

The forces: nothing specific to one DAW or show; the render thread neither locks nor
allocates ([R-RT-003](../RULES.md#R-RT-003)); what a sender may move stays within its
switches ([ADR-0123](0123-lan-inputs-jtunnel-and-visca.md) §3, ADR-0171 decision 1); and a
shader that doesn't ask for something pays nothing for it.

<a id="decision"></a>
## Decision
1. **A DAW's clock is the engine's tempo.** When a JTunnel sender whose state JStream
   uses sends its `clock` key, the receive thread publishes it as that sender's tempo and
   the every-input tempo, as a MIDI input's clock is published: the every-input tempo
   follows one input at a time until that input's clock stops. A reading carries its
   tempo, transport, beat, how far it may run on past its beat (one timing clock for MIDI,
   0.15 s of the tempo for a DAW's clock, so one lost message doesn't stall it) and the
   quarter notes in a bar (from the time signature; 4 for MIDI clock, which carries none).
   Its beat is moved back by the sender's playout lead while it plays, so the song's
   position runs with the audio heard beside it. So everything that follows the tempo,
   `tempo.*` shared values and a border's speed in beats included, follows a DAW with no
   MIDI clock.
2. **Every shader reads the song.** A shader source's `sys` and a filter's `frame` gain
   `beat` (quarter notes since the song's start, wrapped to 3,360, a whole number of bars
   in 2/4 to 7/8), `beat_phase` and `bar_phase` (0 to 1), `bar` (whole bars), `bpm` (0
   while no clock runs) and `playing` (1 or 0), worked out in `f64` on the CPU for every
   frame and the same for every layer of it. All read 0 before any clock. It costs a few
   bytes of a uniform each draw already writes, so no shader opts in.
3. **A DAW data image, opted into.** A shader source with `daw = true` (a custom shader's
   `// @daw` line) may read the input `daw`, a 128 by 3 image like the audio one:
   - row 0: the 32 Mods (the `params` key's `values`, from whichever sender sent it
     last, 0 to 1), then pitch bend at texel 32 and channel pressure at 33;
   - row 1: by MIDI note, its held velocity in red and its hit in green: its velocity when
     it last went down, halving every 100 ms, so a struck note flashes and fades;
   - row 2: by MIDI controller, its value.

   The header gives it `daw_mod(i)`, `daw_bend()`, `daw_pressure()`, `daw_note(n)`,
   `daw_hit(n)` and `daw_cc(n)`. The MIDI comes from the bindable inputs, a JTunnel
   sender's only while "Use this sender's MIDI" is on, and the Mods only while "Use this
   sender's state" is on, as for any binding. Planning watches the 32 Mods once for every
   program that reads them (the same watch shares its cell); the render thread loads them
   and the MIDI state's atomics each frame, reads new note events from the log into a list
   made with room for the whole log, and writes the image only when it changed.
4. **What stays as it is.** Reading a Mod through the image names nothing in the DAW: only
   bindings name a slot (ADR-0181 decision 2), since a shader doesn't say what a Mod means.
   Meters, track volumes and the rest of a sender's live data stay with bindings and audio:
   a row of named fields would tie the image to one controller extension's keys. A
   filter's `frame` gets the song (decision 2) but not the image, which would need a
   binding no filter has.

<a id="consequences"></a>
## Consequences
- **Easier:** any shader pulses to the beat with no setup, from a DAW over JTunnel or any
  MIDI clock. One shader reads every Mod, note and controller without a binding each.
- **Harder:** the shader-source `System` uniform grows from 96 to 112 bytes and the filter
  `Frame` from 48 to 64; built-in passes that share the prelude write the larger size. A
  pack written for this JStream that reads `sys.beat` or `frame.beat` fails to load on an
  older one, as a pack using any newer prelude field does; older packs load unchanged.
- **Harder:** a JTunnel sender sends its clock even while stopped, so while it is
  accepted with its state on it holds the every-input tempo against a MIDI clock that
  starts later, until it stops sending. Turning its state off hands the tempo back.
- No protocol change: the settings and kinds are as before, and `daw` is a manifest field.
- **Must do:** the maintainer's hardware run checks a beat-synced shader against Bitwig's
  metronome, and Mods and notes moving a `// @daw` shader.
