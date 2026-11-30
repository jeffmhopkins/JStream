<!-- @doc
id = "ADR-0292"
title = "A cast buffers two-second segments at full rate"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0292: A cast buffers two-second segments at full rate

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0282](0282-cast-output-plays-live-hls-on-the-default-media-receiver.md) §3 gave a cast
output with no encoder profile a 1 s keyframe interval, so 1 s segments, to keep the
delay at about 4 to 6 s. The playlist lists 4 segments, so the Default Media Receiver has
at most about 4 s of video in hand.

On the maintainer's network, a cast of a screen capture to a TV over Wi-Fi buffered
again and again at the start, then every so often. The PC sent a flat 8 Mbps the whole
time. The link to the TV was what dipped: pings averaged 46 ms and spiked to about
116 ms. A dip of a second or two empties a 4 s buffer.

The maintainer wants the picture quality kept, and accepts a longer delay for a TV
watch. A lower rate, or adaptive bitrate with several encodes, would give up quality or
cost encoder sessions. A longer segment keeps the rate and buys buffer.

<a id="decision"></a>
## Decision
This amends ADR-0282 §3 for the default only:

1. A cast output with no encoder profile encodes H.264 at a **constant 8 Mbps with a
   keyframe every 2 s**, so 2 s segments. The playlist still lists 4, so the receiver
   can hold about 8 s.
2. The device is told to load the stream once the window holds a **full playlist**,
   not after two segments, so it starts with that buffer in hand.

Everything else in ADR-0282 stands. A profile picked for the output still sets its own
keyframe interval, so a shorter delay, or a longer buffer, stays one setting away.

<a id="consequences"></a>
## Consequences
- The TV shows the program about 6 to 10 s late, up from about 4 to 6 s. That suits the
  second screen in the room the cast output was made for.
- A start waits about 8 s of encoding before the load. The receiver app's own launch
  takes 7 to 12 s on the TVs tested, so a start is little slower.
- Short network dips no longer stall the picture. A link that can't carry 8 Mbps at all
  still stalls; picking a profile with a lower rate is the fix there.
