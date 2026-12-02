# jstream-jtunnel

<a id="purpose"></a>
## Purpose

JTunnel's wire format. JTunnel is a CLAP plugin that sends a DAW track's audio and MIDI
over the LAN, and JStream receives it natively, with no plugin. This crate parses and
writes its packets, decodes its audio, joins its SysEx and state messages, tracks
sequence numbers, maps the sender's clock onto the media clock, holds frames until they
are due, and reads the mDNS records that find senders. It is layer 1 and must never open
a socket or start a thread, so the engine's receive thread, the tests and the fuzzer
drive the same code. It depends on `jstream-midi`, and on `rusty-opus` for Opus streams.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | The crate root and its re-exports, with a worked example |
| `src/wire.rs` | Version 2 packets: audio, subscribe, bye, state and names; frames, events and 24-bit PCM |
| `src/opus.rs` | `OpusFrames`: each Opus frame decoded once, in order |
| `src/sysex.rs` | `SysexAssembler`: whole SysEx messages from their pieces |
| `src/state.rs` | `StateAssembler`: a sender's state messages from their pieces, per key |
| `src/seq.rs` | `SeqTracker`: new, redundant, stale, restarted and lost frames |
| `src/clock.rs` | `SenderClock`: the sender's clock against the media clock, and the drift |
| `src/playout.rs` | `Playout`: one stream's jitter buffer, with lost frames concealed |
| `src/dnssd.rs` | The mDNS query for `_jtunnel._udp`, announcements, and the `Directory` of senders |

<a id="invariants"></a>
## Invariants

- The parser refuses what JTunnel's own parser refuses. A test checks it against bytes
  JTunnel's C++ writer wrote.
- Parsing, walking events, decoding PCM, joining SysEx, tracking sequence numbers and
  playing frames out allocate nothing: `tests/no_alloc.rs`
  ([R-RT-001](../../docs/RULES.md#R-RT-001)). The state assembler and a new Opus or
  playout stream allocate, on the receive thread only.
- Every bound on untrusted input (state pieces and keys, waiting messages, mDNS records
  and name compression) is a named constant, and a datagram can't grow memory past it
  ([R-SEC-005](../../docs/RULES.md#R-SEC-005)).
- A decoder that refuses a frame reports it; it never panics.
- The parser is fuzzed: the `jtunnel` target in `fuzz/`.

<a id="testing"></a>
## Testing

`cargo test -p jstream-jtunnel`: unit tests beside the code, `tests/no_alloc.rs`, and
`tests/link.rs`, which runs a sender 150 ppm off this machine's clock over 90 s of
simulated Wi-Fi (jitter, stalls, loss) and checks the drift found, the frame order and
what was concealed. Nothing needs hardware.
