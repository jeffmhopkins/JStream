# jstream-audio

<a id="purpose"></a>
## Purpose

The engine's real-time audio mixer. Each input (a source's audio stream) is downmixed to
stereo and adaptively resampled onto the engine's time line, runs its filter chain, fader
and mute, and feeds stereo buses through a send matrix. Each bus has its own chain and
fader; each bus that feeds an output runs the master chain, and output taps give an output
its own chain after that. It also holds the broadcast meters and the filter kernels.
Layer 2: no I/O and no platform code; inputs plug into `jstream-platform`'s audio handler.
Nothing on a real-time thread may allocate, lock, block or log after setup
([R-RT-001](../../docs/RULES.md#R-RT-001)). The audio model it implements is
[D-100](../../docs/DECISIONS.md#D-100) and [D-076](../../docs/DECISIONS.md#D-076).

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The crate docs (time line, limits, threads) and an example |
| `handle.rs` | The control-plane handles: `InputControl`, `BusControl`, `MasterControl`, `OutputTapControl`, `FilterControl` |
| `rt/mixer.rs` | `Mixer`, `MixerConfig`, `MixerControl`: the signal order, latency compensation, sidechain-key order, falling behind |
| `rt/input.rs` | `InputProducer`: continuity, drift fit, anchoring and the PI loop on each input's audio thread |
| `rt/continuity.rs`, `rt/drift.rs`, `rt/control.rs` | Device-position continuity, the segmented drift fit, the PI controller |
| `rt/sinc.rs` | The adaptive windowed-sinc resampler |
| `rt/downmix.rs` | Every device layout to stereo, before resampling |
| `rt/ring.rs` | The ring indexed by engine frame between an input and the mixer |
| `rt/bus.rs` | Buses and the send matrix, all atomics |
| `rt/chain.rs` | Filter chains and their latency |
| `rt/tap.rs` | Output taps and the master chain's copy per bus |
| `rt/host.rs` | The mixer's side of an out-of-process CLAP filter |
| `rt/monitor.rs` | A bus monitor's playback on an output device |
| `rt/cmd.rs`, `rt/retire.rs` | The lock-free command queue, and the collector thread |
| `rt/shared.rs` | Atomics shared with the control plane: gains, meters, counters |
| `filter/` | The kernels: `Gain`, `NoiseGate`, `Compressor`, `Limiter`, `Delay`, behind `AudioFilter` |
| `meter/` | `TruePeakMeter` (BS.1770 Annex 2) and `LoudnessMeter` (BS.1770 gating) |

`cargo doc -p jstream-audio --open` has each entry point's contract: ranges, limits,
threads, and what allocates.

<a id="invariants"></a>
## Invariants

- No allocation, lock, block or log on a real-time thread after setup
  ([R-RT-001](../../docs/RULES.md#R-RT-001)): `tests/no_alloc.rs`, the test R-RT-001 names
  (`callback_does_not_allocate`). Locks, blocking and logging are left to review.
- What a real-time thread releases is freed on the collector thread
  ([R-RT-003](../../docs/RULES.md#R-RT-003)), and each mixer has its own collector, so
  nothing is global ([R-RS-008](../../docs/RULES.md#R-RS-008)).
- No `unsafe` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)): the rings hold `f32`
  bits in `AtomicU32`s, with a seqlock-style check for copies that raced an overwrite.
- Every input lines up on the engine time line, and every bus with every other: each
  chain's latency is compensated, and a block's `pts` is the media time of the input it
  carries. A `Delay` filter is a deliberate shift and is not compensated.
- Sends are post-fader. A bus id is never reused, so a send to a removed bus stays silent.
- The mixer never waits on a CLAP plugin host: a missing block passes the dry signal at
  the same latency and is counted in the engine's own memory.

<a id="testing"></a>
## Testing

`cargo test -p jstream-audio`. No devices or real threads are needed for the simulations.
The crate is built with `opt-level = 3` in the dev profile (root `Cargo.toml`), so the
resampler is fast enough for a real-time thread in debug builds and the simulations finish
in seconds.

- Unit tests sit in each `rt/`, `meter/` and `filter/` module, including two-thread ring
  tests. The meters are checked against BS.1770's tables and EBU Tech 3341's cases 1 to 5,
  synthesised; the EBU's own test files are not run.
- `tests/sim.rs` runs simulated devices through the public API on a simulated clock
  ([R-TEST-004](../../docs/RULES.md#R-TEST-004)) and measures the time-line error from the
  audio itself: four minutes of two drifting, jittery devices, and a glitch case (a lost
  packet, a stall, a bad stamp and a restart).
- `tests/no_alloc.rs` runs 30 s of simulated ticks under `assert_no_alloc`'s global
  allocator through every glitch, live edit, filter, tap, CLAP filter and monitor path,
  and checks each path ran.
- `tests/cost.rs` (ignored) and `benches/mix.rs` (criterion) measure what a block costs
  ([R-RT-005](../../docs/RULES.md#R-RT-005)); the `bench` workflow records the benchmarks.
  Neither has been run on Windows hardware.

<a id="pitfalls"></a>
## Pitfalls

- An input chain's key is the key input's block after its compensation delay, while the
  input's own chain runs before its own, so when an input chain has latency (a limiter's
  look-ahead) the ducking lags by up to that latency. A bus chain's key is aligned.
- Adding or removing a filter with latency changes the compensation delays at once: the
  frames in between are skipped or repeated, and `pts` moves by the difference.
- Rebuilding a chain with a CLAP filter can write one block twice under the same number
  (a one-block glitch, only on a rebuild).
- A key cycle reads as silence to whichever input runs first; the engine refuses cycles,
  so this only keeps a bad edit from mattering.
- The meters exist as DSP but don't run in the mixer: `jstream-core`'s mixer thread runs
  them on the master block the mixer returns.
- The rest of the audio graph has no snapshot yet: inputs, buses and filters change
  through the command queue, gains and sends through atomics, and the mixer orders keys
  itself.
