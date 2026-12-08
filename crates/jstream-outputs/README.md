# jstream-outputs

<a id="purpose"></a>
## Purpose

Stream outputs: the RTMP and RTMPS publish client with reconnect, the recording file sink,
and the cast output's sockets. Layer 4. Each runs blocking I/O on a thread of its own, so
a slow server, disk or device never stalls the engine, and none of them builds media: FLV
tags and fMP4 fragments come from `jstream-mux`, the cast formats and sender session from
`jstream-cast`. It must never put a stream key in an error or a log line
([R-SEC-001](../../docs/RULES.md#R-SEC-001)), never queue media without bound
([R-RT-004](../../docs/RULES.md#R-RT-004)), and never overwrite a file. The
virtual-camera output is not here: it runs in `jstream-core`'s runtime.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The crate docs: why blocking I/O over `Read + Write` |
| `rtmp/url.rs` | `RtmpUrl`, `StreamKey` (prints as `***`) |
| `rtmp/transport.rs` | `connect`: TCP or TLS (rustls on `aws-lc-rs`, the OS trust store), write deadlines, `shutdown` |
| `rtmp/handshake.rs` | The simple, unsigned RTMP handshake |
| `rtmp/chunk.rs` | The chunk stream's encoder and decoder, pure and I/O-free |
| `rtmp/publisher.rs` | `RtmpPublisher`: protocol control, `connect` to `publish`, media messages; cleans the server's untrusted status text |
| `rtmp/reconnect.rs` | `ReconnectingPublisher`, `ReconnectPolicy`: backoff, cached headers, resume at a keyframe |
| `rtmp/error.rs` | `RtmpError` |
| `record/recorder.rs` | `Recorder`: fMP4 to a `.part` file, synced per fragment, moved into place on finish |
| `record/folder.rs` | `new_recording_in`: a new, timestamped name in a folder for each start |
| `record/error.rs` | `RecordError` |
| `cast/discover.rs` | The one-shot mDNS scan for Cast devices |
| `cast/server.rs` | `MediaServer`: the live HLS window, served only to the device |
| `cast/channel.rs` | `CastLink`: the TLS control channel to the device, on its own thread |

`cargo doc -p jstream-outputs --open` has the behaviour of each piece.

<a id="invariants"></a>
## Invariants

- No error, log line or `Debug` output carries the stream key or the URL that holds it
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). A server's status text is untrusted: any
  echo of the key becomes `***`, and it is cut short and stripped of control characters.
- RTMPS checks the server's certificate against the OS trust store and the URL's host.
- While the link is down, media is dropped and counted, never queued
  ([R-RT-004](../../docs/RULES.md#R-RT-004)); the caller's thread never waits for a
  reconnect.
- The chunk decoder caps a message at 1 MiB and partial data at 8 MiB.
- A recording never replaces a file: an existing destination or `.part` file is refused,
  on create and again, atomically, on finish. A file at the destination is a finished
  recording.
- The cast media server exists only while a cast is live, answers only the device's
  address, and serves one stream under a fresh 128-bit random path; discovery queries
  and never announces ([D-035](../../docs/DECISIONS.md#D-035),
  [security model › cast](../../docs/SECURITY-MODEL.md#cast)).

<a id="testing"></a>
## Testing

`cargo test -p jstream-outputs`. Hermetic ([R-TEST-004](../../docs/RULES.md#R-TEST-004)):
nothing contacts a real ingest server or Cast device, or reads the OS trust store.

- RTMP sessions run against fake servers over in-memory pipes (`rtmp/test_util.rs`) and
  check exact bytes and the order of every message. TLS tests run an in-process rustls
  server on loopback with certificates `rcgen` makes for the test.
- Reconnect tests drive a clock the test advances by hand, against a server that hangs up
  mid-stream.
- Recorder tests write under the system temp dir, and use a writer that fails on demand
  for the disk-full and write-error paths. On Unix a dangling symlink stands in for a
  file that appears after the existence check, so the finish race is tested
  deterministically.
- The cast test runs a whole cast against a fake device: a TLS server that launches the
  app and plays on `LOAD`.

AMF0 is tested in `jstream-mux`.

<a id="pitfalls"></a>
## Pitfalls

- On Windows the OS trust store fills on demand, so a root no Windows program has needed
  yet may be missing: an `UnknownIssuer` handshake failure. `rustls-platform-verifier`, or
  allowing `webpki-roots`' licence (the maintainer's call), would fix it.
- On macOS and the BSDs a write timeout restarts whenever the peer frees buffer space, so
  a write deadline bounds a large message, and each socket write sends at most 16 KiB.
- `Transport::shutdown` shuts down only the sending side: shut down both ways, Windows
  aborts the connection when the server's data sits unread.
- A resumed RTMP session continues the old timestamps. Whether every ingest accepts that
  on a new connection is not checked against a live one.
- Every failure is retried until the outage limit, a `publish` rejection included, since
  a server may reject a reconnect while the old session still holds the key.
- After a reconnect, video waits for the encoder's next keyframe.
- On a file system without hard links (FAT, exFAT), finishing a recording creates an empty
  placeholder and renames over it; a crash between the two leaves an empty destination
  beside the complete `.part` file.
- Not built: the `Output` trait, enhanced RTMP (HEVC and AV1) advertised in `connect`,
  AMF3, and the signed RTMP handshake.
