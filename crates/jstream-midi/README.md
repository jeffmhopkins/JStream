# jstream-midi

<a id="purpose"></a>
## Purpose

The MIDI 1.0 model for controller input. Every MIDI input, a JTunnel stream or a local
port, produces its types: messages parsed from bytes, and a tempo tracker that turns MIDI
clock and transport messages into BPM, beat and bar on the media clock. It is layer 0 and
must never do I/O, allocate, lock or gain a dependency, so an input thread can run it on
every event. The details of each type are in its rustdoc (`cargo doc -p jstream-midi`).

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | The crate root, with a worked example |
| `src/message.rs` | `Message`, `Channel`, `message_len` and `ParseError`: one message from exactly its bytes, and back |
| `src/tempo.rs` | `Tempo` and `TempoNow`: clock, start, stop, continue and song position to BPM, beat and bar |

<a id="invariants"></a>
## Invariants

- Parsing and the tempo tracker allocate nothing: `tests/no_alloc.rs`
  ([R-RT-001](../../docs/RULES.md#R-RT-001)).
- SysEx, running status and undefined status bytes are refused, not guessed: transports
  carry SysEx in their own framing and deliver whole messages.
- The tracker follows the MIDI specification: the clock after start plays position 0, stop
  holds the position, and song position is taken only while stopped.

<a id="testing"></a>
## Testing

`cargo test -p jstream-midi`: unit tests beside the code, the doc example, and
`tests/no_alloc.rs`. Nothing needs hardware.
