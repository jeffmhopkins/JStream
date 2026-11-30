<!-- @doc
id = "ADR-0276"
title = "Audio devices are sources, and JTunnel audio plays like a device"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0276: Audio devices are sources, and JTunnel audio plays like a device

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

Amends [ADR-0117](0117-real-time-video-thread-model.md) decision 9 for one thread, and
[ADR-0028](0028-audio-model-v2.md)'s mixer for what it records while a collection has no
audio source. The rest of both is unchanged.

<a id="context"></a>
## Context
Three gaps in how the program hears audio, found in an audit of devices, buses and
JTunnel's audio:

- **Hidden defaults.** While a collection had no audio-only source (`audio_input`,
  `desktop_audio`, `app_audio` or `network_audio`), the program recorded the system's
  default input and what its default output plays, as it did before audio sources
  existed. No source stood for them, so the Mixer said "No audio sources" while both were
  heard on the master at unity: they could not be muted, faded, sent to a bus, given a
  filter or pointed at another device, and the first audio source the person added
  silenced both without a word.
- **No way to hear JTunnel.** A sender's audio is heard only through a `network_audio`
  source, but nothing made one: Add Source listed the kind under Other as a 1280 × 720
  video, and the JTunnel page said nothing about it, so audio could arrive and go
  nowhere.
- **Dropouts the lead can't fix.** A sender's playout held 64 frames, however long. A
  PCM frame is 96 samples at the DAW's rate: 2 ms at 48 kHz, 1 ms at 96 kHz, 0.5 ms at
  192 kHz. At 96 kHz the 64 frames are less than the default 40 ms lead plus a LAN's
  jitter, and at 192 kHz less than the lead alone, and the source's latency setting goes
  to 500 ms. A frame arriving beyond the room is taken as the stream outrunning the
  playout, so the held frames before it are concealed: steady dropouts that raising the
  latency made worse. And the receive thread, which hands each frame to the mixer as a
  capture device's thread does, ran at normal priority, where a busy machine can hold it
  past a frame's turn.

<a id="decision"></a>
## Decision
**1. The default devices are sources.** A new collection starts with two ordinary audio
sources on the master at 0 dB, heard `always`: **Microphone** (`audio_input`) and
**Desktop audio** (`desktop_audio`), each following the system's default device (an
empty `device`). The program records only what the collection's sources name: with no
audio source, it records nothing. The person adds a device as an audio source, points one
at another device in its properties, and removes one by deleting it, and the Mixer shows
everything the program hears.

**2. An older collection keeps its sound.** Collection file version 25: a version 24
file with no audio-only source gains the two sources as it loads, so it sounds as it did,
now with strips. A file with any audio-only source upgrades unchanged. An ID already
taken is skipped.

**3. JTunnel audio has a source.** Add Source offers **JTunnel audio** (`network_audio`)
with the other audio kinds, placed with no picture. The JTunnel settings page names the
collection's JTunnel audio sources, and while there is none it offers to add one.
Turning receiving on, or accepting a sender, while receiving is on and the collection
has none adds one: every setting at its default, so it records the live sender
([ADR-0221](0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)) at the
default lead. A source the person deletes is not added back until they turn receiving on
or accept a sender again.

**4. The playout has room for its lead.** A sender's playout holds at least 64 frames,
and as many as its lead and 100 ms more take in that stream's own frames, up to 4096
(500 ms and the headroom in 96-sample frames at 384 kHz). The room is made when a stream
starts (its frame length is known then) and when the lead changes, and never shrinks,
so a running stream's frames never allocate. A deterministic soak in `jstream-jtunnel`
plays 40 s of each rate and frame a sender sends, its clock drifting, with jitter up to
60% of the lead and spikes to 85%, each frame sent twice as JTunnel's redundancy does,
and requires no frame concealed or late once it plays, no discontinuity and no step in
the times handed to the mixer beyond the playout's slew.

**5. The JTunnel receive thread is scheduled as a device's is.** It registers with the
platform's audio thread priority (MMCSS "Pro Audio" on Windows), as the mixer and the
device threads do. ADR-0117 decision 9's "everything else runs at normal priority" now
excepts it.

<a id="consequences"></a>
## Consequences
- Deleting both default sources silences the microphone and desktop audio, where before
  the last audio source deleted brought them back unseen.
- A collection made by an engine before version 25 and then emptied of audio sources
  gains the two sources once, as it loads; after that they are the person's to keep or
  delete.
- The playout's memory grows with its lead and the stream's rate: about 3.6 KB a frame,
  half a megabyte for a 96 kHz sender at the default lead, at most about 15 MB for one
  sender at 384 kHz and 500 ms.
- The receive thread also joins the DAW's state messages. Raised, that work runs at audio
  priority too; MMCSS keeps a share of the CPU for other threads, and the thread already
  reads a bounded number of datagrams before it plays out what is due.
- What the soak does not cover is the real network and the real DAW: a hardware run on
  the streaming PC is still the proof that nothing drops out end to end.
