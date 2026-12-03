# jstream-anim

<a id="purpose"></a>
## Purpose

The pure model of keyframe scenes and native motion: what a variant of a scene stores,
what its items look like over the live parent, what a switch between two keyframes
animates, how motion modifiers move an item at a moment, when a timeline's cues fire,
and how a show's schedule plays. Layer 0: no dependencies, no `unsafe`, no I/O, no clock
of its own. Geometry, crop and effects are type parameters, so it never depends on
`jstream-protocol`; `jstream-graph` instantiates it with the protocol's types, and a
client can use it to preview a keyframe as the engine resolves it. What a modifier hears
or reads (an audio bus, a MIDI controller, a field of live data) stays outside: the
caller hands each level in.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root and re-exports |
| `src/keyframe.rs` | `Keyframe`, `Override`, `Field`, `Props`, `Value`: a variant's overrides, their edits and the inverses that undo them |
| `src/switch.rs` | `plan_switch`: the two ends of each item in a switch within a family, and its `Motion` |
| `src/modifier.rs` | `Modifier`, `Property`, `Kind`, `Clock`, `Offsets`, `evaluate` and its variants: motion modifiers summed at one moment |
| `src/audio.rs` | `Audio`, `Measure`, `Curve`, `Envelope`: audio-reactive modifiers |
| `src/midi.rs` | `Midi`, `Smoothing`: modifiers that follow a controller, live data or a channel |
| `src/timeline.rs` | `Timeline`, `Cue`, `Looping`: cues on the animation clock, `due`, `position` and `seek` |
| `src/show/` | Shows: `Plan`, `spanning` and the `Runner` that walks show time and returns `Effect`s |

<a id="invariants"></a>
## Invariants

- No empty override is ever stored, and every write, clear, reset and drop returns the
  edit that undoes it exactly: the seeded walk in `keyframe.rs` checks both.
- An absent field follows the parent's current value live.
- `evaluate` doesn't allocate and never returns a non-finite value, whatever the
  parameters: the render thread calls it per item per frame
  ([R-RT-002](../../docs/RULES.md#R-RT-002)). An unchecked zero-length loop never spins.
- A timeline fires every cue exactly once a pass however the caller ticks, and a show
  jump lands the same state that playing there would leave: randomised tests in
  `timeline.rs` and property tests in `show/tests.rs` hold them.
- The crate has no dependencies, which `cargo xtask lint-deps` checks for layer 0.

<a id="testing"></a>
## Testing

`cargo test -p jstream-anim`. Everything is pure, so nothing needs hardware or fakes;
the show tests (`show/tests.rs`) run a simulated world that applies every effect. The
show property tests use `proptest`, and their regressions are kept in
`proptest-regressions/`.

<a id="pitfalls"></a>
## Pitfalls

- A modifier's time and level come from the caller. `evaluate` and `value_at` read an
  audio modifier as silence and a MIDI one at its `from`, so a caller that forgets
  `evaluate_with` sees motion that never reacts.
- `Offsets` add some properties and multiply others (scale, opacity, width and height),
  and a `replace` modifier sets its property instead: read them through the `Offsets`
  methods, not field by field.
