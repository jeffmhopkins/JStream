# jstream-core

<a id="purpose"></a>
## Purpose

The engine. `Engine` owns the collection's scene graph and executes every protocol call
against it: edit batches with `expected_rev` and idempotency keys, per-client undo and redo,
queries, actions and live values, with every event fanned out to every subscription.
`InProcessControl` serves one session of it through the `Control` trait in the same process.
With platform backends and a publish target from the host it also runs the media pipeline
behind `output.start`; without them an output is a placeholder state machine.

It is layer 5, the top library layer ([crate map](../../docs/ARCHITECTURE.md#crate-map)):
only the host apps depend on it, and the clients (`jstream-server`, `jstream-mcp`,
`jstream-cli`, `jstream-ui`) never do ([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)); a host
hands them an `InProcessControl` as a `dyn Control` ([D-050](../../docs/DECISIONS.md#D-050)).
It must never let a real-time thread wait on the collection lock, keep a secret outside the
OS credential store, or need an async runtime.

The behaviour of each part is in its module's rustdoc:
`cargo doc -p jstream-core --document-private-items --open`.

<a id="map"></a>
## Map

The engine and its sessions:

- `lib.rs`: the crate root; its rustdoc lists the dependencies and why, and how the crate logs.
- `engine.rs`: `Engine`, its builder calls, and every protocol call (*Calls*), the lock order
  (*Locking*), keyframe tracks and the refused privacy calls.
- `engine/shows.rs`, `engine/show_audio.rs`: the show runner and its audio (*Shows*).
- `session.rs`: `InProcessControl`, one client session.
- `events.rs`: one unbounded queue per subscription (*Events*).
- `history.rs`: per-client undo and redo and their conflict check (*Undo and redo*).
- `gesture.rs`: open live-value gestures and their handover to the render thread (*Live values*).
- `studio.rs`: program, preview, warm scenes and the transition running (*Program scene*).
- `kinds.rs`: the built-in kinds the graph validates settings against.
- `values.rs`, `tempo.rs`: shared values, and the tempo published as shared values.
- `clock.rs`: the media clock that `clock.hold` and `clock.step` hold and step.

Records on disk:

- `collection.rs`: the collection file and its recovery file (*Collection file*).
- `projects.rs`: open, new and save as (*Projects*); `recordings.rs`: folder recordings.
- `audit.rs`, `activity_log.rs`: the audit log (*Audit log*) and `activity.list`.
- `private_file.rs`: files only this user may open.
- `rendering_file.rs`, `warm_file.rs`: the 3D rendering switches and the warm budget.
- `youtube.rs`: sign-in, the Live API calls and the YouTube ingest (*YouTube*).

Sources and what they feed:

- `live.rs`: one running `jstream-sources` source per collection source (*Live sources*,
  *Page API*); `slot.rs`: the one-frame mailbox each one writes (*The frame slot*).
- `audio_sources.rs`: the mixer inputs and bus monitors (*Audio sources*).
- `jtunnel/`: the JTunnel receiver: LAN audio, MIDI and live data from a DAW.
- `cameras.rs`, `camera_controls.rs`: phone cameras (*Device cameras*) and webcam controls.
- `ptz/`: PTZ heads over VISCA, and controllers that drive scene cameras.
- `forget.rs`, `still.rs`, `model_uploads.rs`, `lan.rs`: forgetting a capture's token, still
  images, model uploads off the render thread, and the LAN ranges sockets may talk to.

Drawing:

- `snapshot.rs`, `snapshot/`: planning the shot every compositor draws, `video.snapshot`,
  priming, nested and show scenes, sky backdrops, grounds and the output stage (*Snapshots*).
- `transition.rs`: the preset a switch runs and the tracks it samples.
- `chain.rs`: video filter chains (*Video chains*); `filter_assets.rs`: the files filters read.
- `effect_packs.rs`, `pack_store.rs`, `pack_source.rs`: WGSL effect packs, packs written over
  the protocol, and shader sources (*Effect packs*, *Shader sources*).
- `frames.rs`: frame sheets (*Frame sheets*); `drawn_camera.rs`: `scene.drawn_camera`.
- `warm_ready.rs`, `resolution.rs`, `warp_aim.rs`, `daw.rs`: warm readiness, the model
  resolution step, a warp aimed ahead, and the DAW data image shaders read.

Motion and control:

- `motion.rs`, `reactive.rs`, `driven.rs`, `sourced.rs`: motion modifiers, audio, MIDI and data
  readers, and the effect and source settings they drive.
- `value_bindings.rs`, `action_bindings.rs`, `data_triggers.rs`, `channels.rs`: bindings,
  triggers and channels.
- `timelines.rs`, `sequences.rs`: timelines playing (*Timelines*) and sequences.
- `follow.rs`, `aim.rs`: camera motion, the follow camera and the live aim.
- `pilot.rs`, `pilot/`: pilot mode, a person walking or flying a 3D scene or driving an item
  of it, and the thread that steps it.

Audio, plugins and outputs:

- `audio.rs`, `activity.rs`, `filters.rs`: the program mixer and audio routing
  (*Audio routing*), activity gains and the audio filter kinds.
- `plugins/`: CLAP filters out of process, and WASM automation plugins (*WASM plugins*).
- `outputs.rs`: output state, stream keys and encoder profiles (*Outputs*).
- `runtime/`: the `output.start` pipeline: render, encode, captures, publish, the virtual
  camera and a lost device (*Runtime*, *Captures*, *Virtual camera*, *A lost device*).
- `preview/`: preview streams and editor views (*Preview streams*).
- `cast.rs`: the cast output (*Cast*); `codec_downloads.rs`: downloaded codec libraries.
- `drops.rs`, `load.rs`, `output_stats.rs`, `quality.rs`, `profile/`: `stats.tick`'s counters
  (*Drop counts*, *Engine load*, *Output stats*), `quality.probe` and `profile.get`.

Rustdoc names another module's topic in *italics*, as in the parentheses above.

<a id="invariants"></a>
## Invariants

- **Only hosts depend on it.** No client crate depends on `jstream-core`, and it depends only
  on lower layers ([R-ARCH-002](../../docs/RULES.md#R-ARCH-002),
  [R-ARCH-003](../../docs/RULES.md#R-ARCH-003); `cargo xtask lint-deps`).
- **Edits and actions are distinct.** A batch, an undo or a redo changes the collection and
  its `rev`, as an undo step. Actions don't, except the few that stand for an edit
  (`item.show`, `item.hide`, `item.toggle`, `source.mute`, `bus.mute`): those apply it with a
  `rev` and `state.changed` but no undo step, as does a change the engine makes itself
  (Pitfalls). Queries and live values never change it
  ([R-ARCH-006](../../docs/RULES.md#R-ARCH-006), [D-060](../../docs/DECISIONS.md#D-060);
  `mute_actions_set_the_mute_with_a_rev_and_no_undo_step`).
- **A stale write is refused.** A batch with a stale `expected_rev` fails with
  `rev_conflict`, and an idempotent retry gets its first result
  ([R-API-004](../../docs/RULES.md#R-API-004); `stale_expected_rev_is_rejected` in
  `lib.rs`, `an_idempotent_retry_gets_the_original_result`).
- **Undo is per client and never overwrites another client's later change**
  ([D-060](../../docs/DECISIONS.md#D-060); `an_undo_never_overwrites_another_clients_later_change`,
  `each_client_undoes_only_its_own_steps`).
- **The engine answers as the mock does.** A differential script runs the same calls against
  the engine and `jstream-control`'s mock, and queries are held to the shared parity
  fixture (`src/tests.rs`, `queries_match_the_parity_fixture`).
- **Real-time threads never take the collection lock.** The render and mixer threads read a
  published snapshot; anything they drop goes to the collector thread
  ([R-RT-002](../../docs/RULES.md#R-RT-002), [R-RT-003](../../docs/RULES.md#R-RT-003),
  [D-054](../../docs/DECISIONS.md#D-054)). Locks are taken in one order (*Locking* in
  `engine.rs`).
- **A real-time panic fails the output, never vanishes**
  ([R-RT-006](../../docs/RULES.md#R-RT-006); `a_render_panic_fails_the_output`,
  `a_mixer_panic_fails_the_output`).
- **Secrets stay in the credential store.** Stream keys and tokens go only to the injected
  store and the connection, never under the collection lock, and never into the audit log
  or a log line ([R-SEC-001](../../docs/RULES.md#R-SEC-001); `secrets_are_redacted`,
  `stream_key_actions_report_without_naming_the_key`,
  `a_stream_key_never_follows_its_output_to_another_server`).
- **No event is dropped.** Every subscription has its own unbounded queue (`events.rs`).
- **Kind descriptors change only on review.** The built-in kinds are snapshotted in
  `schema/kinds.snap` (`builtin_kinds_snapshot`).
- **No `unsafe`.** The crate forbids it ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)).

<a id="testing"></a>
## Testing

```sh
cargo test -p jstream-core
```

- Unit and engine tests live beside the code and in `src/tests/`; `tests/scenarios.rs` and
  `tests/mcp.rs` drive the engine from outside (an MCP agent in the second). The rustdoc of
  `src/tests.rs` lists what each test file covers.
- Fakes: `jstream-platform`'s `fake` feature (capture, audio, encode, the virtual camera
  sink), `jstream-control`'s `mock` (the differential script), `jstream-browser`'s and
  `jstream-youtube`'s `fake` features, a fake JTunnel sender and mDNS responder on loopback,
  a VISCA head and controller emulator on loopback, and CLAP fake hosts.
- GPU tests draw on whatever adapter opens (software in CI). Outside CI they skip when no
  adapter opens; in CI a missing adapter fails them.
- The kinds snapshot: `INSTA_UPDATE=always cargo test -p jstream-core --lib kinds` rewrites
  `schema/kinds.snap`. Review its diff like an API change.
- Hardware: the Windows GPU capture test needs a display and a DX12 GPU:
  `cargo test -p jstream-core --features hw-tests --lib windows_gpu -- --ignored --nocapture`.
- `--no-default-features` builds without WASM plugins; `plugin.install` then answers
  `unsupported`.

<a id="pitfalls"></a>
## Pitfalls

- **Lock order.** A new lock goes into the order in *Locking* (`engine.rs`), or stays a leaf
  taken with nothing else held. Blocking work (a device open, a thread join, a plugin scan,
  a YouTube call) runs with the collection lock released.
- **The render thread allocates nothing it can avoid.** Build in the plan on the control
  side, and hand drops to the collector thread.
- **A change the engine makes itself** (an effect pack moving filters' settings) is logged
  under the client `engine` and is no undo step, so a client's older step conflicts with it.
- **A new call** must be answered by `jstream-control`'s mock the same way once the
  differential script sends it, and a new action is audited unless `audit.rs` lists it as
  an exception.
- **`engine.rs`, `snapshot.rs` and `runtime/pipeline.rs` are large.** Search for the call or
  the item by name rather than reading them through.
