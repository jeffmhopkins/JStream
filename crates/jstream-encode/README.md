# jstream-encode

<a id="purpose"></a>
## Purpose

Encoder sessions. A session owns one platform encoder (`jstream-platform`'s
`VideoEncoder` or `AudioEncoder`) and runs it on its own encode thread. A video mix or an
audio bus pushes frames or sample blocks into it, and any number of outputs subscribe to
its packets, so outputs with the same mix and encoder settings share one session. Layer 3:
its only JStream dependency is `jstream-platform`. It must never block the render or mixer
thread that pushes into it, nor let a slow output stall the encoder or other outputs
([R-RT-002](../../docs/RULES.md#R-RT-002), [R-RT-004](../../docs/RULES.md#R-RT-004)).

How a session paces its encoder, what it drops and how it ends is in the crate's rustdoc:
`cargo doc -p jstream-encode --open`.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The crate docs: threads, queues and drops, late subscribers, ending, stats, GPU frames |
| `session.rs` | The encode thread (`Core`, generic over a `Driver`), `SessionOptions`, `SessionStats`, `StreamInfo`, `EncoderSettings` |
| `video.rs` | `VideoSession`, `VideoInput`, `VideoPath`, and `open_on`'s choice of GPU or CPU frames |
| `audio.rs` | `AudioSession`, `AudioInput`, and the silence that fills a dropped block |
| `fanout.rs` | `Subscription`: a bounded queue per subscriber, keyframe resync |
| `registry.rs` | `SessionRegistry`, `SessionKey`: one session per mix and settings |
| `error.rs` | `EncodeError`, `PushError`, `StreamEnd` |

<a id="invariants"></a>
## Invariants

- `push` never blocks: a full input queue drops and counts
  ([R-RT-004](../../docs/RULES.md#R-RT-004)).
- A full subscriber queue drops for that subscriber only, and a video subscriber that
  lost a packet resumes at the next keyframe.
- A dropped audio block is filled with silence up to the next block's `pts`, so audio
  never drifts against video.
- The encode thread never waits on the control plane, and its loop doesn't allocate per
  frame ([R-RT-002](../../docs/RULES.md#R-RT-002)).
- A stats snapshot never shows a later stage ahead of an earlier one (`encoded` plus
  busy drops never above `received`): `tests::stats_never_count_more_encoded_than_received`.
- No thread outlives its session: dropping one joins its thread.

<a id="testing"></a>
## Testing

`cargo test -p jstream-encode`. The tests are hermetic
([R-TEST-004](../../docs/RULES.md#R-TEST-004)) and run real encode threads against
`jstream-platform`'s `FakeCodecs` or scripted encoders. Each is deterministic by
construction (queues larger than the pushes, encoders gated by the test, subscribers that
read only after `finish`), never by sleeping. `src/gpu_tests.rs` covers `open_on` with
textures on a software adapter; a machine with no wgpu adapter skips them, except on CI,
where that fails. `benches/session.rs` times a session's own cost around the fake encoder;
the `bench` workflow records it. A real encoder's cost is not measured here.

<a id="pitfalls"></a>
## Pitfalls

- The GPU tests take one slot in turn, so only one has a device open at a time: WARP
  crashes when several tests create and drop Dx12 devices at once.
- `VideoSession::codec` can differ from `info()`'s when a hardware encoder refuses its
  first frame and falls back; a subscriber sees the fallback by its first packet.
- A muxer takes H.264's SPS and PPS from the first keyframe a subscriber gets. Whether
  every hardware encoder repeats them on every IDR frame is not checked on hardware; if
  one doesn't, the session would have to cache and prepend them for a joining subscriber.
- The input queue drops the newest input under overload. Dropping the oldest would lower
  latency, and needs a different queue.
- The input queue is `std`'s bounded channel: `try_send` never waits for room, but takes a
  brief internal lock to wake a waiting receiver. A strictly lock-free push would need a
  fixed ring.
- Not built: bitrate adaptation or reconfiguring a running session, and `tracing` spans
  (which would go on the control side, never in the per-frame loop).
