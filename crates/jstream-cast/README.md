<!-- @doc
id = "CRATE-jstream-cast"
title = "jstream-cast"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-cast

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-cast/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-cast", "docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md", "docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md"]
-->

Layer-0 crate for the cast output, which plays the live program on a Google Cast device
(a Chromecast, or a TV with Cast built in) on the local network
([ADR-0282](../../docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)).
It is the sender side without I/O: no sockets and no threads, so the engine's cast
thread and the tests drive the same code. Its one dependency is `serde_json`, for the
channel's JSON payloads.

- `frame`: the Cast v2 `CastMessage` protobuf (protocol version, source and destination
  IDs, namespace, and a UTF-8 or binary payload), written and read by hand, with the
  4-byte big-endian length in front. Unknown fields are skipped; a message over 64 KiB
  is refused from its length prefix, before it is read. `FrameReader` takes the stream
  split anywhere and yields whole messages.
- `session`: the sender's `Session`. `start` sends `CONNECT` and `LAUNCH` of the Default
  Media Receiver (`CC1AD845`); the `RECEIVER_STATUS` that lists the app gives its
  transport ID, and the session sends `CONNECT` there, then, once `set_media_ready` says
  the stream has segments (so the device never fetches an empty playlist), `LOAD` of the
  stream URL as a `LIVE` HLS stream of fMP4 segments. `MEDIA_STATUS` `PLAYING` or `BUFFERING` is playing.
  It answers `PING` with `PONG`, pings every 5 s, and fails a channel silent for 15 s, or
  a launch and load that take over 20 s. `stop` sends `STOP` for the receiver session and
  `CLOSE`. A cast also ends when the device closes the channel, when the launch or load
  fails (`LAUNCH_ERROR`, `LOAD_FAILED` and the like for its own request, or an `IDLE`
  with reason `ERROR`), and when the app leaves the device's status or comes back with
  another session ID, which is someone else casting to it. Messages addressed to other
  senders, and payloads that aren't JSON, are ignored.
- `dnssd`: the one-shot mDNS PTR query for `_googlecast._tcp.local`, sent from an
  ordinary port so devices answer it directly (JStream announces nothing,
  [ADR-0281](../../docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md)),
  and `parse_answer`, which reads a response's PTR, SRV, TXT and A records into
  `Device`s: the TXT `id` (what an output is paired to), `fn` (the name the person gave
  it) and `md` (its model), each cut to 128 bytes, and the address from the A record or
  the datagram's source. Name compression is followed at most 128 steps, and a message
  declaring more than 256 records is refused unread.
- `hls`: `LiveWindow`, the live stream the media server serves. It holds the init
  segment and the newest media segments with their durations; `playlist` is HLS version
  7 with `EXT-X-MAP`, the newest `listed` segments (at least 3) and a target duration
  covering the longest of them. A segment stays fetchable for as many segments again
  after it leaves the playlist. A new init segment drops the held segments and marks the
  next one with `EXT-X-DISCONTINUITY` (counted by `EXT-X-DISCONTINUITY-SEQUENCE` once it
  scrolls out). `get` maps `live.m3u8`, `init.mp4` and `seg<N>.m4s` to their bodies,
  reference-counted, and everything else to `None` (a 404).
