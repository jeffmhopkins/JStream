# jstream-graph

<a id="purpose"></a>
## Purpose

The scene graph of a collection, and the only code that changes it: sources, scenes and
their items, keyframe scenes, filter chains, audio buses and sends, outputs with their
encoder profiles and video mixes, bindings, channels, timelines, shows, folders and
labels. `Graph::apply` applies a batch of protocol edits atomically, raises the revision
by one, and returns the inverse batch that undoes it and what the batch touched. The
crate also answers the queries that read the collection, and saves and loads it as
versioned JSON. Layer 2: plain data, no GPU, no I/O, no `unsafe`, and no clock. Its
edits, IDs and errors are `jstream-protocol`'s, so the engine passes them to clients
unchanged; it never evaluates motion or runs anything, which is the engine's.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root and re-exports |
| `src/model/` | `Graph`, `State` and the model types: `Source`, `Scene`, `Item`, `Placement`, `Output`, `Bus`, `Folder`, `Label` |
| `src/apply.rs` | `Graph::apply`, `apply_with_running` and `with_values`: the batch, its checks and inverses |
| `src/touched.rs` | `Touched`: what a batch touched, and the undo conflict rule |
| `src/deps.rs` | Dependency edges, the cycle check and delete blockers |
| `src/plan.rs` | `delete.plan`: the batch that deletes an object with what refers to it |
| `src/read.rs` | `Graph::query`: the protocol's collection and kind queries |
| `src/filter.rs` | Filter chains on sources, outputs, the master, scenes and items; `Graph::upgrade_kinds` |
| `src/keyframe.rs` | Keyframe scenes and their overrides, on `jstream-anim`'s `Keyframe` |
| `src/motion.rs` | Motion modifiers, and their conversion to `jstream-anim`'s model |
| `src/camera.rs` | Scene cameras, camera motion, the follow camera and the camera anchor |
| `src/audio.rs` | Audio settings of sources, buses, sends and an output's bus |
| `src/devices.rs` | The default audio sources a collection starts with |
| `src/record.rs` | The recording output a collection starts with |
| `src/target.rs` | The checks on an output's RTMP URL, YouTube broadcast, recording path and cast device |
| `src/encoder.rs` | Encoder profiles |
| `src/mix.rs` | Video mixes |
| `src/transition.rs` | Transition presets and the transition settings of scenes and items |
| `src/organise.rs` | Folders, labels, and organisation metadata on scenes and sources |
| `src/hotkey.rs` | Hotkey and controller bindings, and their removal with what they name |
| `src/value.rs` | Value bindings, the range of their targets and the setter edit |
| `src/channel.rs` | Channels |
| `src/timeline.rs` | Timelines |
| `src/show.rs` | Shows, and the marker naming the internal show scene |
| `src/persist/` | The collection file: saving, loading and the forward migrations |

<a id="invariants"></a>
## Invariants

- A batch applies whole or not at all, raises `rev` by exactly one, and its inverse
  restores the state exactly; redoing restores the batch's result. The seeded random
  batches in `tests.rs` and the property suites in `tests/properties.rs` check this after
  every batch.
- No reference dangles and no nesting cycle exists. A delete is refused while anything
  refers to its target, listing every blocker; rejection, not cascade, keeps each edit's
  effect and inverse to the object it names. Bindings are the exception: deleting what
  one names removes it in the same edit, and the inverse restores it.
- A loaded collection passes every edit check, because loading rebuilds the state by
  applying the edits that create it; nothing is partly loaded. The one exception is the
  settings of a kind the graph doesn't describe, which load as saved.
- An older collection file keeps loading: every schema version has a migration and a
  checked-in fixture in `src/persist/fixtures/`
  ([R-API-003](../../docs/RULES.md#R-API-003)).
- No secret is ever in the graph or its file, and no error quotes a URL or a value beyond
  IDs ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- The graph and `jstream-control`'s mock give the same answers: both run the
  `jstream_protocol::parity` fixture.

<a id="testing"></a>
## Testing

`cargo test -p jstream-graph`. Nothing needs hardware; the engine's kinds are stood in by
descriptors built in the tests.

- `src/tests.rs` and `src/tests/`: each edit's checks, errors and exact inverses, by area
  (keyframes, filters, cameras, values, channels, timelines, scene folders), and a seeded
  generator of random batches over every edit. `src/read.rs` holds the reads' own tests
  and the parity fixture's.
- `src/persist/tests.rs`: round trips, every migration from its fixture, and refused
  files.
- `tests/properties.rs`: `proptest` suites over the public API with free-form names and
  values. The seed is fixed; `PROPTEST_RNG_SEED` and `PROPTEST_CASES` explore others.

<a id="pitfalls"></a>
## Pitfalls

- A new field in the collection file needs a schema bump, a migration that refuses it in
  older files, and a new fixture, unless it is omitted while at its default.
- A new edit needs its inverse, its touched set, its check order matched in
  `jstream-control`'s mock, and a case in the parity fixture where it can fail.
- A keyframe scene has no items, filters or options of its own: an edit addressed to one
  writes its override, or is refused.
- Item lookup is a linear scan over scenes.
