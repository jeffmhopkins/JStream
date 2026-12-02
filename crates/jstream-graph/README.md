<!-- @doc
id = "CRATE-jstream-graph"
title = "jstream-graph"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-graph

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-graph/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-graph", "docs/ARCHITECTURE.md#data-model", "crates/jstream-protocol/README.md#design", "crates/jstream-protocol/README.md#calls", "crates/jstream-protocol/README.md#placement", "crates/jstream-protocol/README.md#batches"]
-->

The scene graph of a collection, and the only code that changes it. Layer 2: plain data,
no GPU, no I/O, no `unsafe`. It depends on
[`jstream-protocol`](../jstream-protocol/README.md): its edits are the protocol's `Edit`s,
its IDs are the protocol's ID types, and its errors are the protocol's `ProtocolError`
codes, so the engine passes them to clients unchanged. A keyframe scene's overrides are
[`jstream-anim`](../jstream-anim/README.md)'s `Keyframe`, instantiated with the
protocol's types (`Overrides`).

**Model** (`model/`, [ARCH › Data model](../../docs/ARCHITECTURE.md#data-model)):
- `Graph`: the `State` plus its `rev`, and the kind descriptors it validates `builtin`
  sources against. The engine supplies them (`Graph::with_kinds`, and
  `Graph::without_kinds` for an effect pack that's gone); they are not
  collection state, and `Graph::new()` describes only the built-in transition kinds
  (`cut`, `fade`, `move`), which every graph has. `Graph::with_rev` sets the `rev` of a
  collection the engine opens in another's place
  ([ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md)).
- `State`: the `canvas` (default 1920×1080), the `base_fps` (30, or 60, ADR-0119), the
  `blending` space (`srgb`, or `linear`, ADR-0126), the `sources`, keyed by ID, the `scenes`
  in display order, the `outputs`, keyed by ID, the `encoders` (encoder profiles),
  keyed by ID, the `video_mixes`, keyed by ID, the `buses`, keyed by ID and always
  holding the master, the `sends`, keyed by bus and source, the master stage's filter
  `Chains` (`State::master`,
  [ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)), the `folders`
  and `labels`, each in its own order, the
  `hotkeys`: each `Chord` bound to the protocol `Action`s it fires, in bind order (ADR-0208)
  ([ADR-0040](../../docs/adr/0040-scene-structure-overrides-shared-groups-and-hotkey-targets.md)
  §3), with the labels each binding carries beside them (`hotkey_labels`,
  [ADR-0133](../../docs/adr/0133-labels-on-hotkeys-and-timelines.md)), the `bindings`:
  each controller `Trigger` bound to the `Action`s it fires, likewise
  ([ADR-0122](../../docs/adr/0122-controller-input-midi-and-one-binding-system.md)),
  the `value_bindings` by ID, each a control or live-data field driving a number
  ([ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md)),
  and the `transitions`: the presets, keyed by ID, and the default. A hotkey or
  controller binding always names objects that exist. A new state holds one preset, `cut`, as its default.
  Each `Output` has its own `Chains` too: a video chain, and an audio chain when it
  carries audio. `State::show_scene` names the internal show scene, an ordinary scene of
  `scenes` the engine draws over program (ARCH › Data model): `Graph::set_show_scene`
  sets it, refusing a scene that doesn't exist or that a `scene` source, a settings
  reference or a video mix already shows; it is not a revision, a batch keeps it, a
  batch that deletes its scene clears it, and the collection file saves it (see Shows). While it is set, `source.create` of a `scene`
  source, a settings value referencing it and a video mix showing it are
  `invalid_argument` (`not_the_show_scene`), and `scene.list` and `state.get` leave it out.
- `Source`: a single shared instance with an ID, a name, a `SourceKind` (`builtin` by
  kind ID, or `scene`, a nested scene) and its `Settings`: every parameter of its kind,
  or none for a `scene` source. `item.add` places an existing source by reference,
  so one source can sit in many scenes, or several times in one, and is still one
  capture. `source.duplicate` makes a separate copy under a new ID and records the
  original in the copy's `duplicated_from`, a plain link that is no dependency edge:
  the original may be deleted, and reads then omit the link. Removing an item never
  deletes its source. A source also has its filter `Chains`, a video and an audio
  chain of `Filter`s (an ID unique within the source, a kind, `enabled` and complete
  settings), at most `MAX_CHAIN_FILTERS` (8) each
  ([ADR-0026](../../docs/adr/0026-source-filter-chains.md)). An audio source (its kind
  has audio, or a `scene` source) also has its `SourceAudio`
  ([ADR-0028](../../docs/adr/0028-audio-model-v2.md)). Every source carries a set of
  labels and a favourite flag (ADR-0024 §4).
- `Scene`: a name, a `role` (`scene` or `group`, ADR-0024 §1; it changes no behaviour
  here), its `transition_in` and `transition_out` overrides, the folder it is filed in,
  if any, its `SceneMeta`, its `camera` if it is a 3D scene (ADR-0094; a keyframe
  scene's is an override of its parent's), its camera's `camera_motion` (ADR-0113, a
  family's only; its follow camera, `Scene::camera_follow`, is read from its items'
  `follow_pointer` effects, ADR-0120), the item of it its camera rides with,
  `Scene::camera_anchor` (ADR-0164, a family's only), its `timelines` ordered by ID
  (ADR-0115), and its items in stacking order, bottom
  first, and its PTZ `ptz_shots` (ADR-0146: a preset or a pose per named camera, where a
  keyframe scene's shot for a camera replaces its parent's and
  `State::effective_ptz_shots` reads the result). A keyframe
  scene has `variant_of`, naming its parent, its `Overrides` and no items;
  `State::shown_items` gives the items any scene draws, a keyframe scene's being its
  parent's at their effective values. A scene's `filters` (ADR-0065) are `Chains` whose
  audio chain is always empty; a keyframe scene has none.
- `Folder` and `Label`: a folder has an ID, a name, an optional parent folder and an
  optional scene it belongs to (ADR-0222: it then holds that scene's keyframe scenes and
  timelines), and a label an ID, a name, a colour and an optional icon (ADR-0024 §3 and §4). They organise
  only. `Graph::with_sample_labels` gives a graph with no labels the prototype's four
  samples (Intro / outro, Gameplay, Overlay, Sponsor) without changing its `rev`; the
  engine calls it when it creates a collection file.
- `Item`: the source it places, a `Placement`, a `crop`, `visible`, an `opacity` from
  0 to 1 and a `BlendMode`, its `ItemTransition`
  ([ADR-0029](../../docs/adr/0029-transitions.md)), and its `effects`
  ([ADR-0065](../../docs/adr/0065-scene-chains-and-item-effects.md)), a video chain of
  `Filter`s, which `Item::effects` returns in order, first first. `Placement` is
  one of [ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md)'s two forms: a
  `Geometry` (a box on the canvas) or a `Legacy` 0.3 `ItemTransform`, kept exactly as
  written. Only an edit changes the form.
  `item.set_source` changes the source and keeps the rest, the item's ID and its
  stacking position, so it converts the item between a reference and a clone
  ([ADR-0023](../../docs/adr/0023-placements-references-and-clones.md)).
- `Preset`: a transition preset ([ADR-0029](../../docs/adr/0029-transitions.md),
  [ADR-0037](../../docs/adr/0037-kind-descriptors-for-transitions-and-plugins.md)): an
  ID, a name, a transition kind, `duration_ms`, `easing` and its complete settings.
- `Bus`: an ID, a name, a fader (`gain_db`, `muted`) and an optional monitor
  (`monitor()`, the protocol's `BusMonitor`: an output device and a tap point, 0.42). The master bus (`master`,
  `MASTER_NAME`) is in every state; at most `MAX_BUSES` (16, the protocol's
  `MAX_BUSES`) buses in all. A send is a
  gain in dB from a source into a bus.
- `Encoder`: an encoder profile, an ID, a name and the protocol's `EncoderProfile`.
  `State::encoding_of` gives the encoding an output starts with.
- `VideoMix`: a video mix, an ID, a name and the protocol's `VideoMix` (an input, a
  resolution and a divisor of the base frame rate).
- `Output`: an ID, an `OutputKind` (so far RTMP to a generic URL or to a YouTube
  broadcast by its ID, a recording into a folder, a new file each start, or to one MP4
  file ([ADR-0262](../../docs/adr/0262-a-recording-output-records-into-a-folder.md)), the virtual camera, which has
  nothing to check, or a cast to a Google Cast device by its ID, with the name it had
  when it was picked,
  [ADR-0282](../../docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)), the encoder profile it uses, if not the default (a virtual
  camera encodes nothing, so it ignores its profile), and the video mix it shows, if
  not the program (a virtual camera keeps the mix it names but shows the program). Whether it
  runs is the engine's runtime state, and its stream key is in the OS credential store,
  never here ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).

**Applying edits** (`apply.rs`): `Graph::apply(edits, expected_rev)` (or `apply_batch`)
checks `expected_rev` (`rev_conflict`) and rejects an empty batch (`empty_batch`). Then it
applies the edits in order to a working copy of the state. The first edit that fails
aborts the batch with `not_found`, `already_exists` or `invalid_argument` (field
`edits.<n>.<field>`), and nothing changes. On success the copy replaces the state, `rev`
goes up by exactly one, and the result (`Applied`) carries the **inverse batch** and what
the batch **touched**. `Graph::with_values(edits)` is the other way in: a copy of the
graph with each edit that applies applied, skipping any that fails, at the same `rev`,
with no inverse, applied in place on one clone, which is made again without an edit
that fails. The engine draws open gestures' source and filter settings, opacities and
gains, and driving value bindings, through it
([ADR-0091](../../docs/adr/0091-source-settings-as-live-values.md),
[ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md),
[ADR-0213](../../docs/adr/0213-number-drags-follow-live.md)); `State::filter` finds the
filter a live value names, as `filter.set_settings` finds it, so the engine can check its
kind's `live` flags.
`Graph::place_keyframe` records the keyframe each placed scene is switched to
([ADR-0116](../../docs/adr/0116-keyframe-tracks.md),
[ADR-0118](../../docs/adr/0118-placed-keyframes-on-the-graph.md)) on the graph itself:
`apply` keeps the field, the collection file never stores it, and it is not a revision.
`State::placed_keyframe` reads it back (only while the keyframe scene is still one of
the scene's), and `State::draws` tells whether a root draws a scene through scene
sources. `Graph::with_placed_keyframes` is a copy with a different map, for a caller
that does not want to change the graph it has.

- **Inverses** are computed from the state before each edit, and the batch's inverse is
  its edits' inverses in reverse order. They are plain protocol edits, as the protocol's
  Undo design requires: removing an item is undone by `item.add`, then `item.reorder`,
  `item.set_crop`, `item.set_visible`, `item.set_transition`, `item.set_locked`,
  `item.set_motion` and `item.set_effects_space` only where the item
  differed from what `item.add` produces, and deleting a scene by `scene.create` (carrying its `role` for a
  group), `scene.reorder`, `scene.set_transitions` when it had an override, and each
  item's restore. The inverse carries no `expected_rev`: the engine's per-client undo
  history (in `jstream-core`) chooses it.
- **Touched sets** (`touched.rs`, [ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)):
  `Touched::of(edits, inverse)` names, from a batch's edits and its inverse's (so a
  delete also names what it removed), the objects created or deleted, the objects used
  (an item's scene and source, both sources of an `item.set_source`, a `scene`
  source's scene, a duplicate's original, the scene an `item.move` names, the profile
  an `output.set_encoder` names, the mix an `output.set_video_mix` names, the bus an `output.set_audio_buses` names, a `scene`
  mix's scene, a send's source and bus, the preset a scene override or
  `transition.set_default` names, the labels a `source.set_meta` or `scene.set_meta`
  puts on), the properties set (names, a scene's role, an
  item's placement, crop, visibility, opacity, blend, effects in a keyframe, index and
  source, each settings
  parameter, a filter's switch, settings parameters and index, an output's target,
  encoder and mix choices, a profile's encoding, a mix's spec, each audio field a
  `source.set_audio` or `bus.set_fader` sets, a bus's monitor, a send's gain, a preset's fields, a
  scene's transition overrides and options, an item's transition settings), and whether the
  scenes' order, the canvas size, the base frame rate, the blending space or the default preset was set. A send is an object of its own, so two sources'
  sends into one bus don't conflict, and deleting a bus conflicts with every change to
  its sends. An edit it doesn't know marks the set as conflicting with
  everything. `conflicts_with` is the undo rule the engine's history applies to other
  clients' later batches: one set creates or deletes an object the other touches, both
  set the same property, both set the scenes' order, both set the canvas size, both set the base frame rate, both set the
  blending space, or both set the default preset.
- **Settings** ([ADR-0025](../../docs/adr/0025-typed-settings-kind-descriptors.md)):
  `source.create` of a `builtin` source needs a source kind the graph describes (a
  filter or transition kind, such as a scanned CLAP plugin's, is `invalid_argument` on
  `kind.kind`, naming its category), checks each
  given value with the protocol's `ParamDescriptor::check`, and stores the complete map
  with defaults filled in. `source.set_settings` checks and applies a patch (`null`
  resets a parameter to its default) and its inverse is the patch of the old values.
  `source.rename` renames. `source.create` rejects a `duplicated_from` naming the new
  source itself, and accepts one naming a missing source, as `source.delete`'s inverse
  may need after the original went first. A reference to a missing scene, source or
  bus is `not_found`, and
  a `source` reference restricted to `media` needs a source whose kind produces it.
- **References are never left dangling.** `source.delete` is rejected while an item
  places the source or a setting refers to it, `scene.delete` while a `scene`
  source or a video mix shows the scene or a setting refers to it, and `bus.delete`
  while a setting refers to the bus (a `waveform` or `spectrum` drawing it, #362) or an
  output carries it. The
  `invalid_argument` lists every blocker in `blockers` (`deps::blockers`, the reverse
  of the cycle check's edges, plus the mixes and outputs): the item (`source_id`), the `scene`
  source (`kind.scene_id`), the mix (`mix.input.scene_id`), the output (`audio_buses`), the setting
  (`settings.<param>`), a filter's setting (`filters.<filter_id>.<param>`) or a transition
  preset's setting, such as a stinger's scene (entity `transition`, `settings.<param>`). The client removes them first, in the same batch if it likes,
  or sends the batch `delete.plan` returns. Rejecting rather than cascading keeps each
  edit's effect, and its inverse, limited to the object it names.
- **Canvas and geometry** ([ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md)):
  `canvas.set_size` accepts each side from 1 to `MAX_CANVAS_EDGE` (8192) and moves no
  item. `item.add` stores its `geometry`, or else its `transform` (the identity when
  omitted) as a legacy placement; sending both is `invalid_argument`.
  `item.set_geometry` and `item.set_transform` replace the placement, and each one's
  inverse restores the previous placement in its own form, so a conversion undoes to
  `item.set_transform`. A geometry is checked before it is stored: a positive size and
  perspective and finite corners, each failure naming its field
  (`edits.N.geometry.size`). Any tilt, turn, depth and perspective the compositor can
  draw is accepted from protocol 0.34 (ADR-0050; `ItemGeometry::check_drawable`, else
  `edits.N.geometry`); before, a non-neutral one was `invalid_argument`. A legacy
  transform isn't checked beyond being finite: it keeps its 0.3 meaning (ADR-0022),
  and the compositor draws one it can't place as nothing (#1130).
  A geometry's `flip_h` and `flip_v` are part of it, so they are stored, undone and
  persisted with it (the collection file writes them only when set).
  `item.set_opacity` (optionally addressed by `scene_id`, like the placement edits) and
  `item.add`'s `opacity` accept 0 to `MAX_OPACITY` (4; above 1 a gain on the item's
  light, #1101), as do keyframe overrides; `item.set_blend` and `item.add`'s `blend`
  accept every mode, which the compositor draws
  ([ADR-0082](../../docs/adr/0082-blend-modes-drawn.md)). Each is undone by
  the previous value, and removing an item restores both. `canvas.set_blending` sets the
  collection's blending space, `srgb` in a new one, undone by the previous space
  ([ADR-0126](../../docs/adr/0126-one-set-of-blend-modes-and-a-blending-space.md)).
- **Filters** (`filter.rs`, [ADR-0026](../../docs/adr/0026-source-filter-chains.md)):
  every filter edit first refuses a keyframe scene as a `scene` owner (`invalid_argument`
  on `owner`: it shows its parent's filters). The `keyframe` owner, an item's effects as
  a keyframe scene shows them
  ([ADR-0088](../../docs/adr/0088-keyframe-scenes-override-item-effects.md)), is checked
  as `item.set_effects` checks its scene (on `owner`); where the keyframe follows the
  item, the edit first copies the item's own effects into its override, and its inverse
  is then `item.clear_override` of `effects`. Its chain checks are an item's. Every
  filter edit on it touches the item's effects property in the keyframe, the one
  `item.set_effects` and `item.clear_override` of `effects` touch, so an undo of any of
  them conflicts with another client's later change there (ADR-0032).
  `filter.add` checks, in order, the owner (a
  source, an output, the master stage, a scene or an item), the filter ID (non-empty,
  unused on the owner), that the owner has the chain (a source: video if its kind
  produces video, audio if it produces audio and it is not a `scene` source; the master
  and every output: video, and audio for the master and an output that carries audio,
  ADR-0080, an output that doesn't exist being `not_found`; a scene and an item: video
  only, [ADR-0065](../../docs/adr/0065-scene-chains-and-item-effects.md)), that the
  chain has room, that the kind is a filter kind of that chain (`kind`), that a master
  or output filter's settings hold no scene, source or bus reference (a file, an
  asset reference, is allowed: it is no edge), the
  settings exactly as a source's, the index, and the cycle check (a source's filter's
  references are edges of the source, a scene filter's and an item effect's of the
  scene); it is undone by `filter.remove`. `filter.remove` is undone by the
  `filter.add` that puts the filter back where it was, with its switch and settings;
  `filter.set_enabled`, `filter.set_settings` (a patch, `null` resets) and
  `filter.reorder` by the previous values. `source.duplicate` copies both chains with
  their IDs, `source.delete`'s inverse re-adds every filter after `source.create`,
  `output.delete`'s re-adds the output's after `output.create`, `scene.delete`'s the
  scene's after `scene.create` and `item.remove`'s the item's effects after `item.add`,
  and `source.create` refuses a filter kind. A filter whose kind the graph doesn't
  describe can only come from a load (below); its settings stay as loaded,
  `filter.set_settings` on it is `invalid_argument` until the kind is described, and an
  undo or duplicate that would re-add it fails like any `filter.add` of an unknown kind.
  So does any `item.set_effects` whose list holds one, since it is checked whole: a
  `delete.plan` that clears a reference in another filter of that keyframe's overridden
  effects, and an undo that writes such a list back (of `item.clear_override` of
  `effects`, or of a removal that dropped the override), fail closed and change nothing.
  An item's effects go with it through `item.move` (which runs the cycle check on their
  references from the new scene) and `item.set_source`. A reference in a scene's filter blocks a delete as
  `filters.<filter_id>.<param>` of the scene, and one in an item's effect as
  `effects.<filter_id>.<param>` of the item; `delete.plan` clears them with
  `filter.set_settings` unless it deletes that scene or removes that item anyway. One in
  a keyframe's overridden effect blocks it as
  `overrides.<item_id>.effects.<filter_id>.<param>` of the keyframe scene, and the plan
  clears it with one `item.set_effects` per keyframe, unless it deletes that keyframe or
  removes that item anyway.
- **Outputs** (`target.rs` checks the URL): `output.create` and `output.set_target`
  reject, with `invalid_argument` and a fixed reason that never repeats the URL, one
  that isn't an `rtmp://` or `rtmps://` server URL with a host and an application
  name, and one that could carry a credential (`user:password@`, a query or a
  fragment). A `youtube` target's `broadcast_id` is rejected (field
  `kind.target.broadcast_id`, or `target.broadcast_id` in `output.set_target`) when it is empty, over 128 bytes, or has anything but ASCII
  letters, digits, `-` and `_`. A recording's `path` is rejected (field `kind.path`) when it is empty,
  over 4096 bytes, has control characters or a `..` segment, is not absolute (`/…`,
  `\…`, `C:\…` or `C:/…`, the same on every platform), starts with two separators (a
  Windows UNC or device path), has `:` other than a drive letter's, `?` or `*` (`\??\…`
  is an NT object path), or doesn't end in a file name, or ends in a DOS device name
  (`NUL`, `CON`, `PRN`, `AUX`, `COM0`–`COM9`, `COM¹`–`COM³`, `LPT0`–`LPT9`,
  `LPT¹`–`LPT³`, `CONIN$` or `CONOUT$`, in any case and with or without an extension,
  so `nul.mp4` too, by the rule of an asset path's last component), which Windows opens
  in place of a file; whether it is absolute on the engine's own machine, and
  whether the file can be written, is the engine's check at `output.start`. A folder
  recording's `path` (with `folder`, ADR-0262) is checked the same way, except that it
  may be empty (the engine's own recordings folder), end in a separator or be a drive's
  root, and only a DOS device name is refused as its last segment. A cast's `device_id`
  is rejected (field `kind.device_id`) when it is empty, and it and its
  `remote_device_name` (field `kind.remote_device_name`, which may be empty) when over
  128 bytes (`MAX_CAST_TEXT`) or with a control character. `output.set_target` on a recording, a virtual camera or a cast fails with
  `invalid_argument` (none has an RTMP target). `output.delete` is undone by `output.create` with its kind, and
  `output.set_target` by the previous target. `output.set_path` (#1072) replaces a
  recording's path or folder, checked as in `output.create` by its own kind's rules, and fails with `invalid_argument` on
  any other output; it is undone by the previous path, and touches the output's target
  like `output.set_target`. `Graph::apply_with_running` is `apply`
  for an engine whose outputs in the given set are running: deleting one of them, or
  moving one to another bus, fails with `invalid_argument`, in edit order. The
  `OutputDelete` inverse also restores the output's encoder profile, video mix and bus,
  and then its filters.
- **Encoder profiles** (`encoder.rs`): `encoder.create` and `encoder.update` check the
  profile with the protocol's `EncoderProfile::problem` (`invalid_argument`, field
  `profile.<field>`) and the name; `encoder.delete` is refused with `invalid_argument`
  while an output uses the profile, naming it. `output.set_encoder` checks the output,
  then the profile (`not_found`), and needs no running check: it applies from the
  output's next start. Each is undone by its opposite (`encoder.delete` by
  `encoder.create`, `encoder.update` and `output.set_encoder` by the previous value).
- **Transitions** (`transition.rs`): `transition.create` needs a kind of category
  `transition` (else `invalid_argument` on `kind`) and checks its settings as
  `source.create` does; `transition.update` patches the fields it names, and a new
  kind resets the settings to that kind's defaults before the patch, its inverse
  carrying the old kind and the whole old map. `transition.delete` refuses the default
  (`invalid_argument` on `preset_id`) and clears every scene override naming the
  preset; its inverse re-creates the preset, then restores those overrides.
  `transition.set_default`, `scene.set_transitions` (a missing preset is `not_found`)
  and `item.set_transition` (its delay checked by `ItemTransition::problem`) are undone
  by the previous value. `scene.delete`'s and `item.remove`'s inverses restore the
  overrides and settings they dropped.
- **Video mixes** (`mix.rs`): `video_mix.create` and `video_mix.update` check the mix
  with the protocol's `VideoMix::problem` (`invalid_argument`, field `mix.<field>`),
  then that a `scene` input's scene exists (`not_found`), and the name;
  `video_mix.delete` is refused with `invalid_argument` while an output shows the mix,
  naming it. `output.set_video_mix` checks the output, then the mix (`not_found`), and
  needs no running check: the engine reads a mix's size and rate at an output's start.
  Each is undone by its opposite, as for encoder profiles. A mix is not a dependency
  edge: nothing can depend on a mix, so it can't close a cycle.
- **Audio** (`audio.rs`, ADR-0028): a new source takes its kind's audio defaults
  (`follow` `always` for a kind with audio and no video, `when_shown` for every other
  audio source, `scene` sources included), and a new source with a channel of its own
  (an audio source that is not a `scene` source) sends to the master at 0 dB.
  `source.duplicate` copies the audio and the sends. `source.delete` removes the
  source's sends, and its inverse adds `source.set_audio`, `send.set` and a
  `send.remove` of the default master send for whatever differs from the defaults.
  `source.set_audio` needs an audio source and at least one field, and refuses a
  `scene` source's `gain_db` or `muted`. `bus.create` checks the ID, the name and the
  bus limit; `bus.delete` refuses the master and a bus a setting refers to (above),
  and removes the bus's sends, and its inverse is `bus.create`, `bus.set_fader` if the fader differed,
  `bus.set_monitor` if it had a monitor, and the sends. `bus.set_monitor` needs the bus
  (`not_found`), then checks the monitor with the protocol's `BusMonitor::problem`
  (`invalid_argument` on `monitor.<field>`); a device is never looked up, and its
  inverse is the previous monitor, or none.
  `output.set_audio_buses` checks the output (`not_found`), that the list names exactly
  one bus (an output writes one audio track), that the output carries audio (a virtual
  camera doesn't), then the bus (`not_found`), then that a running output keeps its
  bus (`invalid_argument` on `output_id`: its tap reads that bus, which must not be
  deleted under it), and is undone by the previous bus.
  `send.set` and `send.remove` check the source, then the bus (`not_found`), then that
  the source has a channel (a `scene` source sends nothing of its own). Every gain is
  checked with the protocol's `gain_db_problem` (−100 to +24 dB). A send always runs
  from a source to a bus, so buses can't form a cycle (buses never feed buses); a
  routing check comes with keyed (sidechain) filters.
- **Groups and moves** ([ADR-0024](../../docs/adr/0024-scene-structure.md) §1):
  `scene.set_role` changes a scene's role and is undone by the previous role.
  `scene.create` sets the `role` it names, or `scene` when it names none.
  `item.move` moves an item to an index in another scene (up to one past its top) or
  within its own (a reorder), keeping the whole item, and is undone by `item.move`
  back. The placement edits (`item.set_geometry`, `item.set_transform`, `item.set_crop`,
  `item.set_visible`, `item.set_opacity`)
  take an optional `scene_id`: absent or the item's own scene changes the item, a
  keyframe scene whose tree holds the item (its scene's, or one whose parent reaches
  the item's group through groups it places, at any depth) writes its override, any
  other scene is `invalid_argument`, and the inverse keeps the addressing.
- **Motion** (`motion.rs`,
  [ADR-0099](../../docs/adr/0099-native-motion-modifiers-and-timelines.md)):
  `item.set_motion` checks the whole list with the protocol's `check_motion` (at most 32
  modifiers, well-formed unique IDs, every parameter in range; `invalid_argument` names
  the field) and stores it in wire form (`MotionList`), undone by the old list. It is a
  placement edit, so addressed to a keyframe scene it writes that keyframe's `motion`
  override. `anim_modifiers` turns a stored list into `jstream-anim`'s modifiers for the
  engine to evaluate, `impulse` and the `triggered` clock included (#1107), and an `audio`
  modifier into `Kind::Audio` with its measure, range, envelope times and curve
  ([ADR-0100](../../docs/adr/0100-audio-reactive-motion-modifiers.md)), and a `midi`
  one into `Kind::Midi` with its smoothing, range and curve
  ([ADR-0168](../../docs/adr/0168-midi-controllers-drive-motion.md)), and a `data` one
  into `Kind::Midi` too, a level 0 to 1 the engine maps from the field it reads
  ([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)); what it hears or
  which controller or field it reads stays the engine's. `effect_anim_modifiers` and `source_anim_modifiers` turn the
  modifiers that drive an effect's setting (ADR-0138) or the item's source's
  ([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)) into the same
  modifiers, each with the setting it drives. The graph never evaluates motion: an item's values are what was
  set.
- **Keyframe scenes** (`keyframe.rs`, [ADR-0024](../../docs/adr/0024-scene-structure.md)
  §2, [ADR-0049](../../docs/adr/0049-keyframe-scene-model-and-evaluation.md)):
  `scene.create_variant` appends a variant of a scene that isn't one, undone by
  `scene.delete`. A placement edit addressed to it writes one field of its override
  through `Keyframe::write`, after the same checks as the item's own edit, and is undone
  by `item.clear_override` of the field or by the old value. `item.clear_override` of an
  absent field changes nothing and has no inverse. `item.set_effects` writes the
  `effects` field whole (ADR-0088): at most 8 filters with unique IDs, each a known
  `video_filter` kind with its settings completed as `filter.add` completes them, then
  the cycle check from the keyframe scene; the item's own scene, and any other scene
  that isn't a keyframe, are `invalid_argument` on `scene_id`, each with a reason of its
  own that names a keyframe scene as the fix. `State::shown_items` and `State::items_through` draw an item with its
  overridden effects. An override names an item in the
  parent's tree (`State::tree_items`: its own, or a child of a group placed in it, at
  any depth, protocol 0.55, #846), and any other is refused. `item.add` and `item.move` into a variant
  are refused, and `scene.set_folder` of one names only one of its parent's folders
  (ADR-0222). After every edit of a batch,
  `keyframe::drop_orphans` drops each override whose item is no longer in its
  variant's tree (`drop_unless`), reports it in `Applied::dropped_overrides`, and
  restores it in the inverse after the edit's own
  ([ADR-0040](../../docs/adr/0040-scene-structure-overrides-shared-groups-and-hotkey-targets.md)
  §1): `item.remove`, `item.move` out of the tree, `scene.set_role` of a group, and
  removing or retargeting the last item that places a group. A move between the
  parent and a group it places keeps them. `State::items_through` gives a group's
  items as a variant shows them, and `State::overrides_within` whether it overrides any
  in a group's tree. A variant's `scene.delete` is undone by
  `scene.create_variant`, its role, position, transitions and metadata, then the writes
  of its overrides. A parent's delete is blocked by its variants, and its
  `delete.plan` deletes them (and the `scene` sources that show them) first.
- **Folders, labels and metadata** (`organise.rs`,
  [ADR-0024](../../docs/adr/0024-scene-structure.md) §3 and §4): folders and labels are
  ordered lists with unique, non-empty IDs and non-empty names. `folder.create` takes an
  optional `parent` that must exist, and `folder.set_parent` refuses a parent that would
  put the folder inside itself (`invalid_argument`, field `parent`, naming the chain).
  `scene.set_folder` names an existing folder or none. A folder that belongs to a scene
  ([ADR-0222](../../docs/adr/0222-a-scenes-own-folders.md), `folder.create`'s `scene_id`)
  names an existing scene that isn't a keyframe scene, and every owner is checked by
  `check_folder_owner`: a folder's parent has its owner, a keyframe scene goes only in
  its parent's folders and any other scene only in the scene list's, and a timeline's
  `folder` (checked by `timeline.set`) is one of its scene's family's. A folder holding a
  timeline is blocked like one holding a scene, and its plan moves the timeline up with
  `timeline.set`. `scene.delete` takes the scene's folders with it
  (`remove_scene_folders`), and its inverse puts them back in place before the
  timelines. `label.create` and
  `label.update` check the colour (`#rrggbb`) and icon (1 to 64 bytes; ADR-0024 §4)
  with the protocol's `check_color` and `check_icon`, and `scene.set_meta` checks the
  same through `SceneMeta::problem`. `source.set_meta` replaces a source's labels (each
  must exist and appear once; stored ordered by ID) and favourite flag, and
  `source.duplicate` copies both to the copy; `scene.set_meta` checks and stores a
  scene's labels the same way ([ADR-0078](../../docs/adr/0078-scenes-carry-labels.md)).
  `scene.set_options` replaces a scene's options
  ([ADR-0089](../../docs/adr/0089-scene-options-and-nested-audio.md)): `include_audio`,
  which the engine reads when it follows nesting for audio, and `background`, checked as
  a colour (`SceneOptions::problem`) and refused on a keyframe scene, which shows its
  parent's, and `keep_warm` (ADR-0149), refused on a keyframe scene too, since its
  parent is the scene kept warm, `share_space` (ADR-0164), which the engine reads on
  a group placed in a 3D scene, and `reflections` (ADR-0170 decision 2) and
  `resolution` (ADR-0298) and `size` (ADR-0306), each side checked by
  `SceneOptions::problem`, refused on a keyframe scene, whose parent decides them. A deleted scene's inverse restores them.
  `scene.set_camera` (`camera.rs`) sets or removes a scene's camera
  ([ADR-0094](../../docs/adr/0094-scene-cameras.md)), checked by `SceneCamera::validate`
  (field `camera.fov_deg`, `camera.target` when it is on the position, else `camera`). On a keyframe scene it writes
  the variant's override, which a keyframe of a 2D scene may have too
  ([ADR-0128](../../docs/adr/0128-moves-between-2d-and-3d-glide.md)), and
  `State::effective_camera` reads the override or the parent's. Removing a parent's camera
  drops its variants' overrides, and the inverse restores them; a removal on a parent that
  has none drops nothing; a deleted scene's inverse restores its camera.
  `scene.set_camera_motion` (`camera.rs`,
  [ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md)) writes the whole
  motion list (checked by `check_camera_motion`, field `motion…`), undone by the old
  value. A follow camera is a `follow_pointer` filter on an item's own effects
  ([ADR-0120](../../docs/adr/0120-follow-pointer-is-a-filter.md)): `filter.add` refuses
  it on any other owner, or on an item whose source isn't a built-in `display` or
  `window` (`owner`), and `Item::follow` and `Scene::camera_follow` read it, the first
  enabled one in stacking order. `scene.set_camera_follow` (checked by
  `CameraFollow::check`, field `follow.…`, its `item_id` an item of the scene showing
  a capture) is a shortcut that sets that item's filter, adding it as
  `follow-pointer` when it has none, and removes the scene's other ones, undone by
  those filter edits' inverses. Both are refused on a keyframe scene
  (`invalid_argument`), since they belong to the family. A scene keeps its motion while
  it has no camera; a follow goes with its item. A deleted scene's inverse restores its
  motion and its camera anchor after its items (`camera::restore`), and its follow with
  their effects. `scene.set_camera_anchor` (`camera.rs`,
  [ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md)) sets or clears
  the item a scene's camera rides with, undone by the old value, and refused only on a
  keyframe scene (field `anchor`, the family's). Any other anchor is stored
  ([ADR-0169](../../docs/adr/0169-a-camera-anchor-is-kept-whatever-it-names.md)), so a file
  and a deleted scene's inverse always write it back: one that names no item of the
  scene placing a `group`-role scene, or is on a scene without a camera, set so or left
  so later, is kept, and the engine ignores it. `camera_anim_modifiers` turns a motion list into
  `jstream-anim`'s for the engine.
- **Timelines** (`timeline.rs`, [ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)):
  `timeline.set` stores a timeline in a scene (the scene `not_found`, then
  `TimelineInfo::problem` as `invalid_argument` at `timeline.…`, then an ID another scene
  holds `already_exists`, then a 33rd timeline in the scene) and is undone by
  `timeline.delete` or by the old timeline; `timeline.delete` finds it by ID alone
  (`State::timeline`) and is undone by `timeline.set`. The objects a cue names are not
  checked, and no delete edits a timeline: a cue naming a deleted object stays, inert. A
  deleted scene's inverse restores its timelines (`timeline::restore`). A timeline's
  `lanes`, `starts` and `stops` (ADR-0184) are checked by `TimelineInfo::problem` alone:
  the channels, scenes, keyframes and timelines they name are taken whether or not they
  exist, and the collection file saves them from schema version 21.
  `folder.delete` is refused while a scene (`folder`) or folder (`parent`) sits in the
  folder, and `label.delete` while a source, a scene, a hotkey binding or a timeline
  (`labels`, in that order) carries the label, listing them as `blockers`; their
  `delete.plan` moves what the folder holds up to its parent, or takes the label off
  each of those. `timeline.set` checks a timeline's labels as `source.set_meta` checks a
  source's, at `timeline.labels`, and stores them ordered by ID (ADR-0133). Every
  edit is undone by the previous value; a delete by the create, then a reorder back
  unless it was last. `scene.delete` and `source.delete` undo the folder and metadata
  too. None of it is a dependency edge.
- **Hotkeys** (`hotkey.rs`): `hotkey.set` binds a chord to an action and
  `hotkey.clear` unbinds it, checked in this order: the chord's spelling
  (`invalid_argument` on `chord`), whether it runs that action already
  (`already_exists`) or is bound to it, or at all for a clear without `action`
  (`not_found`, entity `hotkey`), an action that can't be bound
  (`Action::bind_problem`: `output.set_key`, whose key is never stored, and the
  session-only (preview and live), server-answered and YouTube actions, and a
  `values.set` whose name or value the call would refuse, at `action.name` or
  `action.value`), a wheel chord (`Chord::is_wheel`, ADR-0112 §3) bound to an action
  that doesn't take steps (`Action::takes_steps`; `invalid_argument` on `action.type`),
  and the objects the action names
  (`not_found`; a channel's actions name their channel, ADR-0183). A chord keeps its
  actions in a list, in bind order, and runs them all
  ([ADR-0208](../../docs/adr/0208-several-actions-per-key-or-trigger.md)): `hotkey.set`
  appends. `take` removes some of a chord's actions and returns the edits that put them
  back in their exact order: clear the actions kept after the first removed one, then
  set the removed ones and those again, then its labels if it was emptied, so an action
  bound since stays bound. A rebind is `hotkey.clear` without `action` then
  `hotkey.set` in one batch. `hotkey.set_labels` (ADR-0133) sets a binding's labels,
  whole: the binding must exist, then each label, each once (`checked_labels`); an
  empty list removes them, and the inverse sets the old ones. Clearing or removing a
  binding takes its labels with it, and its inverse is `hotkey.set` then
  `hotkey.set_labels`. Deleting a scene, source, output, encoder profile, bus (a
  `bus.mute` names one, ADR-0207) or transition preset (a `scene.switch` may name one)
  removes the bindings that name it, and
  any edit that takes away an item an `item.show`, `item.hide` or `item.toggle` names,
  or a timeline a `timeline.play`, `timeline.stop` or `timeline.seek` names, removes
  those bindings too (`remove_missing_items`,
  [ADR-0101](../../docs/adr/0101-item-show-hide-actions.md),
  [ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)), so none dangles: the result's `removed_hotkeys` lists them,
  and the edit's inverse ends with a `hotkey.set` for each, with its labels, after the
  object is back.
  `delete.plan` lists the bindings by applying its plan to a copy.
  `State::visible_in` reads a placement's visibility as `item.set_visible` with that
  `scene_id` would change it, for `item.toggle`.
  The touched set names the hotkey, and the objects a `hotkey.set` action names as used;
  `hotkey.set_labels` and `timeline.set` use the labels they name.
- **Controller bindings** (`hotkey.rs`, ADR-0122): `binding.set` and `binding.clear`
  bind a MIDI `Trigger` (a note, a controller or a program, on one channel or any, from
  one input or any) to an action and unbind it, with the hotkeys' checks in the same
  order: the trigger's `Trigger::problem` (`invalid_argument` at `trigger.<field>`),
  whether it runs that action already (`already_exists`) or is bound to it (`not_found`,
  entity `binding`), `Action::bind_problem`, and the objects the action names. Deleting what
  a binding's action names removes it as it removes a hotkey: the result's
  `removed_bindings` lists them after `removed_hotkeys`, the inverse ends with a
  `binding.set` for each after the hotkeys', and `delete.plan` lists them, ordered by
  trigger. A trigger keeps several actions in bind order as a chord does (`take_trigger`,
  ADR-0208). The touched set names the binding and the objects its action names.
- **Value bindings** (`value.rs`, ADR-0178): `binding.set_value` sets one whole by its
  `binding_id` (inverse `binding.clear_value`, or `binding.set_value` with the one it
  replaced) after `ValueBinding::problem` (`invalid_argument` at `binding.<field>`), the
  limit of 256 (at `binding`), and its target: `not_found` for a source, filter (found as
  `filter.set_settings` finds it), bus, item or scene that doesn't exist (the switch
  targets `source_mute`, `bus_mute` and `item_visible`, ADR-0207, and since 0.199
  `filter_enabled`, set through `filter.set_enabled`, need only that), and `invalid_argument` at
  `binding.target.param` for a setting its kind lacks, doesn't mark `live`, or that isn't
  an `int`, `float` or `bool`. Last, the setter the engine will drive it with
  (`value_edit`) is applied to a copy of the state, and a refusal (a `scene` source's
  fader) is `invalid_argument` at `binding.target`; a send must already exist, since
  `send.set` would make it. `binding.clear_value` is `not_found` (entity `binding`) for an
  ID none has. Deleting what a value binding names leaves it in place, so its touched set
  names only the binding. `Graph::value_range` gives a target's range now (`ValueRange`:
  a number's ends and whether it is whole, or a switch), `None` while it is missing,
  `Graph::stored_value` the number it holds as stored (a setting's own or its kind's
  default, a gain in dB, a switch as 0 or 1), which `add` bindings add to
  ([ADR-0203](../../docs/adr/0203-mappings-add-or-replace.md)), and `value_edit` the
  setter edit that gives it a value, clamped, rounded or switched: for a switch target
  (ADR-0207) the `source.set_audio` or `bus.set_fader` mute, or `item.set_visible` with
  the binding's `scene_id`. A motion modifier's
  `mode` becomes `jstream_anim::Modifier::replace` (`motion.rs`), a camera's too.
  A PTZ head's axis (`ptz_axis`, [ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md))
  is bound with no lookup and no setter probe, since the camera list is the machine's,
  not the collection's: its range is the axis's whole counts, and it has no
  `value_edit`, as the engine aims the head instead of editing.
- **Channels** (`channel.rs`, ADR-0183): `channel.set` sets one whole by its
  `channel_id` (inverse `channel.delete`, or `channel.set` with the one it replaced)
  after `ChannelInfo::problem` (`invalid_argument` at `channel.<field>`), the limit of
  256 (at `channel`), and no cycle through its `channel` inputs (at `channel.inputs`).
  `channel.delete` is `not_found` (entity `channel`) for an ID none has, and leaves what
  reads the channel in place. `Graph::channels` and `Graph::channel` read them; the
  collection file saves them in `channels` (schema version 20) and loads them first,
  before the replayed hotkeys and controller bindings (whose `channel.set_value` or
  `channel.switch` must find its channel, #1671) and the value bindings.
- **Shows** (`show.rs`, ADR-0210): `show.set` sets one whole by its `show_id` (inverse
  `show.delete`, or `show.set` with the one it replaced) after `ShowInfo::problem`
  (`invalid_argument` at `show.<field>`) and the limit of 64 (at `show`). What its clips
  name is not looked up. `show.delete` is `not_found` (entity `show`) for an ID none has,
  and takes the hotkeys and controller bindings that name the show with it (their
  `show.play` or `show.go_to`), which its undo restores. `Graph::shows` and `Graph::show`
  read them; the collection file saves them in `shows` (schema version 22) and loads them
  after the channels, before the replayed bindings. The file's `show_scene` marks the
  engine's internal show scene (`State::show_scene`, set by `Graph::set_show_scene`), and
  is dropped on load when it names no scene, or one `set_show_scene` refuses (one something shows).
- **No cycles** (`deps.rs`). One function lists every dependency edge: a scene depends
  on the sources its items place, a keyframe scene on its parent and on what its
  overridden effects refer to, a `scene` source on its
  scene, and a source on the
  scenes, sources and buses its settings, or its filters' settings, refer to. A bus
  depends on nothing, so an edge into one never closes a cycle; it only holds the bus
  against `bus.delete`. Asset references are not edges. Every edit that adds an edge
  runs the cycle check: `item.add`, `item.move`, `item.set_source` (from the item's
  scene to its new source), `source.create`, `source.set_settings`, `filter.add` and
  `filter.set_settings`; `source.duplicate` copies outgoing edges onto a source nothing
  depends on, so it can't close one. A cycle is `invalid_argument` naming it
  (for example scene `a` -> source `sa` -> scene `a`).

**Reading** (`read.rs`): `Graph::query` answers the protocol queries that read the
collection (`state.get`, with the folders and labels in their orders, `scene.list`,
`source.list`, `item.list`, `output.list`, `encoder.list`, `video_mix.list` and
`bus.list`)
with the protocol's result shapes, at the current `rev`, and the kind queries
(`kind.list`, `kind.describe`, which fails with `invalid_argument` on `kind_id` for an
unknown kind), `label.members` (`Graph::label_members`, ADR-0133: everything that
carries a label, in the orders the protocol gives), and `delete.plan` (`plan.rs`,
[ADR-0025](../../docs/adr/0025-typed-settings-kind-descriptors.md)). It returns `None` for a query the graph doesn't hold the answer to (`output.status`, `video.snapshot` and `video.frames` read runtime state), and fails only with
`not_found` for an `item.list` of a missing scene, a `delete.plan` of a missing
target or a `label.members` of a missing label. `Graph::delete_plan` builds the plan from the same `deps::blockers` the delete
check uses: a scene's plan also deletes the `scene` sources that show it, the items
placing any deleted source are removed, settings references to anything deleted are set
to `null` (one `source.set_settings` per source, one `transition.update` per transition
preset, and one `filter.set_settings` per filter), the video mixes that show a deleted scene are pointed at the program
(`video_mix.update`), and the target's own delete comes last. The plan also lists the
hotkey and controller bindings those deletes remove. A bus's plan clears references and moves the
outputs that carry the bus to the master (`output.set_audio_buses`; its
`bus.delete` takes its sends); the master's is `invalid_argument`.
Sources come ordered by ID, scenes in
display order, items bottom first, outputs, encoder profiles, video mixes and buses
ordered by ID, and sends by bus and then source. `state.get` carries the canvas, the
buses, the sends, the hotkey bindings ordered by chord, the controller bindings
ordered by trigger (omitted while there are none), and the transition presets
(ordered by ID) with the default, and an audio source's info its `audio`; `kind.list`
lists the transition kinds beside the source and filter kinds. A geometry item reads its `geometry`, and the deprecated `transform` view the
protocol computes from it (`ItemGeometry::transform_view`); a legacy item reads its
stored transform and no geometry. `Source::to_info` (given the `State`, to omit a
`duplicated_from` whose source is gone),
`Scene::to_info`, `Item::to_info`, `Filter::to_info`, `Output::to_info`,
`Folder::to_info` and `Label::to_info` convert single objects; a source and an output
report their chains in `filters` (`Chains::to_info`), omitted while both are empty,
`state.get` the master's in `master`, and an item its `opacity` and `blend`. Reads
change nothing.

**The collection file** (`persist/`, [ARCH › Persistence](../../docs/ARCHITECTURE.md#persistence)):
`Graph::to_collection_json` writes the collection as pretty JSON: `schema_version`
(`SCHEMA_VERSION`, now 27), `rev`, the `canvas`, the `blending` space (ADR-0126,
`schema_version` 12, omitted at `srgb`), scenes in display order (a group with
`role: "group"`, ADR-0024, and its `filters` as a source's, omitted while empty) with
their items bottom first (each with its placement in
its own form, a legacy `transform` or a `geometry`, exactly one of them, then its crop
and `visible`, its `opacity` and `blend` only when they differ from 1 and
`normal`, its `effects`, a list of filters, omitted while empty, and its `motion`
modifiers, omitted while empty), sources ordered by ID (with `kind_version`, the descriptor version a
`builtin` source's settings follow, ADR-0025, `duplicated_from` as stored, even
when it names a deleted source, and `filters`, omitted while both chains are empty: each
filter with its `kind_version` and settings, and `enabled` only when false), outputs ordered by ID (each with its
`encoder_profile`, omitted for the default, its `filters` as a source's, and its
`video_mix`, omitted for the program, and its `audio_bus`, omitted for the master and
set once every bus exists), encoder profiles (`encoders`) ordered by ID,
omitted when there are none, video mixes (`video_mixes`) ordered by ID, omitted when
there are none, `buses` (omitted while the master is the only one and at its defaults;
each bus's `monitor` omitted for none)
and `sends`, written whenever there is a send or a source with a channel of its own (so
an empty list means every master send was removed) and omitted otherwise, the `master`
with its `filters`, omitted while it has none, the `hotkeys` ordered by chord, each with its
`labels` (omitted for none), omitted when there are none, the `bindings` (each a `trigger`
and an `action`) ordered by trigger, omitted when there are none, and `transitions` (each preset with its `kind_version`, and the
default), omitted while it is the initial `cut` alone (so no `schema_version` bump: an
older file has none of these). A scene writes `transition_in` and `transition_out`
when set, and an item its `transition` when not the default, `locked` when locked
(ADR-0096) and `effects_space` when it is `canvas` (ADR-0106). A source's `audio` is saved
only where it differs from its kind's defaults, except a `webcam`'s, which is always
saved, so a webcam without it can only come from before webcams had audio (#716). `folders` and `labels` are in their
orders, each omitted when empty. A scene's `folder`, `labels`, `icon`, `color`,
`favourite`, `show_in_multiview`, `include_audio`, `background` and `camera`, and a source's `labels` and `favourite`, are each omitted while
they have their default, so a collection without them saves as it did before they
existed and needs no schema bump. A keyframe scene writes `variant_of` and its
`overrides` in item ID order, each omitted for any other scene, so it needed no schema
bump either. An override's `effects` (ADR-0088), written with each filter's
`kind_version` and omitted while the keyframe follows the item, is `schema_version` 3,
an item's or an override's `motion` (ADR-0099), each omitted while absent, is
`schema_version` 4, and a scene's `camera_motion` and `camera_follow` (ADR-0113), each
omitted while absent, are `schema_version` 5. A scene's `timelines` (ADR-0115), ordered
by ID and omitted while empty, are `schema_version` 6. Version 7 (ADR-0120) writes no
`camera_follow`: a follow camera is its item's `follow_pointer` effect. Version 8
(ADR-0124) gives a `browser` source's page API a checkbox per kind of data, and a collection's
`bindings` (ADR-0122) are `schema_version` 9. An override's `timing` (ADR-0129), omitted
while absent, is `schema_version` 10. Version 11 (ADR-0133) adds a hotkey binding's and a
timeline's `labels`. Version 13 (ADR-0138) adds motion modifiers with `property`
`effect` and their `effect` target, which drive an effect's setting. A scene's `ptz_shots` (ADR-0146), omitted
while empty, are `schema_version` 14, and a scene's `keep_warm` (ADR-0149), omitted
while `false`, is `schema_version` 15. A group's `share_space` and a scene's
`camera_anchor` (ADR-0164), each omitted while absent, are `schema_version` 16, the
anchor set after the scene's items exist. Version 17 (ADR-0171) adds motion modifiers
with `property` `source` and their `source` target, which drive a setting of the item's
own source. A scene's `reflections` (ADR-0170), omitted while `false`, is
`schema_version` 18, and its `resolution` (ADR-0298), omitted while absent, is
`schema_version` 26, and its `size` (ADR-0306), omitted while absent, is
`schema_version` 27. Version 19 (ADR-0178) adds the `value_bindings`, ordered by ID and
omitted when there are none, and motion modifiers with `property` `width` or `height`.
Versions 20, 21 and 22 add the `channels`, a timeline's `lanes`, `starts` and `stops`,
and the `shows` with the `show_scene` marker (see Channels, Timelines and Shows above).
Loading puts the value bindings in last, each after its own shape check, without looking
up its target, so one whose target is gone or of a kind not installed loads as it was
saved. Loading creates the folders top level first, then
sets each nested one's parent, so a folder may come before its parent in the file;
labels come before the scenes and sources that carry them. Kinds, undo history and runtime state are not in it, and
neither is any secret: stream keys are in the OS credential store and output URLs can't
carry one ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). Reading and writing the file is
the engine's; this crate does no I/O.
- **Loading** (`Graph::with_collection_json`) parses the JSON, refuses a
  `schema_version` it has no path from (missing, 0, or newer), runs the forward
  migrations from the file's version (`MIGRATIONS[n]` upgrades `n + 1` to `n + 2`: 1 to
  2 adds scene `filters` and item `effects`, which a version 1 file has none of, so it
  changes nothing and refuses a version 1 file that holds either, 2 to 3 adds a
  keyframe override's `effects` the same way, 3 to 4 an item's and an override's
  `motion`, 4 to 5 a scene's `camera_motion` and `camera_follow`, 5 to 6 a scene's
  `timelines`, and 6 to 7 moves a scene's `camera_follow` onto the item it follows as a
  `follow_pointer` effect, last in its `effects`, dropping one whose item has left the
  scene or whose effects are full, and 7 to 8 turns on a `browser` source's
  `page_api_shared_values` or `page_api_audio` where its `page_api_values` or
  `page_api_bus` already grant something, so rebuilding it with its kind's defaults
  takes nothing away, 8 to 9 adds `bindings`, refusing a version 8 file that
  holds them, 9 to 10 adds an override's `timing`, refusing one in a version 9
  file, and 10 to 11 refuses a binding's `labels`, as version 10 did, and drops a
  timeline's, as version 10 ignored them, and 11 to 12 the `blending` space: it refuses a
  `blending` in a version 11 file, turns its items' `normal_srgb` and `additive_srgb`
  into `normal` and `additive`, and sets `linear` when any item used another mode, the
  default `normal` included, so only a file of `_srgb` items, or of none, loads as
  `srgb`, and 12 to 13 refuses a version 12 modifier that drives an effect setting,
  and 13 to 14 refuses a scene's `ptz_shots` in a version 13 file, 14 to 15 its
  `keep_warm`, 15 to 16 a group's `share_space` and a scene's `camera_anchor`, 16 to
  17 a version 16 modifier that drives a source setting, 17 to 18 a scene's
  `reflections` in a version 17 file, and 18 to 19 a version 18 file's `value_bindings`
  and a `width` or `height` modifier, and 24 to 25 gives a file with no audio-only source
  the default microphone and desktop audio sources, which the engine recorded unseen
  before version 25 ([ADR-0276](../../docs/adr/0276-audio-devices-are-sources-and-jtunnel-plays-like-a-device.md)),
  and 25 to 26 refuses a scene's `resolution` in a version 25 file, and 26 to 27 its
  `size` in a version 26 file),
  and refuses unknown fields in the file's own objects, so a newer field is never
  silently dropped by the next save. Scene filters and item effects are added after
  every scene, item and source, so their references find what they name.
- **A loaded collection passes every edit check.** Rather than trust the file, loading
  rebuilds the state by applying the edits that create it, one at a time, to an empty
  graph with the caller's kinds: the canvas size, the base frame rate and the blending space, folders and labels, scenes with their
  roles, folders and metadata (keyframe scenes after every other, then `scene.reorder`s
  to the file's order if that moved one, so a variant may come before its parent), then
  the buses (the master renamed or faded as saved) and their monitors,
  which a source's settings may refer to, then sources (each after the sources its
  settings refer to, then its labels and favourite), then every source's filters, then
  items in their placement form with their crop and visibility, opacity, blend,
  transition settings and motion, then the keyframe scenes' overrides as placement edits
  addressed to them (then `item.set_motion` for their motion, `item.set_timing` for
  their timing and `item.set_effects` for
  their effects, keeping a filter of an unknown
  kind as an item's own effect keeps one), then encoder profiles, then the presets and the default (the
  initial `cut` is updated in place when the file has it, and deleted when it doesn't;
  the stock Cut a collection used to start with, 300 ms ease-in-out and otherwise
  unchanged, loads at duration 0, #1209),
  then each scene's overrides, then video mixes, then outputs with their profiles, mixes
  and filters, then the master's filters, then each source's audio and the sends (with a
  `send.remove` of a default master send the file doesn't list; a file without `sends`,
  such as one saved before sends existed, keeps every default master send), then each
  scene's camera motion (once every item exists), then each scene's PTZ shots
  (`scene.set_ptz_shots`), then timelines, then hotkeys (`` hotkey `F1` ``), which may name a timeline, then controller bindings
(`` binding `MIDI note 36 on channel 10` ``). A
  dangling reference, a cycle, settings that don't fit the kind, an unknown kind or a
  URL with a credential fails as `LoadError::Invalid`, naming the object
  (`` item `i1` ``) and the protocol error (boxed, so `Result`s carrying a
  `LoadError` stay small); nothing is partly loaded. The exceptions are a source or a
  filter of an unknown kind (a source's below). A filter's is a pack that isn't installed, or a CLAP plugin the engine hasn't
  scanned yet (the file loads before the scan). It is put on its chain as saved, its
  settings unchecked and its `kind_version` kept for the next save, so a build without
  the kind destroys nothing
  ([ADR-0025](../../docs/adr/0025-typed-settings-kind-descriptors.md) › Versioning a
  kind); its source, output, scene, item or the master must still have that chain (a
  keyframe scene has none of its own, as for `filter.add`), and a reference in its
  settings must name something that exists and close no cycle (a master or output
  filter holds none). Then `rev` is set
  to the file's, so revisions keep increasing across restarts. A source, filter or preset whose
  `kind_version` differs from its kind's descriptor is refused
  (`LoadError::KindVersion`) until kinds ship settings migrations.
  Any `builtin` source whose kind is missing, not only a shader source whose pack isn't
  loaded yet (a kind of a newer build too, #1412), is likewise created as saved
  (`add_unknown_source`): its settings unchecked but their references to existing
  objects, and its `kind_version` kept for the next save; `source.set_settings` on it is
  `invalid_argument` until the kind is described.
  Once the engine describes a missing kind, or a changed version of a kind,
  `Graph::upgrade_kinds` (`filter.rs`, #1353, #1412) upgrades every source and every
  filter of it, on any chain or keyframe override: settings stored by an older version
  (the one the object records, else the one described before) go through the caller's
  migration (an effect's or shader source's renames), and a parameter they lack takes
  its default; every other value stays, an undeclared one included (ADR-0025 keeps
  unknown data). Settings of the kind's own version are left alone, and a newer
  version's are kept, the object recording that version so a save writes it as its
  `kind_version`. `Graph::without_kinds` records each removed kind's version on its
  sources and filters the same way, so the kind coming back newer moves them. An upgrade
  that changes settings, or finds a kind described before now at another version, is a
  revision with no inverse, and returns each changed object as the `source.set_settings`
  or `filter.set_settings` of the keys that changed (a renamed-away ID as `null`; none
  when only the version changed), with their `Touched` for the engine's undo history.
  The version alone counts because an undo step can still re-add a deleted source or
  filter of the kind with its old IDs (#1418).
- **Errors** never quote a value beyond IDs, so they are safe to log. `serde_json`'s
  own messages quote the offending value, so a parse error keeps only a missing field's
  name, a fixed reason, and the line and column of a syntax error.

**Tests** (`tests.rs`; the reads' own in `read.rs`, the touched sets' conflict rule in
`touched.rs`, folders and labels in `organise.rs`): validation and error codes per
edit, shared sources, references and clones (`item.set_source` keeping the item, the
`duplicated_from` link through deletes and undo, and both conversions as one batch),
cycles (self, 2- and 3-cycles, legal diamonds, and through settings references, one
case per edge-adding edit), settings checks and defaults,
placement conversions and their inverses, a flip set and undone through
`item.set_geometry`, geometry and canvas validation,
delete rejection by references, roles, moves and the grouping and ungrouping batches,
`scene_id` addressing, keyframe scenes (`tests/keyframes.rs`: what a variant shows and
its live follow of the parent, each write and clear inverse and the no-op clear, the
edits it refuses, its parent's cycle, the overrides an item's removal or move drops and
their restore, a parent deleted only with its variants, a variant's delete undone, and
the collection file with a variant before its parent), output URL checks and the
refused delete of a running
output, encoder edits and their inverses (a profile freed and deleted in one batch),
video mix edits and their inverses, a mix blocking its scene's delete and the plan
pointing it at the program,
opacity and blend checks and inverses, the filter edits (`tests/filters.rs`: each
check's field, exact inverses, duplicate and delete, references in filter settings as
cycles, blockers and plans, the collection file, with a filter of a missing kind
loaded and saved verbatim but still refused by `filter.add`, the master's and
outputs' audio chains with their checks, and scene filters and item effects: their
checks, a keyframe scene refused, exact inverses through `item.remove`,
`scene.delete`, `item.move` and `item.set_source`, and their references as cycles,
blockers and plans), audio defaults by kind, a
duplicate's audio and a delete's restore, a bus deleted with its sends and undone
exactly, bus references (#362: `a_bus_reference_must_name_a_bus`,
`a_drawn_bus_is_deleted_only_with_its_references_cleared`, and in `persist/tests.rs`
`a_source_drawing_a_bus_round_trips`), hotkey checks, rebinds and the bindings
deletes remove (and restore on undo), the same for controller bindings
(`controller_bindings_follow_the_hotkeys_rules`), a `scene.switch` binding that names a preset
(`a_switch_naming_a_preset_follows_the_preset`), the transition edits (in
`transition.rs`: the initial `cut`, kind and settings checks, a source refusing a
transition kind, patches and kind changes, the default's delete refused and a delete
clearing overrides, item settings), exact inverses,
what each query reports, and parity with `jstream-control`'s mock: the reads and
rejected batches of `jstream_protocol::parity` (a dev-dependency with the `fixtures`
feature) must get exactly the fixture's answers, the same ones the mock is held to. And a
property test: a seeded generator applies 6000 random
batches of every edit, including moves, role changes, source switches, addressed
placement edits, filter edits on sources, outputs, the master, scenes and items, the audio edits, the
transition edits, and folders, labels and metadata. After each successful one, the
state must hold no cycle and its folders must form a tree, applying its
inverse must restore the state exactly, and applying the inverse's inverse (redo) must
restore the batch's result. After each failed one, the graph must be unchanged. And
after every batch, for each scene, source, folder and label: a plain delete is refused exactly when
it has blockers, the error lists them, and the `delete.plan` batch applies at the
planned `rev`, removes the target, and undoes exactly.
The proptest suites (`tests/properties.rs`, public API only, shrinking failures to a
minimal batch sequence) start from a graph holding every sort of reference and apply
random batches with free-form names, numbers and settings values: a batch that applies
must undo and redo exactly and a failed one change nothing; and after every batch no
reference may dangle, and each scene, source and encoder profile delete must be refused
exactly when something refers to it, a scene's or source's with the blockers the test
works out itself. The
seed is fixed, so CI is repeatable; `PROPTEST_RNG_SEED` explores others.
The collection file's tests (`persist/tests.rs`): saving the parity collection (a
1280×720 canvas, legacy items and a flipped geometry item, two encoder profiles that two outputs use,
two video mixes that two outputs show, scene `b` made a group, a clone, a
`duplicated_from` naming a missing source, opacities, a desktop audio source with two
gain filters, one disabled, a gain filter each on the master and the recording output,
and the fixture's buses, sends and source audio, less the virtual camera and the
hotkeys the parity collection gained later) plus a source whose
settings refer to a later one must load exactly from the checked-in
`persist/fixtures/v1.json`, through the migration to version 2
([R-API-003](../../docs/RULES.md#R-API-003): the fixture stays when the schema moves
on, and a migration has to load it); that collection with a disabled scene filter and
an item effect, both referring to a source that sorts after them, must produce exactly
`persist/fixtures/v2.json` and load back to the same state and `rev`; a version 1 file
holding scene filters or item effects refused by its migration; scene filters and
effects loading through `filter.add`'s checks (an audio chain, a missing reference, an
audio kind refused); the v1 fixture with its `webcam` sources'
settings taken out (as saved before the kind had a `device`) loading to the same state;
the fixture with its `display` source's `show_cursor` taken out (as saved before 0.36)
loading to the same state;
a file without `encoders` or any
`encoder_profile` (as saved before profiles existed) loading with none, and one without
`video_mixes` or any `video_mix` likewise, and one without bus `monitor`s (as saved
before 0.42) with none, while a monitor whose tap this version doesn't know is refused;
a file without `sends`, `buses` or source
`audio` (as saved before audio existed) keeping its audio sources' master sends at
0 dB, its webcams' with their audio off; a webcam with no audio settings (as saved
before webcams had audio, #716; a webcam's are written since, even at their defaults)
loading with its master send and its audio off, so an older collection never starts
recording a webcam's microphone, and saving that back; a file without `master` or any output's `filters` (as saved before their chains
existed) loading with those chains empty and the sources' filters intact; a removed
master send's round trip, a webcam's among them (its audio on, no send back); a profile's round trip; a geometry's flip loading back and a file without one loading unflipped; a virtual camera's round trip;
transitions' round trip (with the initial `cut` deleted, or kept but changed), the
old stock Cut loading at duration 0 while a retimed cut keeps its duration, and a
preset of another kind version refused; hotkeys' round trip; the parity collection
with two controller bindings saving exactly as `persist/fixtures/v9.json` and that
fixture loading exactly, and a version 8 file holding `bindings` refused by its
migration; a file whose hotkey binding
names a missing scene refused; a clone's
link surviving a round trip after its original is deleted; a source of an unknown kind
loaded as saved; the migration runner over stand-in
migrations; and refused files (versions, malformed JSON, unknown fields, dangling
references (an output naming a missing profile or mix, and a mix naming a missing
scene, among them), cycles, a credential in a URL, a kind version mismatch, an
item with both or neither placement form, an invalid geometry or canvas), and that
no error quotes a credential-like value placed where a number, key or tag belongs.

<a id="follow-ups"></a>
## Not yet
<!-- @section
-->

Planned, and kept possible by the private fields of the model types:

- **More chains:** filter chains on buses
  ([ADR-0026](../../docs/adr/0026-source-filter-chains.md)); references in the master's
  and outputs' filters
  ([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)); keyframe
  overrides of item effects (ADR-0065).
- **Kind versions.** The engine's kinds come from `jstream-sources`. The collection file
  records each source's kind version but refuses a mismatch: settings migrations per
  kind, and keeping the data of a source whose kind is missing, come later.
- Legacy placements go in 1.0, whose
  collection migration converts them
  ([ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md) decision 5).
- Item lookup is a linear scan over scenes. An ID index can come once collections grow.
