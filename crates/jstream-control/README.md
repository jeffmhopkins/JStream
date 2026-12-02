<!-- @doc
id = "CRATE-jstream-control"
title = "jstream-control"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-control

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-control/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-control"]
-->

The `Control` trait: the one API through which every client talks to the engine
([ADR-0001](../../docs/adr/0001-library-first-engine.md)). The CLI, the MCP server, the
web UI and the HTTP server are written against `dyn Control` and never link the engine
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)); the host apps hand them an
implementation. Layer 2: it builds on `jstream-protocol` (layer 1), is WASM-safe, and
needs no async runtime from its callers (the native WebSocket client runs its own, and
the browser one runs on the page's event loop).

Contents (a first cut; [Design](#design) explains the choices):
- **The trait** (`control.rs`): `Control` with `hello`, `call`, `events`, `binary`
  and `send_binary`, and the `BoxFuture`, `EventStream`, `BinaryStream` and `MaybeSendSync`
  types that keep it dyn-compatible.
- **Errors** (`error.rs`): `ControlError`, a `thiserror` enum: the engine's `WireError`,
  or a lost connection.
- **Mock** (`mock.rs`, feature `mock`, with its filter edits in `mock/filter.rs`,
  its audio in `mock/audio.rs`, its folders and labels in `mock/organise.rs` and its
  keyframe scenes in `mock/keyframe.rs`):
  `MockEngine` and `MockControl`, an in-memory implementation for developing and
  testing clients without the engine, which they never depend on. `jstream-core`'s `InProcessControl` is the real in-process
  implementation; its tests hold it to the mock's answers.
- **WebSocket client** (feature `ws`): `WsControl`, the `Control` trait over the
  engine's WebSocket API, natively (`ws.rs`) and in the browser (`ws_web.rs`, `wasm32`);
  `WsConfig`, and the URL, token and end-reason helpers the browser client uses, kept
  here so they test natively (`ws_config.rs`).
- **Shared names** (`lib.rs`, no feature): `WS_PATH`, the API's path, and
  `WS_PROTOCOL` and `WS_TOKEN_PROTOCOL_PREFIX`, the subprotocols a browser offers;
  `jstream-server` uses the same constants, so client and server can't drift.
- `jstream_control::protocol` re-exports `jstream-protocol`.

<a id="design"></a>
## Design
<!-- @section
covers = ["crates/jstream-control/src/**", "crates/jstream-control/Cargo.toml"]
depends_on = ["docs/ARCHITECTURE.md#protocol", "docs/adr/0006-mcp-full-access.md", "docs/adr/0013-command-model.md"]
-->

### The trait

A `Control` value is one client session. Its four methods mirror the protocol's
envelope ([jstream-protocol › Design](../jstream-protocol/README.md#design)):

- `hello(Hello) -> Welcome`: the handshake. It fixes the session's `client_id`, which
  keys its undo history and audit-log entries
  ([ADR-0013](../../docs/adr/0013-command-model.md)). A second `hello` returns the same
  identity.
- `call(Call) -> Response`: one batch, action, query or history call (undo, redo). The
  implementation chooses the request ID and returns it in the `Response`, so the caller
  can match the `state.changed` event its batch or history call causes. Before `hello` it fails with
  `handshake_required`.
- `events() -> EventStream`: an independent subscription to every event emitted after
  the call, buffered until read, in emission order. It ends when the session or the
  engine goes away.
- `binary() -> BinaryStream`: the session's binary channel, the preview frames of its
  `preview.subscribe` streams (protocol 0.20). A session has one: opening it again
  ends the stream returned before (in-process it also ends that channel's preview
  streams; over WebSocket the engine's streams go on into the new one), and
  `preview.subscribe` fails with
  `action_failed` until it is open. Unlike events its frames are bounded: a reader
  that falls behind loses frames up to the next keyframe (`KeyframeGate`), so what it
  reads decodes. The default implementation is a stream that ends at once, for an
  implementation with no binary channel (the mock, MCP).
- `send_binary(frame)`: one binary frame from the client to the engine, a phone's camera
  picture or sound for a `remote_camera` source (protocol 0.213,
  [ADR-0283](../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)).
  It answers at once and never waits on a decoder: a refused frame (an unknown kind, a
  codec or size the engine refuses) is an error, and one on a channel the session
  doesn't feed is dropped. The default is `unsupported`, for an implementation with no
  binary channel; the mock and `WsControl` keep it (the phone's page sends its frames
  from its own script, not through this crate).

Every method takes `&self`, so a session can be shared as `Arc<dyn Control>` with
several calls in flight.

Errors are `ControlError`: `Protocol(WireError)` when the engine answered with an error
(clients match on its `code`; the message survives even for codes this client doesn't
know), or `Disconnected` when the transport failed before an answer, in which case
whether the call took effect is unknown. Keeping transport failures apart from protocol
errors means no client mistakes a dropped socket for an engine answer.

### Async shape

Clients hold `dyn Control` ([ARCH › Crate map](../../docs/ARCHITECTURE.md#crate-map)), so
the trait must be dyn-compatible. `async fn` in traits (stable since Rust 1.75) is not,
so each method returns a boxed future, `BoxFuture<'_, T>`, and events come as a boxed
`futures_core::Stream`. The cost is one allocation per call, which is negligible next to
a WebSocket round trip or a command execution.

- **Native targets:** the futures and the stream are `Send`, and `Control` requires
  `Send + Sync`, so the server can share a session across tokio tasks.
- **`wasm32`:** the `Send`/`Sync` bounds are dropped (`MaybeSendSync`), because a browser
  WebSocket handle is not `Send`. Nothing in the crate needs tokio or any executor: the
  UI drives the futures with its own (Leptos uses `wasm-bindgen-futures`).

`futures-core` supplies the `Stream` trait. It is the ecosystem's common stream
interface (tokio-stream, axum, gloo and Leptos all accept it), has no dependencies of
its own, and is used with default features off.

### Mock

`MockEngine` (feature `mock`, off by default; clients enable it in
`dev-dependencies`) keeps scenes, items, sources, outputs, encoder profiles, video
mixes, buses, sends, hotkey, controller and value bindings, channels, shows, folders and labels in memory, with an
in-memory stand-in for the stream-key store, and follows the protocol's rules for them:
- the version check in `hello`;
- atomic batches that bump `rev` by exactly one, and per-client idempotency keys,
  shared with history calls. A retry with a known key gets its first result; then, in `Graph::apply`'s order, a stale
  `expected_rev` fails with `rev_conflict` before an empty batch fails with
  `empty_batch`;
- every protocol edit but the transition ones (below), with the
  checks `jstream-graph` makes, in the same order per
  edit, and the same error codes and `edits.<n>.<field>` paths:
  - `not_found` and `already_exists`;
  - empty IDs in creating edits (`scene.create`'s `scene_id`, `item.add`'s `item_id`,
    `source.create`'s `source_id`, `source.duplicate`'s `new_source_id`), empty or blank
    names, and empty builtin kind names;
  - reorder and `item.move` indices out of range (`item.move` into another scene may
    name one past its top);
  - a placement edit's `scene_id` naming a scene other than the item's own or one of
    its keyframe scenes;
  - both `transform` and `geometry` on `item.add`, a geometry that is not positive or
    not finite or that the compositor can't draw (`ItemGeometry::check_drawable`; any
    other 3D is accepted, as the engine does from protocol 0.34), and a
    canvas side of 0 or over 8192;
  - deleting a source that an item places, or a scene that a scene source or a video
    mix shows, or either while a source's settings refer to it;
  - nesting cycles from `item.add`, `item.set_source` and `item.move`;
  - a `source.create` whose `duplicated_from` names the source itself. Like the graph,
    the mock stores `duplicated_from` as a plain link (`source.duplicate` sets it) and
    reports it only while the source it names exists;
  - RTMP server URLs in `output.create` and `output.set_target` (`jstream-graph`'s
    checks and reasons, which never repeat the URL), and deleting an output while it
    runs, which the engine refuses through `Graph::apply_with_running`;
  - recording paths and a folder recording's folder (ADR-0262: may be empty, end in a
    separator or be a root) in `output.create` (`jstream-graph`'s platform-independent rule and
    reasons), and in `output.set_path`, by the output's own kind's rules, which refuses any output but a recording,
    `output.set_target` on a recording or virtual-camera output (the mock
    accepts a `virtual_cam` output, as the engine does), a `cast` output's empty device ID, or a device ID
    or name over `MAX_CAST_TEXT` bytes or with a control character, and an `unknown` output kind,
    RTMP target or container;
  - encoder profiles: `EncoderProfile::problem`'s ranges in `encoder.create` and
    `encoder.update`, deleting a profile an output uses, and `output.set_encoder`
    naming a missing output, then a missing profile;
  - video mixes: `VideoMix::problem`'s checks and a missing scene in
    `video_mix.create` and `video_mix.update`, deleting a mix an output shows, and
    `output.set_video_mix` naming a missing output, then a missing mix;
  - output buses: `output.set_audio_buses` naming a missing output, a list that isn't
    exactly one bus, a virtual camera, a missing bus and a running output moving, and
    `bus.delete` of a bus an output carries, with the graph's reason and blocker;
  - an `opacity` outside 0 to 4, in `item.add` and `item.set_opacity` (every blend
    mode is taken, as the engine draws them all,
    [ADR-0082](../../docs/adr/0082-blend-modes-drawn.md));
  - the filter edits (`mock/filter.rs`, [ADR-0026](../../docs/adr/0026-source-filter-chains.md)):
    a missing owner (a source, output, scene or item) or filter, an empty or duplicate
    filter ID, an audio chain on a `scene` source, a full chain and an index out of range. The master stage and
    outputs ([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)) take
    video filters, and audio filters on the master and an output that carries audio,
    and their filters no scene, source or bus reference, though a file (an asset) is allowed, as the graph allows it; a scene and an item (ADR-0065) take video filters only, and
    `scene.delete`'s and `item.remove`'s inverses re-add theirs. `source.duplicate`
    copies the chains, and `source.delete`'s and `output.delete`'s inverses re-add them; a reference in a filter's settings
    blocks deleting its target, as a source's own does;
  - audio (`mock/audio.rs`, ADR-0028): each audio source's `SourceAudio` with its kind's
    defaults and the master send at 0 dB, copied by `source.duplicate` and dropped by
    `source.delete`; `source.set_audio` on a source with no audio, with nothing to set,
    or setting a `scene` source's fader or mute; the bus ID, name and 16-bus limit,
    deleting the master or a bus a source's settings refer to (a `bus` reference, as
    a `waveform` drawing it holds, #362), an empty `bus.set_fader`, a monitor
    `BusMonitor::problem` refuses (on `monitor.<field>`, after the bus), sends from a `scene` source or a
    source with no audio, removing a missing send, and gains outside −100 to +24 dB;
  - hotkeys: `hotkey.set`'s chord spelling, an action the chord runs already (a chord
    runs several, in bind order, ADR-0208), an action
    `Action::bind_problem` refuses, a wheel chord bound to an action that takes no
    steps (ADR-0112 §3) and a missing named scene, source, output, bus or preset (only
    `cut` exists), in that order, and
    `hotkey.clear` of an unbound chord or of an action it doesn't run, restored in its
    exact order on undo; `hotkey.set_labels` of an unbound chord, then a
    missing or repeated label (ADR-0133). Deleting a scene, source, output, encoder
    profile or bus removes the bindings naming it, with their labels, and lists them in the
    batch result's `removed_hotkeys`; undo restores both.
  - controller bindings (ADR-0122): `binding.set`'s `Trigger::problem`, an action the
    trigger runs already, then the hotkeys' action checks (`check_bindable`, shared),
    and `binding.clear` of an unbound trigger or action. The same deletes remove the controller
    bindings naming what they delete, listed in `removed_bindings`.
  - value bindings (ADR-0178): `binding.set_value`'s `ValueBinding::problem` only, since
    the mock describes no kinds' settings, and `binding.clear_value` of an unknown ID.
    `midi.last_controls` answers the controls `MockEngine::move_control` moved. `midi.last_notes`
    answers no notes: no MIDI input plays here.
  - channels (ADR-0183): `channel.set`'s `ChannelInfo::problem`, `channel.delete` of an
    unknown ID, and `channel.values`, which answers each channel at its default (its
    `off_value` while off) with no driver, since the mock follows no controls.
  - shows (ADR-0210): `show.set`'s `ShowInfo::problem` and the limit of 64, and
    `show.delete` of an unknown ID, which takes the bindings naming the show with it.
    The mock runs no show: the `show.*` run actions and `overlay.*` answer `internal`,
    and `studio.get` reports no `show` and no `overlays`.
  - PTZ cameras ([ADR-0146](../../docs/adr/0146-ptz-cameras-shots-and-actions.md)):
    none unless `MockEngine::with_ptz_cameras` names some, each reachable at pan, tilt
    and zoom 0 and focus 4096. `ptz.list` answers them; a `ptz.*` action on one succeeds
    (`ptz.aim` moves its reported pose and `ptz.home` centres pan and tilt, the rest
    change nothing), on an unlisted camera is `invalid_argument`, and with none listed is
    `action_failed`, as the engine's are. `MockEngine::ptz_actions` lists the actions
    taken. There is no head, so no drive ever moves the pose.

  Error messages may differ; clients match on codes and fields. The mock describes no
  kinds, so it accepts any non-empty builtin kind and any filter kind;
  `MockEngine::with_kinds` only tells it which kinds have audio, and whether video too,
  for their audio defaults (a kind it wasn't told about has no audio). It doesn't check
  whether a builtin source has the chain a filter names, stores settings (a source's
  and a filter's) as sent without checking them or filling in defaults (a `null` in a
  patch removes the entry), and doesn't follow settings references when it looks for
  cycles. `kind.list` answers with no kinds, `kind.describe` and `delete.plan` answer
  `internal`, and its refused deletes carry no `blockers`, except a folder's, a
  label's and a scene's with keyframe scenes. The folder, label and metadata edits
  ([ADR-0024](../../docs/adr/0024-scene-structure.md) §3 and §4: `folder.*`, `label.*`,
  `scene.set_folder`, `scene.set_meta`, `scene.set_options`, `scene.set_camera` and `source.set_meta`, in `mock/organise.rs`)
  make the graph's checks with the protocol's own `check_color`, `check_icon`,
  `SceneMeta::problem` and `SceneOptions::problem` (and refuse a keyframe scene's own
  background or reflections): a missing parent, folder or label, a folder inside itself,
  a folder, scene or timeline filed under the wrong owner (ADR-0222: a scene's own
  folders hold its keyframes and timelines, and go with it on its delete), a
  label listed twice, and no deleting a folder that holds a scene, timeline or folder or a label a
  source, scene or hotkey binding carries (with the graph's `blockers`; scenes carry labels since
  [ADR-0078](../../docs/adr/0078-scenes-carry-labels.md), bindings since
  [ADR-0133](../../docs/adr/0133-labels-on-hotkeys-and-timelines.md)). `label.members`
  lists a label's scenes, sources and bindings as the graph does, but not timelines. Reads report the folders, labels and
  each scene's and source's metadata, `source.duplicate` copies a source's, and undoing
  a scene's or source's delete restores its folder and metadata;
- scene cameras (`scene.set_camera`, in `mock/organise.rs`,
  [ADR-0094](../../docs/adr/0094-scene-cameras.md)): `SceneCamera::validate` with the
  graph's fields, an override on a keyframe scene whether or not its parent has a
  camera (ADR-0128), and removing a parent's camera dropping its keyframes' overrides
  (only when it had one), which the inverse restores; `SceneInfo.camera` reports each scene's own. A camera's motion and
  follow camera ([ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md):
  `scene.set_camera_motion` checked with the protocol's `check_camera_motion`, and
  `scene.set_camera_follow` with `CameraFollow::check`, an item of the scene and a
  `display` or `window` source) belong to the family, refused on a keyframe scene, and
  undoing a scene's delete restores them. So does `scene.set_camera_anchor`
  ([ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md)), refused only
  on a keyframe scene as in the graph, any other anchor kept, and reported as
  `SceneInfo.camera_anchor`. The mock keeps the follow on the scene, as
  0.85 did, with `scene.set_camera_follow` as its own inverse: it doesn't model the
  `follow_pointer` filter that holds it since 0.91
  ([ADR-0120](../../docs/adr/0120-follow-pointer-is-a-filter.md));
  `scene.zoom_camera` is `not_found` for a missing scene, `invalid_argument` for steps
  outside -16 to 16 and `action_failed` without a follow camera, and otherwise changes
  nothing the mock keeps; `scene.drive_camera` and `scene.aim_camera`
  ([ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md)) are checked
  with `camera_aim_check`, then `not_found` or `action_failed` for a scene that draws
  through no camera, and keep nothing, so `scene.camera_aim` always answers the home aim;
  the mock draws no pictures, so `scene.drawn_camera` answers no camera (`not_found` for
  a missing scene);
- keyframe scenes (`mock/keyframe.rs`, [ADR-0049](../../docs/adr/0049-keyframe-scene-model-and-evaluation.md)):
  `scene.create_variant` (refused on a keyframe scene), placement edits addressed to a
  keyframe scene, which write its override of an item in its parent's tree (its own,
  or a group's child at any depth) field by field, `item.clear_override`, and no
  `item.add` or `item.move` into one. An edit that takes an item out of the tree
  drops its overrides, as the graph's `drop_orphans` does, and a parent with keyframe
  scenes can't be deleted (they are the refusal's `blockers`). Each has the graph's
  inverse, so undo restores the overrides; the batch result's `dropped_overrides` stays
  empty. `state.get` reports each keyframe scene's `variant_of` and `overrides`, and
  `live.set` takes a value addressed to one as a parameter of that keyframe's, apart
  from the item's own, as the engine does (protocol 0.53, #846). A keyframe overrides
  an item's effects too
  ([ADR-0088](../../docs/adr/0088-keyframe-scenes-override-item-effects.md)), through
  `item.set_effects` (checking only the list's length and its IDs) and the `filter.*`
  edits on the `keyframe` owner, which copy the item's own effects first where the
  keyframe follows them, with the graph's inverses, and an item's motion
  ([ADR-0099](../../docs/adr/0099-native-motion-modifiers-and-timelines.md)), through
  `item.set_motion` addressed to it (the whole list, checked with the protocol's
  `check_motion` as the item's own is), and its timing in switches into the keyframe
  ([ADR-0129](../../docs/adr/0129-keyframe-timing-and-more-easings.md)), through
  `item.set_timing` (checked with `KeyframeTiming::problem`, an empty timing clearing
  it);
- every collection query, answered from that state with the results
  `jstream-graph`'s `Graph::query` gives for the same edits: `state.get`, `scene.list`,
  `source.list` (ordered by ID), `item.list` (bottom first; `not_found` for a missing
  scene), `output.list`, `encoder.list`, `video_mix.list` and `bus.list` (ordered by
  ID), each at the current `rev`.
  So it keeps everything an edit sets: the canvas, source names, kinds, settings and
  filter chains, each item's placement (its transform, or its geometry and the
  transform view of it), crop, visibility, opacity, blend and motion, each scene's role and
  each item's scene after an `item.move`, each output's kind, target, encoder profile
  and video mix, each profile, each mix, each source's audio, the buses and sends, and
  the hotkey bindings with their labels (in `state.get`, ordered by chord), and the
  controller bindings (ordered by trigger, omitted while there are none) and value
  bindings (ordered by ID, likewise).
  `video.snapshot` is not one of those reads, nor are the frame sheets (`video.frames`,
  `scene.switch_and_watch`): the mock has no compositor and answers them with
  `internal`, as it does for any protocol variant it does not implement;
- outputs as the engine (`jstream-core`) keeps them: a configured output starts
  `stopped` and is forgotten once deleted. `MockEngine::with_output` declares an output
  the way `Engine::with_output` does: it can be started, stopped and read with
  `output.status`, but it is not in the collection, so `output.list` and `state.get`
  don't report it and `output.set_key` answers `not_found` for it. It runs no
  encoders and writes no files, so `output.status` reports no encoder session, zero
  sessions and no `recording_file` or `recordings_folder`; its
  `cleartext` follows the output's kind by the engine's rule (a key sent in the clear,
  or a cast's media);
- the pairing calls (`pairing.start`, `pairing.answer`, `device.list`, `device.revoke`) answered with
  `unsupported`, as the in-process engine answers them: only a server in front of a
  session serves them
  ([ADR-0057](../../docs/adr/0057-server-answers-credential-calls.md)), and the UI
  settings calls (`ui_settings.get`, `ui_settings.set`) the same way
  ([ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md));
- the project calls (`collection.open`, `collection.new`, `collection.save`,
  `collection.save_as`, `collection.revert`, `collection.info`) answered with `unsupported`, as an engine whose host named no
  collection file answers them: the mock keeps no file
  ([ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md));
- `plugin.install` answered with `unsupported`, since the mock can't run a plugin, and
  `plugin.grant`, `plugin.enable` and `plugin.uninstall` with `not_found` (entity
  `plugin`), as the engine
  answers them for a plugin that isn't installed: none ever is in the mock, so
  `plugin.list` lists none;
- `plugin.clap_scan` answered as an engine that hosts no CLAP plugins (`available`
  false, with the reason "the mock engine hosts no CLAP plugins"), and
  `plugin.clap_rescan` with `unsupported`;
- `profile.get` answered with an empty profile: the mock draws nothing and reads no
  threads ([ADR-0103](../../docs/adr/0103-per-item-performance-profile.md));
- `effect.enable` answered with `invalid_argument` on `kind_id`, as an engine that loads
  no effect packs answers it: the mock quarantines nothing;
- `codec.downloads` listing none, and `codec.download` and `codec.delete` answered with
  `invalid_argument` on `download_id`, as an engine with no codec backend answers them,
  unless `MockEngine::with_codec_downloads` offered downloads: then they are listed, and
  the actions mark one installed or not, fetching nothing;
- `pack.write`, `pack.delete`, `pack.list` and `pack.read` answered with `unsupported`,
  as an engine that watches no packs folder answers them
  ([ADR-0097](../../docs/adr/0097-agents-write-effect-packs.md)): the mock has no disk;
- `values.set` and `values.list` as the engine runs them
  ([ADR-0102](../../docs/adr/0102-page-api-for-browser-sources.md) decision 7): the same
  name, size and 256-name checks, `values.changed` only when something changed, and no
  `rev`;
- the stream-key actions with the engine's checks and errors. `output.set_key` answers
  `not_found` for an output not in the collection, then `invalid_argument` (field
  `key`) for an empty or over-long key, or one with whitespace, control or non-ASCII
  characters; `output.clear_key` always succeeds. The engine's `action_failed` for a
  key set while that output's start is still opening (#343) has no counterpart: a mock
  `output.start` settles within the call, so no start is ever opening.
  The keys live in memory, outside the collection: no `rev`, no event. As in the
  engine, an applied batch, undo or redo that deletes an output or changes its
  `OutputKind::key_server` (another scheme, host or port) removes its key (#343).
  `output.status` reports `key_set` from them, and `MockEngine::stream_key` lets a
  client test check what was stored. Unlike an
  `Engine` built without `with_key_store`, which answers `action_failed`, the mock
  always has a store, so clients can test the whole flow;
- `audio.reset_loudness`, which succeeds and does nothing: the mock has no mixer, so it
  emits no `meters.tick` either (`MockEngine::emit` can inject one);
- per-client undo and redo (`history.undo`, `history.redo`,
  [ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)). Each batch is a step built
  from the same inverse edits `jstream-graph` returns: a removed item comes back at its
  index with its placement in its own form (transform or geometry), crop, visibility,
  opacity and blend, a deleted scene at its position with its role and items, `item.move`
  back to the item's previous scene and index, `scene.set_role` back to the previous
  role, a deleted source with its
  settings, `duplicated_from` and filters, each filter edit to the chain as it was,
  `item.set_source` back to the item's previous source, a deleted bus with its fader
  and sends, a deleted source's audio and sends, and each audio edit back to the values
  it replaced; a placement, crop or
  visibility edit undoes with the `scene_id` it was sent with, a deleted output comes
  back with its encoder profile, video mix and filters and the hotkeys its delete
  removed, hotkey and controller binding edits undo to the binding as it was, encoder profile and video mix
  edits undo to the profile or mix as it was,
  and `canvas.set_size` undoes to the previous size, `canvas.set_frame_rate` to the previous rate, and `canvas.set_blending` to the previous
  space. The checks run in the engine's order (the key, then `expected_rev`, then
  `history_empty`). The result carries `step_rev` and both depths, a new batch clears
  the client's redo stack, undoing the `output.create` of a running output fails with
  the graph's `invalid_argument` and keeps the step, the history is bounded
  (`MockEngine::with_history_limit`, 100 by default) and a session's history goes when
  its `MockControl` is dropped. Conflicts are **stricter than the engine's**: once
  another client has changed the collection since a step was last applied or undone,
  undoing or redoing it fails with `undo_conflict` naming the first such change, and
  the step is dropped, where the engine refuses only a change that touches what the
  step touches. So an undo that succeeds against the mock succeeds against the engine
  too, but not the other way round;
- live values ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)): `live.set` with
  the engine's checks in its order (1 to 256 values, each a setter
  `is_live_adjustable` takes, a fader's carrying its gain alone (`live_problem`), at most
  16 open gestures per client, a `send.set` naming a send that exists
  (`values.<n>.bus_id`), then each value as a batch edit named `values.<n>`), each
  key of a source's or a filter's settings patch a parameter of its own, and an item's
  opacity, each fader and each send one each
  ([ADR-0091](../../docs/adr/0091-source-settings-as-live-values.md),
  [ADR-0213](../../docs/adr/0213-number-drags-follow-live.md); describing no
  kinds, it doesn't check their `live` flags), takeover of a parameter another gesture
  holds, `live.cancel` (a no-op for a gesture that isn't open), `live.list`, a batch's
  `ends_gesture` (`invalid_argument` unless the client has it open, checked after the
  idempotency key and before `expected_rev`, as the engine does), live values
  dropped with their item, source, filter, bus or send, and a session's gestures expiring when its `MockControl` is
  dropped. It emits `live.changed` with each `live.set`'s values and `live.ended` after
  the commit's `state.changed`. With no render thread and no clock, it doesn't coalesce
  `live.changed` (the engine sends at most as many) and lets go of a committed
  gesture's values at once;
- `state.changed` events carrying the request ID (and `cause` for an undo or redo), and `output.start`/`output.stop`
  reported as `output.state_changed` events (`starting` → `active`, `stopping` →
  `stopped`). `MockEngine::emit` injects any other event;
- the program and preview scenes with the engine's rules
  ([ADR-0030](../../docs/adr/0030-studio-state-and-scene-switching.md)): `scene.switch`
  and `studio.set_preview` (`not_found` for a missing scene, no `rev`), `studio.set_warm`
  (`invalid_argument` past `MAX_WARM_SCENES` or past `MAX_WARM_GPU_MIB` on `gpu_mib`; it
  only keeps the numbers for `studio.get`, since the mock runs no sources), `scene.warm`
  and `scene.cool` (ADR-0288: `invalid_argument` for a keyframe scene, at most
  `MAX_WARM_SCENES` kept, the oldest let go, and a switch to it ends its warming);
  `studio.get`'s `warm` lists the Preview scene (unless it is on program) and the warmed
  ones, each ready at once, since the mock keeps no budget it reports no kept-warm, bound
  or recent scene, and `studio.warm_changed` follows each change to that list),
  `studio.set_rendering` (`invalid_argument` for a `screen_space_steps` that isn't one
  of `SCREEN_SPACE_STEPS`, a `max_probe_resolution` that isn't one of
  `PROBE_RESOLUTIONS`, a `model_resolution` that is neither 0 nor in
  `MODEL_RESOLUTION_RANGE`, a `min_model_resolution` outside it, a
  `model_antialiasing` that isn't one of `MODEL_ANTIALIASING`, an unknown
  `model_post_antialiasing`, a `model_temporal_history` that isn't one of
  `TEMPORAL_HISTORY`, or a 3D model limit outside its choices,
  `RenderFeaturesChange::model_limit_refusal`; it only keeps the switches for `studio.get`, since the
  mock draws nothing), `item.show`,
  `item.hide` and `item.toggle` as the engine applies them (the `item.set_visible`, a
  `rev` and `state.changed`, logged for undo conflicts but no undo step, with no effect
  to play, [ADR-0101](../../docs/adr/0101-item-show-hide-actions.md)), `source.mute` and
  `bus.mute` the same way (the `source.set_audio` or `bus.set_fader` mute, nothing for a
  mute already set, `not_found` for a missing target and the edit's refusals,
  [ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)), `item.trigger_motion`
  (#1107: `not_found` for a missing item, `invalid_argument` for a malformed
  `modifier_id`, and otherwise nothing, since the mock draws nothing), `studio.get`,
  and `studio.changed` for each and after a batch, undo or redo that creates the first
  scene or deletes the program or preview scene. The mock knows only the initial `cut`
  preset ([ADR-0029](../../docs/adr/0029-transitions.md)): `state.get` reports it, every
  switch cuts and reports it, a switch naming another preset is `not_found`, a
  switch's `via` is refused as the engine refuses it (`invalid_argument` past
  `MAX_VIA`, on the destination or on a repeat of the stop before; `not_found` for a
  missing scene) except that the mock, which keeps no families, doesn't check that a
  stop is in the destination's family, and the
  `transition.*`, `scene.set_transitions` and `item.set_transition` edits answer
  `internal`. Timelines ([ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)) are
  stored and checked as the graph checks them (`timeline.set`: the scene exists,
  `TimelineInfo::problem`, an ID no other scene holds and at most `MAX_TIMELINES` in a
  scene; `timeline.delete`; undoing a scene's delete restores its timelines), and
  `timeline.play`, `timeline.seek` and `timeline.stop` send `timeline.changed` and list
  what plays in `studio.get`. The mock keeps no clock: a timeline it plays stays where
  it started until it is stopped or deleted (`removed`), never ending, looping or firing
  a cue, and a play's delay and the triggers are ignored. `source.restart` and
  `source.seek` answer `internal`. So do keyframe tracks
  ([ADR-0116](../../docs/adr/0116-keyframe-tracks.md)): `scene.set_keyframe` answers
  `internal`, and `studio.get` lists no placed keyframe;
- `capture.targets`, answered with one made-up 1920×1080 primary display whose ID is
  `MOCK_DISPLAY`, then one 1280×720 window, "Mock window", whose ID is `MOCK_WINDOW`,
  then one webcam, "Mock webcam", whose ID is `MOCK_DEVICE`, with a 1080p30 MJPEG and a
  720p60 NV12 format and two controls, `brightness` (0 to 255, no auto) and `exposure`
  (-11 to -2, auto on); a `camera_controls` setting is stored and sets nothing;
- `jtunnel.senders`, answered `on: false` with no senders: the mock runs no JTunnel
  receiver, so it never sends `jtunnel.senders_changed`;
- `cast.devices`, answered `scanning: false` with one made-up device, "Living Room TV"
  (a `Chromecast`, ID `mock-cast-device`): the mock sends no mDNS query, so it never
  sends `cast.devices_changed`, and a cast output's start plays nothing;
- `font.list`, answered with `MOCK_FONTS`, two made-up fonts of one family ("Mock Sans"
  Bold and Regular) whose files don't exist;
- `source.sizes`, answered with every source and no size, depth, `duration_ms`, objects or textures,
  since the mock makes no frames and plays no files, so it never sends
  `source.size_changed`; a source `MockEngine::with_load_error` names reports that
  `error`, so a client's handling of a failed load can be tested;
- `filter.assets`, answered with the files `MockEngine::with_filter_asset` set (none
  otherwise: the mock reads no files), so a client's handling of a filter's failed
  file can be tested;
- `activity.list`, answered with no entries and the host's clock as `now_ms`: the mock
  keeps no activity log ([ADR-0083](../../docs/adr/0083-activity-log-over-the-protocol.md));
- the deprecated privacy calls, as from the engine
  ([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md) §4):
  `privacy.set` is refused with `unsupported`, `privacy.get` reads off, and no
  `privacy.changed` is sent;
- event streams that end, after what they have buffered, when their `MockControl` or
  the engine is dropped, the way a socket's streams end when it closes. An ended stream
  stays ended: later events, including those other sessions cause, never reach it.

Its futures are always ready. It has no persistence, credential store or real
outputs, and answers a protocol variant it doesn't know with `internal`.

The mock re-implements these checks and reads rather than calling
`jstream_graph::Graph::apply` and `Graph::query`. `jstream-graph` is also layer 2, and
[R-ARCH-002](../../docs/RULES.md#R-ARCH-002) allows only strictly lower layers, even
for dev-dependencies, so the dependency would need a layering change. The duplication
is small, and both crates' tests run the shared fixture `jstream_protocol::parity` (a
dev-dependency with the `fixtures` feature): one batch that builds a collection with
its outputs and filter chains on a source, the master and an output, the exact answer to
every read of it, and the exact error for batches rejected against it, RTMP URL,
recording path, filter and audio rejections included. The mock's
undo test tears that collection down in one batch and checks that undo gives back
exactly the fixture's state, which `jstream-graph`'s inverse property test guarantees
for the graph.
If the mock and the graph drift apart on any of those, one of the two tests fails. The
mock's own tests pin the remaining shared error paths.

### WebSocket client

`WsControl` (feature `ws`, off by default) implements `Control` over the engine's
WebSocket API, served by `jstream-server`. The feature's dependencies are declared per
target, so a `wasm32` build never pulls tokio, even with `ws` on, and a native one never
pulls `web-sys`.

- **Transport:** `tokio-tungstenite` on native targets, with no TLS feature: plain
  `ws://` only for now, so no `rustls` or `ring` is in the tree. TLS (rustls with the
  ring provider, [R-DEP-006](../../docs/RULES.md#R-DEP-006)) is an open question below.
  On `wasm32` it is the browser's `WebSocket` through `web-sys`
  ([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)), which takes `ws://` and `wss://`
  (the browser does TLS).
- **No runtime required of the caller.** Natively, `WsControl::connect` starts one
  thread per connection running a single-threaded tokio runtime. Every future and
  stream it returns is completed through tokio's channels, which work under any
  executor, so the CLI's thread-parking `block_on` and the MCP stdio loop drive it as
  they drive the mock. In the browser there is one thread: the socket's handlers run on
  the page's event loop and complete calls and feed streams through `futures-channel`,
  so the UI's executor (`wasm-bindgen-futures`) drives them.
- **Connection:** `ws://<host>:<port>`, with `/api/v1/ws` (`WS_PATH`) when the URL has
  no path, always with the control token
  ([ADR-0006](../../docs/adr/0006-mcp-full-access.md)). It goes in the upgrade request
  rather than the URL, so it stays out of logs: an `Authorization: Bearer` header from
  native clients, and from browsers, which can't set that header, two subprotocols in
  `Sec-WebSocket-Protocol`: `jstream` and `jstream.token.<token>`
  ([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)). The server selects `jstream`; the
  browser client fails the connection if it selects anything else. With an empty token
  the browser client offers no token subprotocol: the browser's cached HTTP Basic
  credentials, whose password is the control token, carry it instead (when the engine
  served the page behind Basic). A token that isn't an
  HTTP token (RFC 7230 `tchar`s) can't be a subprotocol and fails `connect`; the
  daemon's tokens are hex. `jstream-server` accepts both
  ([jstream-server › Design](../jstream-server/README.md#design)). The caller supplies the token (the CLI
  reads it from a token file). The server validates `Host`, and `Origin` when present;
  browsers set `Origin` themselves (`WsConfig::origin` is ignored there), and the
  native client sends the server's own origin (`http://<host>:<port>` of the URL)
  unless `WsConfig::origin` names another.
- **Session:** `hello` is the caller's first call. Requests get the IDs `req_1`,
  `req_2`, … per session, and the server reports the `state.changed` event a call
  causes with that same ID. The connection thread routes each `response` or `error` to
  its waiting call by request ID (`welcome`, and an error without an ID, answer the
  oldest pending `hello`) and fans `event`s out to the subscriptions. Binary messages
  (array buffers, in the browser) are parsed as `BinaryFrame`s and queued for the stream `binary()` last opened, at
  most 16 (`BINARY_BUFFER`), dropping up to a keyframe when full; an unreadable one is
  skipped. The server opens its own side of the channel after `hello`, so frames
  arrive once a `preview.subscribe` succeeds.
- **Failures are `Disconnected`.** An invalid URL (or a `wss://` one, natively), an
  unreachable engine, or a refused upgrade fails `connect`. Natively the reason names
  HTTP 401 for the token and 403 for `Origin` or `Host`; a browser doesn't tell the page
  why an upgrade failed, so there the reason covers all three, and a URL the page's
  Content Security Policy blocks too. The browser client ends the session on the
  socket's `error` event as well as on `close`, because `error` is not always followed
  by `close` (Chromium sends none when CSP refuses the URL); the first of the two sets
  the reason. When the socket closes, pending and later calls fail with
  `Disconnected` carrying the reason (the server's close reason when it gave one), and
  every event stream ends after what it buffered. Dropping the `WsControl` closes the
  socket. Reconnecting is the caller's choice (a new session, then re-read the state),
  because a new connection may get a new `client_id`.

The native client's end-to-end tests live in `jstream-server`, which runs a
`MockEngine` behind a real server on a loopback port and drives it with this client.
The browser client is tested end to end through the web UI: Playwright drives
`jstream-ui` in Chromium against a mock daemon, connecting, failing to connect (a
refused upgrade, and a URL the page's policy blocks) and calling the engine
([jstream-ui end-to-end tests](../jstream-ui/tests/e2e/README.md#tests)). It also
type-checks in CI's `wasm32` build, and the URL and token handling and the choice of
the reason a session ended with, which it shares, are unit-tested natively
(`ws_config.rs`).

### Open questions

1. **Backpressure.** The client's own event buffers are unbounded. `stats.tick` (protocol
   0.6) is emitted about once a second while the pipeline runs (and, since 0.48, while
   idle too when the host started the engine's heartbeat), and a slow subscriber of
   it, or of meters, would grow without limit. Bounded buffers that
   drop the oldest events (a gap in `rev` already shows a missed `state.changed`) are
   the likely client-side answer
   ([protocol open question 7](../jstream-protocol/README.md#open-questions)). The
   server side is built: `jstream-server` gives each connection a bounded buffer and, on
   overflow, drops the queued events and sends one `events.dropped` notice
   ([ARCH › Control protocol](../../docs/ARCHITECTURE.md#protocol)). `WsControl` passes
   it on to every subscriber like any other event, and they re-read state with
   `state.get`. The mock and the in-process engine never send it.
2. **Request IDs.** The implementation assigns them. A caller that wants its own
   (correlating with an external log) would need `call` to take a `Request`.
   `jstream-server` works around it by mapping session IDs back to wire IDs
   ([jstream-server › Design](../jstream-server/README.md#design)).
3. **Browser client.** Settled and built: `web-sys`'s `WebSocket` on `wasm32`, with the
   token in a subprotocol ([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)). It is
   tested end to end through the web UI (above); a test of the client on its own
   (wasm-bindgen-test against a server) is still open.
4. **TLS.** `wss://` needs a TLS feature of `tokio-tungstenite` (rustls with ring) and
   its wiring. `ring` is already on the lint-deps native-code allowlist, for
   `jstream-outputs`' RTMPS, so that part needs no further governance change.
5. **Timeouts.** `connect` and calls have no timeout of their own; a caller that needs
   one wraps the future. A connect timeout and keep-alive pings may belong here once
   remote (non-loopback) use exists.
