<!-- @doc
id = "ADR-0282"
title = "The cast output plays live HLS on the Default Media Receiver"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0282: The cast output plays live HLS on the Default Media Receiver

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
The maintainer asked for an output that plays the live program on a Google Cast device on
the local network, picked in Settings. [ADR-0281](0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md)
settled the security posture: a media server that opens only while the output is live and
admits only the device, and a Cast control channel over TLS without a certificate check.
This ADR settles the rest: which receiver plays the stream, in what format, with what
codecs and latency, how a device is picked, and where the code lives.

A Cast sender launches a receiver app on the device and hands it a URL. The choices:

- **Default Media Receiver** (app `CC1AD845`): on every Cast device, needs no
  registration. It plays HLS, DASH and progressive MP4 from a URL.
- **A registered custom receiver**: a web page JStream would host over HTTPS, registered
  with Google's Cast developer console, which costs a fee. It could play lower-latency
  formats (WebRTC, or low-latency HLS with a tuned player), but spending is the
  maintainer's call, and hosting a page is a service JStream doesn't run.

Within the Default Media Receiver, HLS is the format it plays live most reliably. A
never-ending progressive MP4 has no way to recover from a stall or to skip ahead to live
after one, and DASH adds a manifest format JStream doesn't otherwise need. HLS with fMP4
segments reuses `jstream-mux`'s fMP4 muxer, which the recorder already uses, one fragment
per video keyframe.

HLS latency is mostly segment length times how many segments the player buffers before it
starts (about three). Short segments mean frequent keyframes, which cost bitrate.

<a id="decision"></a>
## Decision
1. **Receiver.** The output launches the Default Media Receiver and loads the stream
   with `streamType: LIVE`, `contentType: application/x-mpegURL`, and
   `hlsSegmentFormat` and `hlsVideoSegmentFormat` set to `fmp4`. No custom receiver is
   registered. One that would lower latency is a later decision.
2. **Stream.** Live HLS, version 7: an init segment and one fMP4 media segment per video
   keyframe, from `jstream-mux`'s muxer. The playlist lists the newest 4 segments, and
   each stays fetchable for 4 more after it leaves.
3. **Codecs and latency.** H.264 and AAC-LC from the output's encoder profile, the same
   encoders and the same codecs the RTMP and record outputs use, so no new codec or
   licence is involved. A cast output's default profile is H.264 at the canvas size up to
   1920×1080, 30 fps, with a 1 s keyframe interval, and AAC-LC stereo at 48 kHz. With 1 s
   segments the device shows the program about 4 to 6 s late. A longer keyframe interval
   on a shared profile makes segments, and the delay, longer. HEVC and AV1 aren't offered,
   because Cast devices differ in what they decode.
4. **Picking a device.** The output kind names the device by the TXT `id` its mDNS answer
   carries, which survives a change of address or name, and keeps the name it had when it
   was picked, for display. Settings lists the devices that answer a scan, and picking
   one sets the output's device. Each start asks mDNS for that ID again and casts to the
   address it answers from. A start fails with `action_failed` when the device doesn't
   answer within 3 s.
5. **Ending.** `output.stop` stops the receiver app, so the device goes back to its idle
   screen, and closes the media server. A cast that ends on the device's side (the
   channel closes or goes silent, someone else casts to it, or playback fails) ends the
   output with the reason in `output.status`, as a failed RTMP publish does.
6. **Code.** The pieces without I/O (Cast framing, the sender session, the mDNS records,
   the HLS window) are a new layer-0 crate, `jstream-cast`, so they are tested and fuzzed
   without a device. The sockets (the TLS channel, the media server, the mDNS query) are
   a `cast` module in `jstream-outputs`, next to the RTMP client. The output kind and the
   device list are protocol additions with a version bump, and the engine wires them up
   like the other outputs.

<a id="consequences"></a>
## Consequences
- Any Cast device plays the program with no setup beyond picking it, at a few seconds'
  delay. That suits a second screen in the room, not a monitor to run a show from.
- The pieces land in steps: this crate first, then the sockets, then the protocol, engine
  and Settings, then a run against a real device on the maintainer's network.
- A lower-latency path (a registered receiver, or low-latency HLS once the Default Media
  Receiver plays it live) would be a new ADR and keeps the pairing and the session.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
