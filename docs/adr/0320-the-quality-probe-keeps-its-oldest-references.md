<!-- @doc
id = "ADR-0320"
title = "The quality probe keeps its oldest references"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0320: The quality probe keeps its oldest references

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0145](0145-the-quality-probe-reads-back-the-compositor.md) decision 2 meets each
decoded picture with its reference frame by `pts`, and lets go of either after 16 frames
without a partner. That assumes the decoder gives a picture back within 16 frames of its
packet.

Media Foundation's H.264 decoder, outside low-latency mode, holds about 38 pictures
before the first comes out. On the Radeon 780M PC every `quality.probe` of an H.264
output, on the hardware and the software encoder alike, failed with 0 of 3 frames: the
newest decoded pictures were a steady 1.2 s (36 to 38 frames at 30 fps) behind the
newest references, so each reference had been let go before its picture came (#2046).
Holding enough references to cover that (over a second of full-size frames) costs
hundreds of MB at 1080p60.

<a id="decision"></a>
## Decision
1. **The oldest references wait.** At most 16 references wait for their pictures, as
   before, but they are the oldest ones: once 16 wait, a newer reference isn't kept. The
   pictures keep the newest 16, as before.
2. **A missed reference goes.** When a picture is decoded, the references older than it
   have missed their pictures (the decoder gives pictures in order) and go, making room
   for newer ones; a reference older than a picture already decoded isn't kept.
3. **A timeout says what it got.** A probe that times out names how many packets,
   decoded pictures and references it got, and the times still unmatched on each side.

This amends [ADR-0145](0145-the-quality-probe-reads-back-the-compositor.md) decision 2,
where either side is let go after 16 frames without a partner.

<a id="consequences"></a>
## Consequences
- A decoder any number of frames behind still meets its references: the first 16 wait
  for it, and if the stream's keyframe comes after them, the first picture clears them
  and the next 16 wait.
- Memory stays at 16 references and 16 pictures.
- A probe now waits for the decoder's delay before its first measurement (1.2 s on
  Windows), well inside its 10 s.
