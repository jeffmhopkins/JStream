# jstream-cast

<a id="purpose"></a>
## Purpose

The sender side of the cast output, which plays the live program on a Google Cast device
on the local network. The engine finds the device with mDNS, opens the Cast control
channel, launches the Default Media Receiver and hands it the URL of a live HLS stream the
engine serves, once the device has proved it is a Cast device. This crate is every piece
of that which isn't a socket or crypto, so the engine's
cast thread, the tests and the fuzzer drive the same code. It is layer 0 and must never
open a socket or start a thread; its one dependency is `serde_json`.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | The crate root, with a worked example |
| `src/frame.rs` | The Cast v2 `CastMessage` protobuf, its length-prefixed framing, and `FrameReader` |
| `src/session.rs` | `Session`: connect, launch, load, heartbeat, stop, and why a cast ended |
| `src/auth.rs`, `src/auth/` | Cast device authentication: the challenge, the answer, the X.509 chain check against Google's embedded Cast roots (`auth/roots/`), and test certificates (`auth/testdata/`) |
| `src/dnssd.rs` | The mDNS query for `_googlecast._tcp`, and the `Device`s an answer names |
| `src/hls.rs` | `LiveWindow`: the live playlist over fMP4 segments and the bodies the media server answers with |

<a id="invariants"></a>
## Invariants

- Input from the network is bounded before it is read: a frame over 64 KiB is refused
  from its length prefix, name compression is followed a bounded number of steps, and a
  message declaring more than 256 records is refused unread
  ([R-SEC-005](../../docs/RULES.md#R-SEC-005)).
- JStream announces nothing on mDNS for casting; it only queries.
- Nothing is sent to a device before it passes device authentication. Signatures are
  checked by the caller's function, so the crate holds no crypto.
- The session never loads the stream before it has segments, so a device never fetches
  an empty playlist.
- The parsers are fuzzed: the `cast` target in `fuzz/`.

<a id="testing"></a>
## Testing

`cargo test -p jstream-cast`. Nothing needs a device: the tests drive the session with
messages. To fuzz, see [fuzz/README.md](../../fuzz/README.md).
