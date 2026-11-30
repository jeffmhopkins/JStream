<!-- @doc
id = "CRATE-jstream-outputs"
title = "jstream-outputs"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-outputs

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-outputs/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-outputs", "docs/ARCHITECTURE.md#threading", "docs/adr/0058-youtube-sign-in-with-a-jstream-client.md", "docs/adr/0140-source-types-and-decoding-scope-v3.md"]
-->

Layer-4 stream outputs ([ARCH › Crate map](../../docs/ARCHITECTURE.md#crate-map)). The
first piece is an **RTMP and RTMPS publish client** in the `rtmp` module, written in Rust
as [ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md) requires and needed for the
generic RTMP/RTMPS output of [ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md). The
second is the **recording file sink** in the `record` module (below). The third is the
**cast output's sockets** in the `cast` module ([Cast output](#cast)). The `Output` trait
comes later. The virtual-camera output is not here: it runs in `jstream-core`'s runtime
([jstream-core › Runtime](../jstream-core/README.md#runtime)). Its JStream dependencies are `jstream-media`
(for `MediaTime` and `Packet`), the layer-2 `jstream-mux`, whose public `amf0` codec
and `flv::to_ms` conversion the client uses, and whose `fmp4` muxer the recorder
uses, and the layer-0 `jstream-cast`, whose formats and sender session the `cast` module
moves bytes for. Its third-party dependencies are `thiserror`, `tracing` for logging
([R-RS-005](../../docs/RULES.md#R-RS-005)), and for TLS `rustls` (with the `ring` provider, per
[R-DEP-006](../../docs/RULES.md#R-DEP-006)) and `rustls-native-certs`, and `getrandom` for
the cast stream's random path. Tests also use `rcgen` to generate certificates and
`serde_json` to read a fake Cast device's messages.

**What the client does.** The RTMP layer only carries bytes: callers hand it
already-built FLV tag bodies and millisecond timestamps. Building those bodies (FLV
muxing, AVCC conversion, `onMetaData`) is `jstream-mux`'s job.

- **Handshake** (`handshake`): the simple, unsigned C0/C1/C2 ↔ S0/S1/S2 exchange. C1 has
  a zero time and version field and pseudo-random filler; C2 echoes S1; S0 must be
  version 3. S2 is read but not compared with C1, since servers differ in what they echo.
- **Chunk stream** (`chunk`): a pure, I/O-free encoder and decoder. The encoder picks the
  smallest header type (0–3) the previous message on the same chunk stream allows; it
  never follows a type-0 header with a type-3 one, whose implied delta peers read
  differently. Timestamps and deltas at or above `0xFFFFFF` go in the extended field,
  repeated on every continuation chunk. The decoder consumes only complete chunks, so a
  read may split input anywhere, and caps incoming messages at 1 MiB and partial data at
  8 MiB so a hostile server can't exhaust memory.
- **Protocol control** (`publisher`): the client sends Set Chunk Size (4096 by default)
  before `connect`; applies the server's Set Chunk Size and Abort; acknowledges each
  Window Acknowledgement Size worth of received bytes; answers Set Peer Bandwidth with
  its own Window Acknowledgement Size; and answers User Control ping requests.
- **Commands** (`publisher`): `connect` (`app`, `type`, `flashVer`, `tcUrl`), then
  `releaseStream`, `FCPublish`, `createStream`, and `publish(key, "live")` on the new
  stream. `_error` to `connect`, `createStream` or `publish`, or an `onStatus` of level
  `error`, becomes `RtmpError::Rejected` with the server's code (for example
  `NetStream.Publish.BadName`). Publishing has started once `NetStream.Publish.Start`
  arrives. `finish` sends `FCUnpublish` and `deleteStream`.
- **Media** (`publisher`): `send_metadata` prefixes `@setDataFrame` to an `onMetaData`
  script-tag body, so it takes a `jstream-mux` tag built with `MetadataStyle::File`;
  `send_video` and `send_audio` send VIDEODATA and AUDIODATA tag bodies on their own
  chunk streams. `timestamp_ms` converts a `MediaTime` with `jstream_mux::flv::to_ms`
  (rounded to nearest, as the muxer's tag timestamps are), then rejects negative times
  and wraps at 2^32.
- **Transport** (`transport`): `connect` opens TCP (Nagle off) for `rtmp://` and TLS
  over TCP for `rtmps://`, so over `rtmp://` the stream key in `publish` travels in
  the clear. That crosses the network for plain `rtmp://` to a host other than
  `localhost` or a loopback address: the engine logs a warning and `output.status`
  reports `cleartext` by `jstream-protocol`'s rule (#353, #562). `connect` returns a `Transport` (TCP or TLS inside) that implements
  `Read + Write`. TLS is rustls on the `ring` provider, TLS 1.3 and 1.2, no client
  certificate. The server name (SNI) is the URL's host, and the certificate must match
  it and chain to a root in the operating system's trust store, which
  `rustls-native-certs` loads on each `connect`. Store files it can't read and
  certificates that don't parse are skipped, but logged at `warn` (each load error, and
  the count of unparsable certificates), because an incomplete store otherwise shows up
  only as an `UnknownIssuer` handshake failure; no usable root at all is
  `RtmpError::NoRootCertificates`. The handshake completes inside
  `connect`, so certificate problems surface there as `RtmpError::Tls`; the `timeout`
  bounds each connection attempt and each handshake read and write. Timeouts on the
  returned transport are set on its TCP socket and apply through TLS: a read that times
  out in the middle of a TLS record keeps the part already read, and the next read
  resumes it. A write timeout bounds one socket write, and one large message takes
  many, each restarting it, so a peer that reads a trickle can stretch the message far
  past it. `Transport::set_write_deadline` bounds them all: before each socket write,
  over TLS too (rustls's own writes go through a socket wrapper that does this), the
  timeout is cut to the time left, and past the deadline a write fails with `TimedOut`
  (#138). Each socket write then sends at most 16 KiB, because on macOS and the BSDs a
  write's timeout restarts whenever the peer frees buffer space. `Transport::shutdown` sends TLS `close_notify` before closing the socket, bounded
  by the write deadline like any other write (#209), and shuts the socket down even
  when that fails (#236). It shuts down only the sending side, so the server sees a FIN
  and its reply stays readable; the drop closes the rest. Shut down both ways, Windows
  aborts the connection when the server's data (TLS 1.3 session tickets, say) sits
  unread (#243).
- **URLs and keys** (`url`): `rtmp(s)://host[:port]/app[/...]`, with the whole path as the
  application name and the stream key separate. `StreamKey` prints as `***`, and no error
  carries the key or the URL ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). The server's
  status code and description are untrusted text, so `RtmpError::Rejected` replaces any
  echo of the key in them with `***`, then cuts each to 512 characters and replaces
  control characters with spaces, so a server can't forge log lines or flood the
  errors an agent reads.
- **Reconnect** (`reconnect`): `ReconnectingPublisher` wraps a published session and a
  `Connector`, the function that opens and publishes a replacement (`rtmp_connector`
  for TCP and TLS, built on `connect_publisher`). A send or `poll` that fails because
  the link is gone (a write that fails or times out, a read error, the server
  closing, an error status) drops the session and starts an outage; errors in the caller's input
  (`PayloadSize`, timestamps) are returned and leave the link alone. Attempts follow
  `ReconnectPolicy`: the wait before attempt *n* is `min(1 s × 2ⁿ, 30 s)` scaled by a
  random factor in [0.5, 1] ("equal jitter", so outputs that lost the same ingest
  don't retry in step, while each wait keeps a floor). It gives up when the next
  attempt would start more than 5 minutes after the loss (or after `max_attempts`, no
  limit by default). Five minutes rides out a router restart or a network change, and
  still tells the operator within minutes that the stream is down rather than
  retrying silently; with the 30 s cap, a recovered network is used again within
  30 s. A session that drops again within 30 s of reconnecting continues the same
  outage (attempt count, backoff step, start time), so a server that accepts and
  then drops at once can't keep it retrying forever at the shortest wait. Each
  attempt runs on its own short-lived thread, one at a time, and every call only
  checks whether one has finished or is due, so the caller's thread never waits for
  a reconnect. While the link is down, media is dropped and counted (`ReconnectStats`),
  never queued ([R-RT-004](../../docs/RULES.md#R-RT-004)). The last `onMetaData`, video
  sequence header (AVC, or the enhanced RTMP `SequenceStart` of HEVC and AV1; never an
  end of sequence) and AAC sequence header are kept as they pass through. After a
  reconnect, video and audio are dropped (and counted) until the next video keyframe
  (coded frames only: an AVC or enhanced RTMP end-of-sequence tag is not one);
  `onMetaData` and the video sequence header go out just before it, and the AAC
  sequence header just before the next audio packet, each at that packet's
  timestamp. An audio-only stream resumes at once. Timestamps continue from the lost
  session. `state()` is `Active`, `Reconnecting` or `Failed`, which a host maps onto
  its output states. Once a session has dropped again within 30 s of reconnecting,
  the next one stays `Reconnecting` until it has been up for 30 s: a server that keeps
  accepting and then dropping the stream (an ingest that can't decode it) is not
  live, though packets reach it meanwhile. The reconnect log's `outage` is the gap
  just ended, and `unstable_for` the time since the outage began; only giving up is an error (`RtmpError::ReconnectGaveUp`). The
  backoff reads time through an injectable `Clock`. `connect_publisher` reads with
  the connect timeout until publishing has started and only then shortens the read
  timeout for polling, so the publish replies aren't cut off by the polling timeout.
  Logs carry only `RtmpError` text, never the key ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
  `jstream-core`'s `RtmpPublish` wraps it, with `rtmp_connector` and the default
  policy, so a live output goes `reconnecting` on a lost connection and fails only
  when it gives up.
- **AMF0:** commands are encoded and server replies decoded with `jstream-mux`'s
  `amf0::Amf0Value`, the same codec that writes FLV script tags. Its decoder treats
  server input as untrusted (nesting limit, no allocation from claimed counts). Its
  errors reach callers as `RtmpError::Amf0`, with the `MuxError` as the source.

**What the recorder does.** `record::Recorder` takes the encoded packets an output
receives from `jstream-encode` (H.264 or HEVC in Annex B, or AV1 OBUs, and raw AAC, the
same packets the RTMP path builds its FLV tags from) and writes fragmented MP4 with `jstream-mux`'s
`Fmp4Muxer`, which starts a fragment at every video keyframe (every second for
audio-only).

- **Temporary name, moved on finish:** a recording to `show.mp4` is written to
  `show.mp4.part` in the same directory (so the move stays on one file system), and
  `finish` writes the last fragment, syncs, closes the file and moves it there. A file at
  the destination is therefore a finished recording (or, after a crash during the
  fallback below, an empty placeholder). Nothing is overwritten: an
  existing destination or `.part` file (a recording a crash left behind) is
  `RecordError::Exists`, checked on create and enforced atomically on finish. `std`
  has no rename-without-replace, so `finish` hard links the `.part` file to the
  destination (which fails if anything is there, however late it appeared) and then
  removes the `.part` name. On a file system without hard links (FAT, exFAT) it
  instead creates the destination exclusively as an empty placeholder and renames over
  that; a crash between the two steps leaves an empty destination beside the complete
  `.part` file.
- **A new file each start** (`record::new_recording_in`,
  [ADR-0262](../../docs/adr/0262-a-recording-output-records-into-a-folder.md)): a folder
  recording output's start names its file in its folder, which it makes with any missing
  parent: `JStream_<stamp>.mp4` (`record::recording_name`, `record::RECORDING_PREFIX`),
  with the start's local date and time as the caller gives it, then `_2` to `_99` when
  that name or its `.part` name is taken. `Recorder::create` checks again, so a file made
  in between fails that start rather than being replaced.
- **Crash safety:** each fragment is written as one buffer and then synced
  (`sync_data`), so a crash or power loss loses at most the fragment being built, and
  the `.part` file is readable up to its last complete fragment. Dropping a recorder
  without `finish` leaves the `.part` file as a crash would.
- **Errors** (`RecordError`): a full disk or quota is `DiskFull`, any other write or
  sync failure `Write`, each with the `.part` path. Either ends the recording, because
  the muxer has already moved past the segment that failed; later calls return `Ended`,
  and the `.part` file keeps every completed fragment. A packet the muxer rejects (a
  timestamp going backwards, a first video packet that isn't a keyframe) is `Packet`:
  nothing is written and the recording carries on. `ends_recording` tells them apart.
  `finish` can also fail with `Finish` (audio buffered but no keyframe ever gave the file
  its AVC configuration), `Exists` or `Rename`, keeping the `.part` file in each case.
- **Threading:** the recorder blocks on the disk, so like the RTMP client it runs on its
  output's own thread, fed through a bounded queue that drops and counts packets under
  overload ([R-RT-004](../../docs/RULES.md#R-RT-004)). The protocol's
  `Record { path, container }` output kind drives it from `jstream-core`'s output
  thread, which opens it on `output.start` and finishes it on `output.stop`.

**Why blocking I/O over `Read + Write`.** [ARCH › Threads](../../docs/ARCHITECTURE.md#threading)
puts network outputs on the control plane, whose rules allow allocating and waiting.
A blocking client over a generic byte stream fits there without tying this crate to an
async runtime: the output runs on its own thread (a `std` thread, or tokio's
`spawn_blocking`), so a slow ingest server never stalls the control runtime, and the
same code runs over TCP, TLS, or the in-memory pipes the tests use. The session needs
only one thread: `poll_incoming` reads what the server has sent without waiting, given a
transport with a short read timeout (over TLS too, see Transport above). Only a
reconnect attempt, which blocks for up to its connect timeouts, runs on a thread of
its own, so the output thread keeps dropping and counting media meanwhile. The `Output`
layer will feed it from the encoder fan-out through a bounded queue that drops and
counts packets under overload ([R-RT-004](../../docs/RULES.md#R-RT-004)); that queue is
not part of this client.

**Why the OS trust store.** The usual compiled-in root set, `webpki-roots` (Mozilla's
CA list), is licensed CDLA-Permissive-2.0, which is not on the `deny.toml` allow list
([R-DEP-001](../../docs/RULES.md#R-DEP-001)). `rustls-native-certs` reads the platform's
store instead (the current user's `ROOT` store through `schannel` on Windows, the
Security framework on macOS, the OpenSSL-style bundle on Linux) and compiles no C. The
trade-off: on Windows the local `ROOT` store is filled on demand by Windows Update, so a
root no Windows program has needed yet may be missing (see
[Open questions](#open-questions)).

**Not yet:** enhanced RTMP (HEVC/AV1) end to end (`connect` doesn't advertise a
`fourCcList`; the reconnect resync already understands enhanced tags), AMF3 payloads,
and the signed ("complex") handshake.

**Tests** are hermetic ([R-TEST-004](../../docs/RULES.md#R-TEST-004)): exact handshake
and chunk bytes, chunking across chunk-size boundaries, extended timestamps, and full
publish sessions against fake servers over in-memory pipes, which check the order of
every message the client sends. One sends a `jstream-mux` `onMetaData` tag and checks
that exactly one `@setDataFrame` prefix reaches the wire. TLS tests run an in-process
rustls server on loopback TCP with a CA and server certificate that `rcgen` generates
for the test, and a client that trusts only that CA: a round trip over TLS 1.3 and 1.2,
a full publish session, a read timeout that splits a TLS record during `poll_incoming`,
a handshake timeout, a write deadline bounding a large write and a shutdown's
`close_notify`, the server's reply staying readable after a shutdown, and refusal of a certificate for another host or from an untrusted
CA. Reconnect tests drive a clock the test advances by hand: a fake server on loopback
TCP that hangs up mid-stream, after which the test checks the wait before the first
attempt, the drop counts, the re-sent headers and the resume at the keyframe on the
second connection, and the state sequence; a write that fails over an in-memory pipe
(the failed packet counted, audio-only resuming at once); giving up after
`max_attempts` and at the outage limit; a session that drops again at once
continuing its outage, and one that stayed up starting a new one; a session that
dropped soon after reconnecting reporting `Reconnecting` until it has been up for 30 s; an HEVC and an AV1
stream of enhanced RTMP tags, and an AVC stream, re-sending their sequence header and
resuming at the keyframe after a drop, with an end of sequence dropped rather than
kept as the header or taken as the keyframe.
Nothing contacts a
real ingest server or reads the OS trust store. AMF0 tests live
in `jstream-mux`. Recorder tests write to a directory under the system temp dir:
the finished file matches `Fmp4Writer`'s output byte for byte, with the AVC
configuration given or taken from the stream; after every packet the `.part` file is
exactly the segments completed so far, and stays so when the recorder is dropped; an
existing destination or `.part` file is refused, also at finish, where both the
hard-link move and its placeholder fallback leave a destination created just before
them untouched (on Unix, a dangling symlink at the destination, which an existence
check misses, stands in for a file that appears after the check, so the race is
tested deterministically); a rejected packet leaves the recording going. A writer
that fails on demand checks that a full disk is `DiskFull` and other write or sync failures `Write`, that each ends the recording, and
that every fragment is synced.

<a id="cast"></a>
## Cast output
<!-- @section
covers = ["crates/jstream-outputs/src/cast/**"]
depends_on = ["docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md", "docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md", "crates/jstream-cast/README.md#purpose"]
-->

The `cast` module is the I/O for the cast output
([ADR-0282](../../docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)), within
the posture [ADR-0281](../../docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md) set.
The formats and the sender session are `jstream-cast`'s
([jstream-cast › Purpose](../jstream-cast/README.md#purpose)). Everything runs on plain
threads with blocking sockets, as the RTMP client does.

- `discover`: `scan` sends the one-shot `_googlecast._tcp` query from an ordinary UDP
  port once a second until its timeout and returns the devices that answered, one per
  ID, sorted by name; `find` returns as soon as the device with a given ID answers, or
  `CastError::NotFound`. A failed send (no route to the group) finds nothing rather than
  failing.
- `server`: `MediaServer::start(bind, device, window)` makes the 128-bit token, binds a
  listener on `bind` with a system-picked port and serves the shared `LiveWindow` on a
  thread until it is dropped. A connection from any address but `device` is closed
  unread; at most 8 are served at once, each on its own thread with a 15 s read and
  write timeout. A request head (at most 8 KiB) must be HTTP/1.1 or 1.0 `GET` or `HEAD`
  with exactly one `Host`, naming the server's own address and port, and no body, under
  `/<token>/`; it is answered with 200 and the window's body (`Cache-Control: no-cache`,
  `Access-Control-Allow-Origin: *`), or 400, 404 or 405 with nothing from the stream,
  which also closes the connection. 200s keep the connection alive unless the request
  says `close` or is HTTP/1.0 without `keep-alive`. `playlist_url` is the URL to hand
  the device. `local_addr_toward` is the engine's address on the route to the device,
  found by connecting a UDP socket, which sends nothing.
- `channel`: `CastLink::open` connects TCP to the device (5 s), runs the TLS handshake
  (rustls on `ring`, TLS 1.3 or 1.2) with a verifier that accepts the device's
  certificate unchecked but verifies the handshake signature with it, sends the
  session's `CONNECT` and `LAUNCH`, and leaves a thread reading the channel in 250 ms
  slices, handing each message to the `Session`, ticking it, and writing what it
  returns; `set_media_ready` passes on to the session that the stream has segments, so it
  sends the `LOAD`. The thread ends when the session ends, when the device closes or the channel
  fails (`EndReason::Closed`), or on `stop`, which sends the session's `STOP` and
  `CLOSE`s and a TLS close before it joins. `state` is the session's state as last
  seen. A test runs the whole cast against a fake device: a TLS server with an `rcgen`
  certificate that launches the app and plays on `LOAD`.

<a id="open-questions"></a>
## Open questions
<!-- @section
-->

- **Root certificates:** the OS store through `rustls-native-certs` works without a
  license change, but on Windows it can miss a root that Windows has not fetched yet.
  Alternatives: `rustls-platform-verifier` (the OS verifier itself, which also fetches
  missing roots and checks revocation; more dependencies), or allowing
  CDLA-Permissive-2.0 so `webpki-roots` can be compiled in (an R-DEP-001 change, the
  maintainer's call).
- **Reconnect timestamps:** a resumed session continues the old timestamps rather
  than starting again near 0. Whether YouTube (and other ingests) accept that on a
  new connection has not been checked against a live ingest; rebasing would need the
  offset applied to every later tag.
- **Retrying rejections:** every failure is retried, including a `publish` rejection
  on reconnect (for example a key revoked meanwhile), which then fails only at the
  outage limit. A server that rejects a reconnect while the previous session still
  holds the key is the reason not to fail fast; which codes are final is not known.
- **Resume latency:** after a reconnect, video waits for the encoder's next keyframe
  (up to one keyframe interval). A keyframe request would shorten that; see
  [jstream-encode › Open questions](../jstream-encode/README.md#open-questions).
- **Threading:** whether [ARCH › Threads](../../docs/ARCHITECTURE.md#threading) should
  list "one blocking thread per network output" explicitly once the `Output` layer lands.
