//! The [`Engine`]: the scene graph, the outputs' runtime state and the event subscribers,
//! behind one lock, and the execution of every protocol call against them.
//!
//! Collection changes and the events they queue happen under that lock, so every
//! subscriber sees them in the order they happened, and `state.changed` events in `rev`
//! order. A pipeline start or stop holds the lock only while it changes output state.
//! Device open and thread joins happen after it is released. Subscribers are woken only
//! after the lock is released.
//!
//! # Engine and sessions
//!
//! `Engine` is a handle around one `Arc` of shared state: the collection mutex, the condvar
//! the live ticker waits on (`Shared::ticker`, see *Timelines*), and the queue to the
//! snapshot thread. The drop ledger is a second mutex, outside that `Arc`. Cloning it
//! shares the engine, so a host can give one clone to the server's connector and another to
//! an MCP session. `Engine::connect` opens an `InProcessControl`, which holds a clone too:
//! the engine lives as long as any handle or session does. `Engine::handles` counts them,
//! so a host shutting down can log whether its own drop is the one that stops the engine.
//!
//! A session follows the protocol's envelope (see `jstream-protocol`) exactly as the
//! WebSocket API does, minus serialization:
//! - `hello` checks the version (`unsupported_version`; a host may hand the session to a
//!   client built against another protocol version) and assigns a `client_id` (`client_1`,
//!   `client_2`, …, unique per engine). A second `hello` returns the same identity with the
//!   current `rev`, and its `client_name` replaces the first in the audit log. A refused
//!   `hello` opens nothing.
//! - `send_binary` takes a device's camera frames (Device cameras); before `hello` it fails
//!   with `handshake_required`.
//! - Every call before `hello` fails with `handshake_required`. `events` does not need the
//!   handshake, as with the mock; `jstream-server` subscribes only after `welcome`.
//! - Request IDs are `req_1`, `req_2`, … per session, as `WsControl` numbers them, and come
//!   back in the `Response` and in the `state.changed` event a batch causes.
//! - Calls run to completion inside `call`, so their futures are already complete, except
//!   `video.snapshot`'s: it completes, and wakes its waker, when the snapshot thread has
//!   drawn the frame (see *Snapshots*). Frame sheets and `plugin.clap_rescan` complete the
//!   same way, from their own threads. Any executor drives the session, or a poll loop that
//!   parks until woken, and it needs no async runtime. It never fails with `Disconnected`.
//!   `output.start` and `output.stop` still block inside `call` while devices open and
//!   threads join.
//! - `pairing.start`, `pairing.answer`, `device.list` and `device.revoke` fail with
//!   `unsupported`: they concern whom a listener admits, which only the server in front of
//!   the session knows, and it answers them before they reach the engine. Behind a server
//!   they never reach the engine, so the audit log doesn't record them; the server logs
//!   them. A device's `hello` reaches the engine as `device:<name>`, so the audit log names
//!   it.
//! - `ui_settings.get` and `ui_settings.set` fail with `unsupported` the same way: the
//!   server in front keeps the UI's settings, so behind a server they never reach the
//!   engine either.
//! - `plugin.install`, `plugin.grant`, `plugin.enable` and `plugin.uninstall` run with no
//!   engine lock held (see *WASM plugins*). Built without the `wasm-plugins` feature, the
//!   engine answers `plugin.install` with `unsupported` and the other three with
//!   `not_found`, since nothing is ever installed. That is also how the mock answers, so
//!   the differential script sends `plugin.enable`, `plugin.grant` and `plugin.uninstall`
//!   for a plugin that isn't installed.
//!
//! # Calls
//!
//! Batches and the collection queries run under the collection lock, so those calls are
//! serialized across sessions and their events are queued in the order the changes
//! happened. Placeholder output actions do too: they only step the state machine.
//! `clock.hold`, `clock.step` and `clock.release` do too: they hold or step the media
//! clock, wake the sources' thread and run the running show's tick and then the timelines',
//! so a cue a step passed fires before it returns; an `output.start` while the clock is
//! held or still ahead of real time, or a hold while an output runs, is `action_failed`.
//! `video.snapshot` reads `rev`, the published render snapshot, the live values and the
//! media clock's time under that lock and hands them to the snapshot thread after releasing
//! it (see *Snapshots*). A frame sheet's thread reads the same once per picture (see *Frame
//! sheets*), and a scene sheet follows its audio modifiers under that lock before the
//! picture is handed off. `plugin.clap_scan` and `plugin.clap_rescan` run outside it: a
//! rescan runs plugin host processes for seconds and takes the collection lock only to add
//! the kinds it found (see *CLAP plugins*). `jtunnel.senders` and `profile.get`'s `network`
//! read the JTunnel receiver outside it, taking only the audio sources' wanted-set mutex to
//! clone the receiver. `data.list` and `data.get` read the live data outside it, taking
//! only the live data's own lock. `midi.last_controls` is answered on the same path, before
//! the queries the graph answers: it takes the collection lock only to reach the MIDI
//! inputs, and reads each one's latest control change under `MidiInputs`' leaf lock.
//! `midi.last_notes` is answered the same way, reading each input's latest note-on.
//! `camera.attach` and `camera.detach` and `camera.report_controls` are answered on the
//! session, which holds its own camera channels: an attach reads the source under the
//! collection lock, then attaches outside it (Device cameras). `camera.controls` takes the
//! collection lock only to check the source exists, then reads the feed.
//! `scene.drawn_camera` takes the collection lock only to check that the scene exists, then
//! reads the drawers' published cameras with no lock (see *Profile* under Contents: media).
//! `quality.probe` checks the output under the collection lock and finds its session under
//! the pipeline gate, one after the other, then measures on a thread of its own with
//! neither held (see *Contents: media*).
//!
//! A pipeline `output.start` or `output.stop` holds the collection lock only while it
//! changes that output's state and queues events. Opening devices, waiting for the
//! compositor and joining threads happen after the lock is released, so another session can
//! run during that work. The two calls still cannot leave a live pipeline behind a
//! successful stop. The start records an in-flight generation before it unlocks, and it
//! settles `active` only while that generation is the one in flight. `output.stop` in that
//! window cancels the generation, waits until the start has dropped any threads it opened,
//! then settles `stopped`. The start answers `action_failed` and does not settle `active`.
//! Once the pipeline is `active`, stop takes it, joins outside the lock and settles
//! `stopped`. See *Outputs* and *Locking*. `output.toggle` reads whether the output runs
//! under the state lock, then runs as the `output.start` or `output.stop` that resolves to,
//! with its events, audit entry and errors.
//!
//! - **Batches** go to `jstream_graph::Graph::apply_batch`, which owns every edit rule:
//!   `rev_conflict` for a stale `expected_rev`, checked before `empty_batch`; then the
//!   edits in order on a working copy, the first failure aborting with `not_found`,
//!   `already_exists` or `invalid_argument` (`edits.<n>.<field>`) and nothing applied; on
//!   success `rev` goes up by exactly one, and the batch result lists the hotkey bindings
//!   the batch's deletes removed (`removed_hotkeys`), the controller bindings
//!   (`removed_bindings`) and the keyframe overrides it dropped (`dropped_overrides`). The
//!   engine adds the per-client **idempotency keys** (R-API-004): a batch whose key this
//!   client already used is not applied again and gets the `rev` it produced, even after
//!   `rev` moved on (the key check comes first) and without an event. Only applied batches
//!   are remembered, so a retry of a failed batch is applied. Keys are kept for the
//!   engine's lifetime (protocol open question 6). Each applied batch becomes one step of
//!   its client's undo history (see *Undo and redo*).
//! - **History calls** (`history.undo`, `history.redo`) apply a step's edits through the
//!   same `Graph::apply_with_running` (see *Undo and redo*).
//! - **Queries** that read the collection, and the kind queries, go to `Graph::query`,
//!   `output.list` and the `outputs` of `state.get` included; the graph holds the built-in
//!   kinds the engine gave it (`kinds.rs`), and the CLAP filter kinds a scan added.
//!   `output.status` reads the outputs' runtime state (`not_found` for an unknown one) with
//!   a `failed` one's `reason`, `cleartext` from its kind
//!   (`OutputKind::sends_key_in_cleartext`), and fills `key_set` from the key store after
//!   the collection lock is released (`internal` if the store fails). `video.snapshot` is
//!   answered here, not by the graph.
//! - **Actions**: `output.start` and `output.stop` (see *Outputs* below), `output.set_key`
//!   and `output.clear_key` (see *Stream keys* below), `scene.switch`,
//!   `studio.set_preview`, `scene.warm` and `scene.cool` (see *Program scene* below),
//!   `studio.set_warm` and `studio.set_rendering`, answered before the collection lock (a
//!   held rendering change once the program scene is primed with it; see *Program scene*),
//!   `audio.reset_loudness` (see *Audio routing*), which succeeds whether or not the mixer
//!   runs, `live.set` and `live.cancel` (see *Live values* below), and `values.set` (see
//!   Shared values), `channel.set_value`, `channel.nudge` and `channel.switch` (no `rev`
//!   and no undo step; checked with `Action::channel_problem`, `not_found` for a channel
//!   the collection lacks, then handed to the channel driver), `scene.zoom_camera` (no
//!   `rev` and no undo step; it adds its steps to the family's zoom count and publishes the
//!   live values, and is `not_found`, `invalid_argument` or `action_failed` as the mock
//!   answers), `scene.drive_camera` and `scene.aim_camera` (no `rev` and no undo step;
//!   they move the family's live aim from now, checked as the mock checks them),
//!   `pilot.set_enabled` and `pilot.input` (no `rev` and no undo step; they turn a scene
//!   family's pilot on or off and take its driver's controls, `crate::pilot`, checked as the
//!   mock checks them; `pilot.input` gets no audit entry),
//!   `timeline.play`, `timeline.seek`, `timeline.stop`, `source.restart` and `source.seek`
//!   (see Timelines), `scene.set_keyframe` (see Keyframe tracks), `source.mute` and
//!   `bus.mute` (they apply the `source.set_audio` or `bus.set_fader` mute they stand
//!   for, as `item.show` below does, with a `rev` and no undo step; an unchanged mute emits
//!   nothing, and a missing target is `not_found`), and `item.show`, `item.hide` and
//!   `item.toggle`. Those apply the `item.set_visible` they stand for (`toggle` reads the
//!   placement's visibility first, `State::visible_in`): a `rev`, `state.changed` and an
//!   entry in the undo-conflict log, but no undo step (`History::record_batch` with no
//!   inverse). When the program scene's tree holds the item, the item's effect isn't an
//!   instant one with no delay, and program's own placement of the item is the one that
//!   changed (its `visible_in` for the program scene differs after the edit), the engine
//!   reads what is on screen first (`snapshot::on_screen`, looking at sources quietly so
//!   the probe reaches none) and puts a Move toward the program scene on the studio, by
//!   item, with the default preset's duration and easing and its `unmatched` (none for a
//!   `cut`): every other item pairs with itself and holds still, and only the changed one
//!   appears or disappears with its effect. In a 3D scene whose camera moves on its own,
//!   the screen's camera is moved by the family's camera motion as the scene's is, so the
//!   Move starts from the camera on screen and doesn't jump to the camera without its
//!   motion and glide back. A preset that lasts no time, the initial cut included, starts
//!   no run, so the item shows or hides on the next frame even when it has its own effect.
//!   A `cut` that stores a duration still plays that effect over it. A transition in flight
//!   is continued from what is on screen, and one that draws a 3D scene as it is hands its
//!   running fades on (`Running::carried`), as it does to a switch or a keyframe placed; a
//!   press program doesn't see (another keyframe's placement) leaves it as it is. A source
//!   the next plan reaches again restarts as on a switch (`restart_on_show`). An item of
//!   the internal show scene's own (`scene_id` omitted) plays the same effect over program
//!   on its own instead (`State::show_scene_shown`): its fade (`transition::ShowFade`, from
//!   the item's `appear` or `disappear`, delay and easing and the default preset's
//!   duration, easing and `unmatched`) goes on the studio beside program's transition,
//!   which keeps running, so the two overlap (*Snapshots*, The show scene). The show runner
//!   shows and hides overlays through `State::set_show_scene_item_shown`, as the engine
//!   (logged as `engine`'s change for undo conflicts): with a `fade_ms`, a plain linear
//!   fade of that length with no delay replaces the item's effect, and 0 cuts. `live.list`
//!   is a query answered from the gesture table, and `values.list` from the shared values.
//! - **`studio.get`** reads the program and preview scenes under the collection lock, and
//!   **`privacy.get`** always reads off (see *No privacy screen* below).
//! - **`source.sizes`** reads each source's size, and every plan and stats tick sends a
//!   `source.size_changed` for each one that changed, under the collection lock (see
//!   *Source sizes* in *Snapshots*). A source's `error` (its last build failed, or the
//!   running source's `failure`: a page that didn't load, a file that stopped decoding) and
//!   `warning` (what of its file it doesn't show) are kept beside the sizes
//!   (`State::problems`) and a change of either is a change too.
//! - **`capture.targets`** lists the platform capture backend's displays, then its windows,
//!   then the video-device backend's devices, each with the formats the engine reads of it
//!   (uncompressed RGBA, BGRA, NV12 or YUY2, and MJPEG), with no engine lock held, since
//!   listing windows and devices calls the OS, and the camera controls it can set
//!   (`VideoDevices::controls`), then the audio backend's input devices, then its output
//!   devices (`AudioIo::devices`), each marked `primary` when it is the system's default of
//!   its direction, then the capture backend's Spout senders, the active one marked
//!   `primary`. A device whose formats or controls can't be read is listed without them.
//!   With no backends it answers `action_failed`, and so it does when the OS refuses all
//!   three lists; when one fails, it answers with the others and logs a warning.
//! - **`font.list`** reads the OS's font folders (`jstream_sources::installed_fonts`) on
//!   the first call, with no engine lock held, and keeps the list in `Shared` for the
//!   engine's life (`tests/fonts.rs`, with a folder of its own through the test-only
//!   `with_font_dirs`). A font whose path isn't UTF-8 is left out, since a lossy copy of
//!   its path would name another file.
//! - **YouTube** actions and queries (`youtube.*`) run with no engine lock held, since most
//!   call the Live API (see *YouTube* under *Outputs*). Without `with_youtube`, YouTube's
//!   API features are off: `youtube.status` answers `unavailable` and the others
//!   `action_failed` saying the build has no OAuth client, and clients hide them.
//! - **Codec downloads** (`codec.downloads`, `codec.download`, `codec.delete`,
//!   `codec_downloads.rs`) are answered from the codec backend's `Codecs::downloads`,
//!   `download` and `delete_download` with no engine lock held, since a download blocks for
//!   as long as Cisco's server takes. The list says, per download, whether `Codecs::list`
//!   has a hardware encoder for its codec. An ID the backend doesn't list, or an engine
//!   with no backends, is `invalid_argument` on `download_id`; a failed download or delete
//!   is `action_failed` with the platform's reason. With no backends the list is empty, as
//!   the mock's is.
//! - **Plugin** actions (`plugin.*`) run with no engine lock held, since a plugin loads,
//!   and may call back into the engine, while its install or enable waits (see *WASM
//!   plugins*).
//! - A call, query or action this engine does not implement answers `internal`, as the mock
//!   does: so far `overlay.*`, until overlay tracks land, and `studio.get`'s `overlays`
//!   stays empty. The `show.*` run actions are the show runner's (Shows); the mock still
//!   answers them `internal`. `show.set` and `show.delete` are edits, applied by the graph
//!   like any other.
//!
//! The engine's answers are the mock's for the differential script: `tests.rs` runs one
//! script of calls against both and compares results, error codes and fields, and events.
//! That script does not call `video.snapshot`. The mock has no compositor and answers it
//! with `internal`, so the two are not compared. Nor does it call `capture.targets` or
//! `font.list`, which the mock answers with a made-up display and window, and made-up
//! fonts. It does send the folder, label and metadata edits: each refusal (a scene's
//! missing label too), the in-use deletes, the reads, undo and redo, and a filed, labelled
//! scene's and a labelled source's delete, which the test checks applies, undone with their
//! metadata; `history.rs` checks the engine's undo of them further. It sends the keyframe
//! edits too: overrides written and cleared (a group's child among them), each refusal, a
//! `live.set` on a keyframe scene, the refused parent delete, and a keyframe scene with a
//! role deleted and undone. It leaves out an `item.remove` that drops an override, since
//! the mock leaves the batch result's `dropped_overrides` empty. The mock stays the
//! reference clients were developed against, and `jstream-graph` the only implementation of
//! the edit rules here.
//!
//! # No privacy screen
//!
//! JStream has no privacy screen. The deprecated `privacy.set` is refused with
//! `unsupported` and audited as a refusal, `privacy.get` always answers `on: false`, and
//! the engine never emits `privacy.changed`. The calls go in 1.0. What a microphone records
//! is decided by the collection: a webcam's paired microphone opens only while its audio is
//! on and the source has at least one send (see *Audio sources* below), so a webcam no bus
//! hears never records. Audio inputs open while the program stage runs, and the stage runs
//! while an H.264 preview stream of the program is open as well as while an output runs, so
//! a microphone the collection hears is open while the app shows the program, as in OBS. A
//! webcam or capture card is open while the program stage runs and a mix or a warm scene
//! shows it, or while it runs and a `webcam` source keeps the device open (`keep_open`, on
//! by default, so the first show starts nothing; see *Preview streams*): with the default,
//! its light is on from the moment the app shows the program of a collection that holds it,
//! and a source with `keep_open` off leaves it off until it is shown. Holding the video
//! open never opens its paired microphone, which follows the sends above. A phone camera's
//! microphone is the phone's, not the host's: the phone's page opens it while the person
//! has the camera started there, unless the source's `microphone` setting is off, and the
//! phone's browser shows that it records.
//!
//! # Keyframe tracks
//!
//! The engine keeps the keyframe each placed scene is switched to on the graph
//! (`Graph::place_keyframe`): no `rev`, never undone or saved, listed by `studio.get`'s
//! `keyframes`. A batch keeps the field.
//! - **Drawing:** planners read that graph. `refresh_shown` copies the collection only
//!   while a gesture has live source settings (`Graph::with_values`); the copy carries the
//!   switched keyframes because it clones the graph. A placed keyframe alone does not
//!   rebuild a copy on each batch. The snapshot planner (`Planner::nested`) draws a placed
//!   scene through the view `view_id(scene, keyframe)`, unless the placing scene's own
//!   keyframe overrides an item in its tree, which keeps drawing it. Audio activity
//!   (`reachable`) follows the same view, so a child the keyframe hides is silent:
//!   `route_audio` and the meters read the graph the planners draw (the collection graph,
//!   or the settings copy while one is open).
//! - **A switch** (`set_keyframe`) checks the scene, keyframe and preset, and does nothing
//!   when the scene already shows that keyframe. When program draws the scene
//!   (`State::draws`) and isn't the scene itself or one of its keyframe scenes
//!   (`State::family_of`), where it draws as itself, and the preset (the default one when
//!   none is named) is a `move` or `fade`, it takes what is on screen (`screen_now`),
//!   switches, and runs the transition from that screen to program as now drawn, as
//!   `item.show` does; `preset_run` builds it. It then redraws and sends
//!   `scene.keyframe_changed`.
//! - **Removal:** after every batch, undo or redo, `changed` releases each switch whose
//!   scene or keyframe scene the collection no longer holds (`reconcile_keyframes`), with
//!   `scene.keyframe_changed` and no `keyframe_id`.
//!
//! # Locking
//!
//! `std::sync::Mutex` locks, always taken in one order: a session's identity lock (held by
//! `hello` while it registers the client), then the start lock (held by `output.start` for
//! the whole start, so starts run one at a time; nothing else takes it), then the engine's
//! collection lock, then the pipeline gate, then a subscription queue's. The program
//! stage's encoder session registry and failure fan-out are leaf locks, taken with no
//! engine lock held; the render and mixer threads take neither. The drop ledger is its own
//! mutex, and so is the audit sink's handle, which is only cloned under it (see *Audit
//! log*). The audio sources' wanted set is a leaf mutex the control side takes under the
//! collection lock; the program stage's `jstream-audio-sources` thread takes it alone, and
//! otherwise only its own inputs mutex and, under that, the drop ledger's, never the
//! collection lock (see *Audio sources*). The JTunnel receiver's slot in it is a leaf mutex
//! of its own, held only to set or clone the receiver; the receiver's thread takes no
//! engine lock, getting opens and closes over a channel (it takes only its own senders
//! list's leaf mutex, which `jtunnel.senders` also takes alone, and reports a change to the
//! list over a one-slot channel that it never waits on; the `jstream-jtunnel-events` thread
//! takes the collection lock to emit `jtunnel.senders_changed`, and `start_jtunnel` and
//! `stop_jtunnel` take it alone, after setting the slot, to emit the same, and
//! `start_jtunnel` then again to name the senders' params); each sender's names are a leaf
//! mutex, which `Receiver::set_names` takes under the collection lock and the receiver's
//! thread alone; its senders' MIDI states are looked up (under `MidiInputs`' leaf lock) as
//! it starts, with no engine lock held; `midi.last_controls` takes that leaf lock under the
//! collection lock to read the inputs' latest control changes. Folder recordings' state
//! (`Shared::recordings`: the engine's own recordings folder and the last recording's
//! encoding) is a leaf lock: `output.start` takes it alone for the fallback encoding, then
//! under the collection and gate locks to resolve an empty folder, and alone again to note
//! the encoding once the recording is active, writing the file after releasing it.
//! `output.status` fills `recording_file` and `recordings_folder` after the query has
//! released the collection lock, taking the gate, then the collection lock, then the
//! recordings lock, each alone. The live data (`Shared::data`) is a leaf lock of its own:
//! the receiver's thread takes it alone to put a state message and set the watches on its
//! key, `data.list` and `data.get` take it alone, outside the collection lock, a `grid`
//! source's painter takes it under its own drawing lock to read its keys (on the paint
//! thread, or in a plan's one catch-up paint under the collection lock, so it is always
//! last), and a plan takes it briefly, last, to find or make the watch each `data` motion
//! modifier names, taking nothing inside it; a frame then reads the watch's cell, one
//! atomic. The `jstream-tempo` thread reads the MIDI state without a lock and takes the
//! collection lock only to publish a tempo value that changed. The camera controls' changes
//! go to the `jstream-camera-controls` thread over a channel, sent under the collection
//! lock; that thread takes no engine lock while it sets them on the device. The CLAP scan's
//! locks (`ClapScans`: one held for a whole scan, so scans run one at a time, and leaf
//! locks on its hosts, reason and last scan) are taken with no engine lock held; a scan
//! takes the collection lock under its scan lock only to add the kinds it found. A quality
//! probe's tap lock (`ProbeTap`) is a leaf: the probe takes it with no engine lock held,
//! and the render thread only tries it. The PTZ heads work the same way as the camera
//! controls: actions and shots go to each `jstream-ptz` thread over a channel, sent under
//! the collection lock, and a head's status is a leaf mutex its thread takes alone and
//! `ptz.list`, `profile.get` and the value tick's PTZ aims (`follow_axes`, for a head's
//! answered pose) take under the collection lock; the thread holds no engine lock while it
//! sends or waits for a reply. A PTZ controller endpoint's thread is a client: each message
//! it translates is a call on its session, which takes the collection lock as any call
//! does, and it holds no lock while it waits on its socket. The engine's list of running
//! endpoints (`Shared::ptz_controllers`) is a leaf mutex, taken alone to add them and by
//! `profile.get` to read their counters, which are atomics. The Cast devices' state
//! (`Shared::casting`) is leaf locks: `cast.devices` takes its scan state alone, outside
//! the collection lock, and under it the scan function's slot to clone it; the
//! `jstream-cast-scan` thread takes the scan state alone to store what it found, then,
//! after releasing it, the collection lock alone to emit `cast.devices_changed`. A cast's
//! start clones the opener under the collection lock and opens it after the locks are
//! released, as any start's open step. The device cameras (`Shared::cameras`) come after
//! the collection lock: their feed map's mutex, then a feed's attachment's, then a
//! session's channel map's, each a leaf below the one before. `camera.attach` reads the
//! source under the collection lock and attaches after releasing it, a source's deletion
//! forgets its feed under it, and the mixer's audio sync reads each feed's sound under it.
//! A camera frame from a session takes only the camera locks, and the `jstream-camera`
//! decoder thread only its feed's picture lock; each releases them before it emits
//! `camera.detached` or `camera.keyframe`, which takes the collection lock to send.
//! `camera.report_controls` and a detach take the camera locks the same way, released
//! before `camera.controls_changed`. After an edit, `Cameras::sync_controls` takes the feed
//! map's mutex, then each feed's attachment's in turn, under the collection lock, and the
//! engine emits what it returns there, as every edit's events are. The collection file's
//! lock comes before the collection lock: a save, or a change kept in the recovery file,
//! holds it, takes the collection lock only to serialize, and writes with it released. An
//! effect-pack update that moved filters through their renames saves once the collection
//! lock is released, while the packs' lock is still held, so the packs' lock comes before
//! the file's; a save never takes the packs' lock. The warm budget's file lock
//! (`Shared::warm_file`) comes before the collection lock: `studio.set_warm` holds it,
//! takes the collection lock only to set the budget and republish the warm scenes, and
//! writes `warm-scenes.json` with it released, so two sets land on disk in order; nothing
//! takes it under another engine lock. The 3D rendering switches' file lock
//! (`Shared::rendering_file`) is taken the same way by `studio.set_rendering`, never with
//! the warm budget's. A held rendering change (`Shared::rendering_held`, the switches the
//! held changes leave) is compared and queued under a lock taken before the collection lock
//! and the queue's; a change applying never takes it, and counts itself down with an
//! atomic, so a job the queue drops at once can apply under it. The sampler and
//! `output.start` take it only to read or register sources, and they release it before
//! taking the collection lock. A source must not call back into the engine while that mutex
//! is held. An output's two encoder subscriptions each sit behind a mutex its output thread
//! takes only to receive or read their counters, never over a send. Whoever drops and
//! counts what is still queued there (that thread, or the stop that has stopped waiting for
//! it) first takes the output's abandon lock, then the video and the audio subscription's;
//! the stop latches the output's drop source, taking the drop ledger, under it. A stopping
//! program stage detaches its mixer from the audio routing under the collection lock, which
//! is why it is never dropped while that lock is held, as its final `stats.tick` already
//! requires. The master's meters are atomics the mixer thread writes and the sampler reads,
//! with no lock. The media clock's hold (`HeldClock`) is a leaf mutex, with nothing taken
//! under it: a reader holds it only for the moment it reads (the sources' thread under its
//! queue lock), and `clock.hold`, `clock.step` and `clock.release` take it under the
//! collection lock. The control side's follower of the program (`Shared::hearing`) is a
//! leaf mutex that `video.snapshot` and the preview source take under the collection lock,
//! reading only atomics under it. The `jstream-sources` thread builds sources and paints
//! the painted ones (*Live sources*) holding no engine lock, then takes the collection lock
//! only to install a build or re-plan, which asks each live source for a frame it already
//! has, apart from one catch-up paint of a painter a plan reaches after the thread skipped
//! it (*Live sources*). Bringing `source.sizes` up to date, after a plan and on each stats
//! tick, asks each running source for its `failure` under the collection lock too; that
//! takes only the source's own leaf locks (a media file's playhead and player state, a
//! page's load failure), never an engine lock. A painter's frame slot has a leaf mutex its
//! writers take, the plan under the collection lock and that thread alone; no draw takes
//! it, and the render thread reads the slot with no lock at all. The snapshot compositor
//! belongs to the snapshot thread, which takes no engine lock; the queue to it is taken
//! only after the collection lock is released, by priming too (*Snapshots*), which asks the
//! GPU context whether it lends before it takes the collection lock to plan the scenes. A
//! warm scene's prime (`flush_warm`) is planned under the collection lock and queued after
//! releasing it; its answer runs on the snapshot thread once the queue's lock is let go,
//! and takes the collection lock alone to mark the scene primed and queue what that asks
//! for. The engine's GPU context (`SharedGpu`, `runtime/gpu.rs`) has locks of its own,
//! never taken under the collection lock: it opens a device holding only its own, and tells
//! the engine of a replaced context after releasing them, which then takes the collection
//! lock to hand it to the browser engine. The preview thread takes its own state lock, and
//! the collection lock alone and only to load the render snapshot, `rev` and the live
//! values, never while drawing or encoding; a session's preview streams and binary channel
//! are leaf locks, and so is the profiler's `ViewMeters` lock, which `preview.report` takes
//! after releasing the collection lock it read the client's name under. The render snapshot
//! is published under the collection lock (which makes the control side its one writer) and
//! loaded by the render thread with no lock at all, as are the live values on the parameter
//! channel. `video.snapshot` reads both under the collection lock and the snapshot thread
//! only receives them. The `jstream-live` thread takes the collection lock only to send due
//! `live.changed` events, release committed values, fire due timeline cues (each runs as
//! its action's call would under that lock, Timelines), advance the running show and move
//! its audio tracks' faders (Shows), and waits without it (on the lock's `Shared::ticker`
//! condvar, which releases it). The `jstream-values` thread does the same: it takes the
//! collection lock for each tick, reads the MIDI state and the live data's watches
//! (atomics) under it, measures the audio scopes its `audio` inputs hear (each scope's ring
//! is lock-free to read, and the heard map is the live sources' snapshot, taken with no
//! lock), and sleeps without it; a binding it starts to follow looks up its MIDI input
//! under `MidiInputs`' leaf lock, or takes the live data's lock briefly, last, to find or
//! make its watch, as a plan does. A `jstream-values` tick also plays the timelines whose
//! wait is over and those a trigger fired, moves the lanes, and runs the MIDI action
//! bindings and data triggers that fired, each as its call would, all under the same
//! collection lock; the note and control logs it reads are lock-free, and a data trigger
//! takes the live data's leaf lock briefly, last, to read its key's message. A channel's
//! level is one atomic (`ChannelCell`); the cell map's lock is a leaf, taken briefly to
//! find or make a cell, by a plan, a binding or the channel driver. A channel action takes
//! the collection lock, then the channel driver's state under it. The WASM plugins'
//! registry lock and the host's lock are taken with no other engine lock held, and released
//! before a plugin loads, before an event is emitted and before a subscription closes;
//! under the registry lock, an entry's grant lock is a leaf, which a plugin's session also
//! takes alone. The plugin file's lock comes before the registry lock: a save holds it
//! while it reads the plugins and writes `plugins.json`, and nothing takes it under the
//! registry lock. The collection file's mutex comes before every other engine lock: a save
//! or a change taken in holds it while it takes the collection lock to serialize, and
//! `collection.open`, `collection.new`, `collection.revert` and `collection.save_as` hold
//! it for the whole call, the stops of the outputs an open stops included, which take only
//! the locks `output.stop` takes; the recent list's mutex is taken alone or after it, and
//! the stream-key scope's mutex is a leaf, set under the collection lock when the file
//! changes and read alone. A plugin's thread holds no engine lock while the plugin runs, so
//! the plugin's calls take the collection lock as any session's do. The live sources'
//! `SourceMeters` (a source's paints, looks and builds, and the plans) are two leaf mutexes
//! the planner takes under the collection lock and `jstream-sources` and the profiler take
//! alone; the `Profiler`'s history, thread-reader, stream and mixer locks are never taken
//! with the collection lock (the mixer thread takes none: its meter is atomics) (*Profile*
//! in Purpose). A stream's poll takes only its queue's lock. No lock is held across an
//! `await`, and a snapshot's reply slot is not held across a wake. `output.start` drops the
//! collection lock before `Compositor::open`. The pipeline gate is not held across device
//! open, that wait, or a join. `output.stop` waits for an in-flight start on the gate's
//! condition variable without holding the collection lock. The publish watcher keeps weak
//! pointers between messages; it takes the collection lock only to settle `reconnecting`,
//! `active` or `failed`, and joins a failed pipeline outside it. A later start waits on
//! that same condition variable, still without the collection lock, until the join
//! finishes. The render, mixer, encode and output threads do not take the collection lock;
//! session counters the host reads sit on their own mutex. A poisoned lock is recovered
//! rather than propagated: `Graph::apply` changes a working copy and replaces the state
//! only on success, and the engine's other changes are single inserts or assignments, so
//! the data stays consistent. Nothing is logged while a lock is held. The YouTube side has
//! two more mutexes, the sign-in state and then the `LiveClient`, taken in that order,
//! after the start lock and never under the collection lock; the client's is held across
//! its blocking Live API calls, so a start waiting on it holds only the start lock. The
//! running outputs' polls and then their audience readings have a mutex each, taken in that
//! order, and the quota estimate's is a leaf, taken under the client's to charge a call and
//! never while taking another.

mod show_audio;
mod shows;

use crate::activity_log::{self, Activity};
use crate::audio::{AudioRouting, MixerHandles};
use crate::audio_sources::AudioSources;
use crate::audit::{self, Audit, AuditEntry, AuditSink};
use crate::collection::{CollectionFile, CollectionFileError};
use crate::drops::{self, DropLedger, DropSource, DropSourceId};
use crate::effect_packs::Packs;
use crate::events::{QueueRef, Subscribers, Subscription};
use crate::forget::ForgetSources;
use crate::frames;
use crate::gesture::{Ended, Gestures};
use crate::history::History;
use crate::jtunnel::JtunnelSetup;
use crate::live::{Built, LiveHost, LiveSources, LoadedAsset};
use crate::load::LoadMeter;
use crate::lock;
use crate::output_stats::{MeterGuard, OutputMeters, ReadSample};
use crate::outputs::Outputs;
use crate::plugins::kinds::{self as clap_kinds, ClapScan};
use crate::preview::{
    Current, Opening, PreviewCapture, PreviewHub, PreviewSource, SessionPreviews,
};
use crate::profile::{DrawMeter, Profiler};
use crate::runtime::{
    Destination, EncodeKey, Encoders, Gate, LivePublish, MediaHost, MixKey, OpenPublish,
    OutputEncode, OutputStats, Pending, PipelineEvent, Program, Release, RenderHub, RenderSnapshot,
    Running, SharedGpu, SharedVideoDevices, SizeChange, StartError, VcamOut, frame_budget, launch,
    launch_program, launch_vcam, parts_from,
};
use crate::session::InProcessControl;
use crate::snapshot::{
    self, CaptureKey, Frame, Look, SnapshotReply, SnapshotWorker, SourceFrameError,
};
use crate::studio::{self, Studio};
use crate::transition;
use crate::values::SharedValues;
use crate::youtube::{NO_YOUTUBE_CLIENT, Youtube, YoutubeSetup};
use jstream_audio::OutputTapId;
use jstream_graph::Graph;
use jstream_media::{FrameSize, MediaTime, Rounding, Timebase};
use jstream_platform::{
    Backends, CaptureTarget, CaptureTargetInfo, Codecs, GpuContext, PluginHosts, ProcessCpu,
    ProcessGpu, Secret, StreamKeyStore, ThreadCpu, ThreadPriority, VideoDeviceInfo, VideoDevices,
};
use jstream_protocol::{
    Action, ActionResult, Batch, Call, CallResult, CaptureFormatInfo, CaptureTargetKind, ClientId,
    CollectionCause, DropCounts, Edit, EncoderProfile, EncoderSessionInfo, EngineLoad, EntityKind,
    Event, FilterChain, FontInfo, FrameSheet, FrameStrip, GestureId, HistoryCall, HistoryDirection,
    IdempotencyKey, KindsCause, LiveOutcome, MAX_WARM_GPU_MIB, MAX_WARM_SCENES, ModelObject,
    OutputHealth, OutputId, OutputKind, OutputState, OutputStatsInfo, PixelSize, PreviewSettings,
    ProbeStream, ProtocolError, Query, QueryResult, RecordContainer, RequestId, Rev, RtmpTarget,
    SceneId, SecretString, SourceId, SourceSize, TransitionPresetId, TransitionStarted, VideoMixId,
    YoutubeAuth,
};
use jstream_sources::AudioScopes;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::task::Waker;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The JStream engine. Every client talks to it through a session it opens with
/// [`connect`](Engine::connect).
///
/// An `Engine` is a handle: cloning it shares the same engine, so a host can hand one
/// clone to each interface (the server's connector, an MCP session). The engine lives as
/// long as any handle or session does; when the last one goes away, every event stream
/// ends after what it has buffered.
///
/// So far it holds the control plane and `video.snapshot`: the scene graph
/// (`jstream-graph`), the outputs' runtime state, the latest CPU frame of each source,
/// per-client idempotency keys, event fan-out, and the drop counters a `stats.tick`
/// reports. Without [`with_backends`](Self::with_backends), an output action only
/// steps the placeholder state machine and the call completes before its future is
/// first polled. With backends and a publish target, `output.start` blocks the call
/// until the pipeline is up or has failed, still without an async runtime. That
/// pipeline registers its drop sources and emits a tick about once a second. The
/// snapshot compositor is opened on the first `video.snapshot`.
#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
    media: Option<Arc<MediaHost>>,
    /// Drop sources, on their own lock so a sample never runs under the collection
    /// lock and a source cannot deadlock by calling back into a command.
    drops: Arc<Mutex<DropLedger>>,
}

/// The collection lock, the render snapshot, and the snapshot thread that owns the
/// snapshot compositor. Every change to what the program mix draws publishes a new render
/// snapshot under the lock. A `video.snapshot` reads `rev` and the published snapshot
/// under the lock, drops it, then queues the snapshot for that thread. The pipeline
/// threads never take the lock.
struct Shared {
    state: Mutex<State>,
    snapshots: SnapshotWorker,
    /// The engine's one GPU context, lent to the program stage, the preview
    /// hub, the snapshot thread and the browser engine. Its locks are its own, never
    /// taken under the collection lock.
    gpu: Arc<SharedGpu>,
    /// How many frame sheets are being taken (#1061), at most [`frames::MAX_SHEETS`].
    sheets: AtomicUsize,
    /// The program's motion controls as `video.snapshot` and the preview hub follow
    /// them while no render thread does ([`Shared::hear_program`]).
    hearing: Mutex<SceneHearing>,
    /// Whether the `jstream-tempo` thread has started: once per engine, however often
    /// JTunnel starts again.
    tempo: AtomicBool,
    /// Wakes the live ticker early, on the collection lock, when a call moves its next
    /// due time earlier than the one it is waiting for ([`State::start_ticker`]).
    ticker: Condvar,
    /// Every JTunnel sender's live data, which the receiver puts
    /// state messages in and `data.list` and `data.get` read. Its lock is its own, a
    /// leaf: never taken under the collection lock by its writer, the receive thread.
    data: jstream_sources::LiveData,
    /// Where `output.set_key` stores stream keys (R-SEC-001). On its own lock, taken
    /// only to clone the handle: the store is never called under the collection lock.
    keys: Mutex<Option<Arc<dyn StreamKeyStore>>>,
    /// Where each executed batch, undo, redo and action is recorded, if the host gave a sink.
    audit: Audit,
    /// The open project, if the host named a file: where `collection.save` writes, and
    /// its unsaved changes. Taken before the collection lock, never while
    /// holding it, so the disk write happens outside it.
    collection_file: Mutex<Option<CollectionFile>>,
    /// The folder the open project's unsaved changes are kept in, once the host names
    /// it. A leaf lock, read when a project opens.
    recovery_folder: Mutex<Option<PathBuf>>,
    /// The projects opened most recently, once the host names their file.
    /// Taken after the collection file's lock, never with the collection lock.
    recent: Mutex<Option<crate::projects::Recent>>,
    /// The warm budget's file, once the host names it. Taken before the
    /// collection lock: `studio.set_warm` holds it while it sets the budget and then
    /// writes the file with the collection lock released, so writes land in order.
    warm_file: Mutex<Option<PathBuf>>,
    /// The 3D rendering switches' file, once the host names it.
    /// Taken before the collection lock, as the warm budget's file is.
    rendering_file: Mutex<Option<PathBuf>>,
    /// The switches the `studio.set_rendering` changes held for a prime and not yet
    /// applied will leave ([`Engine::held_rendering`]), and how many there are: a later
    /// call is compared with them and queued behind them, so the calls apply in their
    /// order. The lock is taken before the collection lock, and never by a change
    /// applying.
    rendering_held: Mutex<jstream_protocol::RenderFeatures>,
    rendering_held_count: AtomicUsize,
    /// Folder recordings: the engine's own recordings folder and the last
    /// recording's encoding, with its file. A leaf lock, taken alone or last.
    recordings: Mutex<crate::recordings::Recordings>,
    /// The open collection file's stream-key scope, derived from its path,
    /// or `None` without a file. Set whenever the file changes; a leaf lock, taken alone
    /// or last.
    key_scope: Mutex<Option<String>>,
    /// The latest audio of the program mix and of every bus a source draws: the mixer
    /// thread pushes each block, and the `waveform` and `spectrum` sources draw it.
    audio_scopes: Arc<AudioScopes>,
    /// The YouTube sign-in and Live API client, if the host gave a setup
    /// ([`Engine::with_youtube`]). On its own lock, taken only to clone the handle: no
    /// YouTube call runs under the collection lock.
    youtube: Mutex<Option<Arc<Youtube>>>,
    /// The preview thread, which draws and encodes every session's preview streams.
    previews: PreviewHub,
    /// What feeds each `remote_camera` source. Its lock is its own, a leaf:
    /// sessions ingest into it without the collection lock.
    cameras: Arc<crate::cameras::Cameras>,
    /// When the engine started, the process CPU time and the idle heartbeat, for
    /// `stats.tick`'s load. Its lock is its own, never taken with the collection's.
    load: LoadMeter,
    /// Each running output's live stats meter, for `stats.tick`'s `outputs` (protocol
    /// 0.57). Its lock is its own: the stats thread takes it before the collection
    /// lock, never with it.
    output_meters: Arc<Mutex<OutputMeters>>,
    /// Where the engine's time goes, for `profile.get`. Its locks are its
    /// own; only its source meters and plan totals are taken under the collection lock.
    profile: Profiler,
    /// The Cast devices the latest scan found, and how to scan and open a cast.
    /// Its locks are its own.
    casting: Arc<crate::cast::Casting>,
    /// What raises the render and mixer threads as each stage starts, once
    /// the host sets it. Its lock is its own, taken only as a stage launches.
    priority: Mutex<Option<Arc<dyn ThreadPriority>>>,
    /// The WASM automation plugins installed this run. On its own lock,
    /// never taken with the collection lock held, nor while a plugin runs.
    #[cfg(feature = "wasm-plugins")]
    automation: crate::plugins::automation::Registry,
    /// The effect packs and their quarantine, once `watch_effect_packs` runs. On its own
    /// lock, never taken with the collection lock held: a poll reads files under it.
    effect_packs: Mutex<Option<crate::effect_packs::Packs>>,
    /// The CLAP plugin hosts and the last scan, for `plugin.clap_scan` and
    /// `plugin.clap_rescan` (0.106). Its locks are its own, never taken with the
    /// collection lock held: a scan runs plugin host processes.
    clap: crate::plugins::scan::ClapScans,
    /// The installed fonts `font.list` reports, read from the OS's font
    /// folders on the first `font.list` and kept for the engine's life. Never read under
    /// the collection lock: reading them reads every font file.
    fonts: OnceLock<Vec<FontInfo>>,
    /// The PTZ controller endpoints running, held weakly so they leave
    /// `profile.get`'s `ptz_controllers` when their handle drops. Its lock is its own.
    ptz_controllers: Mutex<Vec<std::sync::Weak<crate::ptz::controller::EndpointStats>>>,
    /// The folders `font.list` reads instead of the OS's, for tests.
    #[cfg(test)]
    font_dirs: Mutex<Option<Vec<PathBuf>>>,
}

/// A handle to an [`Engine`] that doesn't keep it alive: what a plugin's thread holds,
/// so an engine with plugins installed still ends when its last handle and session go.
#[cfg(feature = "wasm-plugins")]
#[derive(Clone)]
pub(crate) struct WeakEngine {
    shared: Weak<Shared>,
    media: Option<Weak<MediaHost>>,
    drops: Weak<Mutex<DropLedger>>,
}

#[cfg(feature = "wasm-plugins")]
impl WeakEngine {
    /// The engine, while any handle or session keeps it alive.
    pub(crate) fn upgrade(&self) -> Option<Engine> {
        let media = match &self.media {
            Some(media) => Some(media.upgrade()?),
            None => None,
        };
        Some(Engine {
            shared: self.shared.upgrade()?,
            media,
            drops: self.drops.upgrade()?,
        })
    }
}

impl Default for Engine {
    fn default() -> Self {
        let audio_scopes = Arc::new(AudioScopes::new());
        let gpu = Arc::new(SharedGpu::default());
        let data = jstream_sources::LiveData::new();
        Self {
            shared: Arc::new_cyclic(|shared: &Weak<Shared>| {
                let mut state = State::default();
                state.graph = Graph::new().with_kinds(crate::kinds::builtin());
                let host: Weak<dyn LiveHost> = shared.clone();
                state.live = LiveSources::new(host);
                state.shared = shared.clone();
                state.live.set_audio_scopes(Arc::clone(&audio_scopes));
                state
                    .live
                    .set_midi(Arc::new(jstream_sources::MidiInputs::new()));
                state.live.set_data(data.clone());
                let profile = Profiler::new(frame_budget(), state.live.meters());
                let cameras = Arc::new(crate::cameras::Cameras::new(
                    Arc::clone(state.live.clock()) as Arc<dyn jstream_platform::MediaClock>,
                ));
                {
                    let shared = shared.clone();
                    cameras.set_emit(Arc::new(move |event: &Event| {
                        if let Some(shared) = shared.upgrade() {
                            let mut wake = Vec::new();
                            lock(&shared.state).subscribers.emit(event, &mut wake);
                            wake_all(wake);
                        }
                    }));
                }
                Shared {
                    state: Mutex::new(state),
                    snapshots: SnapshotWorker::new(Arc::clone(&gpu)),
                    gpu,
                    sheets: AtomicUsize::new(0),
                    hearing: Mutex::new(SceneHearing::default()),
                    tempo: AtomicBool::new(false),
                    ticker: Condvar::new(),
                    data,
                    keys: Mutex::new(None),
                    audit: Audit::default(),
                    collection_file: Mutex::new(None),
                    recovery_folder: Mutex::new(None),
                    recent: Mutex::new(None),
                    warm_file: Mutex::new(None),
                    rendering_file: Mutex::new(None),
                    rendering_held: Mutex::default(),
                    rendering_held_count: AtomicUsize::new(0),
                    recordings: Mutex::new(crate::recordings::Recordings::default()),
                    key_scope: Mutex::new(None),
                    audio_scopes,
                    youtube: Mutex::new(None),
                    previews: PreviewHub::default(),
                    cameras,
                    load: LoadMeter::default(),
                    output_meters: Arc::default(),
                    profile,
                    casting: Arc::new(crate::cast::Casting::new()),
                    priority: Mutex::new(None),
                    #[cfg(feature = "wasm-plugins")]
                    automation: crate::plugins::automation::Registry::default(),
                    effect_packs: Mutex::new(None),
                    clap: crate::plugins::scan::ClapScans::default(),
                    fonts: OnceLock::new(),
                    ptz_controllers: Mutex::new(Vec::new()),
                    #[cfg(test)]
                    font_dirs: Mutex::new(None),
                }
            }),
            media: None,
            drops: Arc::new(Mutex::new(DropLedger::default())),
        }
    }
}

impl Engine {
    /// An engine with an empty collection at `rev` 0 and no outputs.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores the latest straight-alpha sRGB RGBA8 frame of `source_id`.
    ///
    /// This is runtime state: it does not change `rev`, and the only event it can send
    /// is a `source.size_changed` when the frame changes the source's size. A snapshot
    /// uses it when an item places that source. A frame may arrive before the source
    /// exists; it is kept either way. Replaces any frame already stored for the id.
    /// A `source.delete` drops the deleted source's frame.
    ///
    /// # Errors
    /// [`SourceFrameError::Empty`] when a side is zero, [`SourceFrameError::TooLarge`]
    /// when the buffer would not fit, and [`SourceFrameError::Length`] when `rgba` is
    /// not `width * height * 4` bytes.
    pub fn set_source_frame(
        &self,
        source_id: &SourceId,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), SourceFrameError> {
        // Copied before the lock is taken; only the version is assigned under it.
        let frame = Frame::new(width, height, rgba, 0)?;
        let mut state = lock(&self.shared.state);
        state.frame_versions = state.frame_versions.saturating_add(1);
        let frame = frame.with_version(state.frame_versions);
        state.frames.insert(source_id.clone(), frame);
        state.publish_render();
        let mut wake = Vec::new();
        state.sync_sizes(&mut wake);
        state.feed_pages();
        drop(state);
        wake_all(wake);
        Ok(())
    }

    /// Makes `scene_id` the internal show scene, or clears it with `None`: the scene
    /// every output, recording, virtual camera and the program monitor draw over
    /// program, with program (its transitions included) as its bottom layer and its
    /// items above. Its items are ordinary items: what they show, where, and whether
    /// they are shown is edited as any scene's. Clients never see it in the scene lists,
    /// and nothing may show it: no `scene` source, settings reference, video mix,
    /// program or preview. The marker is saved in the collection file, so
    /// this writes the file at once, though it is not a revision; it emits no event of
    /// its own, but if program or preview was on it, they move to the first other scene
    /// and `studio.changed` says so.
    ///
    /// Returns `false`, and changes nothing, for a scene the collection doesn't have or
    /// that something already shows ([`Graph::set_show_scene`]).
    pub fn set_show_scene(&self, scene_id: Option<SceneId>) -> bool {
        let mut guard = lock(&self.shared.state);
        if !guard.graph.set_show_scene(scene_id) {
            return false;
        }
        let state = &mut *guard;
        let moved = state.studio.reconcile(state.graph.state());
        state.publish_warm();
        state.redraw();
        let mut wake = Vec::new();
        if moved {
            state.emit_studio(
                &ClientId::new("engine"),
                &RequestId::new("show"),
                None,
                &mut wake,
            );
        }
        drop(guard);
        wake_all(wake);
        // Not a revision, so a save that waits for `rev` to move would miss it (#1748).
        self.shared.save_marker();
        true
    }

    /// Adds an output in the `stopped` state, so `output.start`, `output.stop` and
    /// `output.status` can name it. Outputs are runtime state: this changes no `rev` and
    /// emits no event. Adding an ID twice keeps the first.
    ///
    /// A declared output is a placeholder: it has no target, so it is not in the
    /// collection. `output.create` configures an output through the protocol instead.
    #[must_use]
    pub fn with_output(self, output_id: OutputId) -> Self {
        lock(&self.shared.state).outputs.add(output_id);
        self
    }

    /// Gives the engine the OS credential store that holds stream keys (R-SEC-001):
    /// `output.set_key` writes to it, `output.clear_key` removes from it, and
    /// `output.status` reports whether it holds a key. Without one, those actions fail
    /// with `action_failed` and `key_set` is `false`. Clones share the store, made
    /// before or after.
    #[must_use]
    pub fn with_key_store(self, store: Arc<dyn StreamKeyStore>) -> Self {
        *lock(&self.shared.keys) = Some(store);
        self.scope_startup_keys();
        self
    }

    /// Keeps the projects opened most recently in the file at `path`:
    /// `collection.info` lists them, and every `collection.open`, `collection.new` and
    /// `collection.save_as` puts its file first. The open collection file goes first now.
    /// A file that can't be read is logged and replaced on the next change.
    #[must_use]
    pub fn with_recent_collections(self, path: impl Into<PathBuf>) -> Self {
        *lock(&self.shared.recent) = Some(crate::projects::Recent::load(path.into()));
        self.note_recent();
        self
    }

    /// Keeps the warm budget (`studio.set_warm`) in the file at `path`:
    /// the budget it holds applies now, and every change is saved there. A file that
    /// can't be read is logged and replaced on the next change.
    #[must_use]
    pub fn with_warm_file(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if let Some(budget) = crate::warm_file::load(&path) {
            let mut state = lock(&self.shared.state);
            let scenes = state.studio.set_budget(budget.scenes as usize);
            if state.studio.set_gpu_mib(budget.gpu_mib) | scenes {
                state.publish_warm();
            }
        }
        *lock(&self.shared.warm_file) = Some(path);
        self
    }

    /// Keeps the 3D rendering switches (`studio.set_rendering`) in
    /// the file at `path`: the switches it holds apply now, and every change is saved
    /// there. A file that can't be read is logged and replaced on the next change.
    #[must_use]
    pub fn with_rendering_file(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if let Some(features) = crate::rendering_file::load(&path) {
            let mut state = lock(&self.shared.state);
            if state.live.set_features(features) {
                state.redraw();
            }
        }
        *lock(&self.shared.rendering_file) = Some(path);
        self
    }

    /// Records folder recording outputs with an empty folder into `folder`, the
    /// engine's own recordings folder: `JStream` in the person's Videos
    /// folder. Without one, such an output's start fails.
    #[must_use]
    pub fn with_recordings_folder(self, folder: impl Into<PathBuf>) -> Self {
        lock(&self.shared.recordings).folder = Some(folder.into());
        self
    }

    /// Keeps the last recording's encoding in the file at `path`: a recording
    /// output with no encoder profile of its own records with it, and every recording
    /// that starts with another saves it there. A file that can't be read is logged and
    /// replaced by the next recording.
    #[must_use]
    pub fn with_last_recording_file(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let last = crate::recordings::load(&path);
        let mut recordings = lock(&self.shared.recordings);
        if last.is_some() {
            recordings.last = last;
        }
        recordings.file = Some(path);
        drop(recordings);
        self
    }

    /// `studio.set_rendering` (0.147), or `None` for any other
    /// call: applied at once, as it is without a GPU context to share. With one, the
    /// call holds the change until the program scene is primed with it
    /// ([`Self::held_rendering`]).
    fn rendering_call(&self, call: &Call) -> Option<Result<CallResult, ProtocolError>> {
        let Call::Action {
            action: Action::StudioSetRendering { change },
        } = call
        else {
            return None;
        };
        if let Some(refusal) = rendering_refusal(change) {
            return Some(Err(refusal));
        }
        self.apply_rendering(change);
        Some(Ok(CallResult::action()))
    }

    /// The `studio.set_rendering` with a GPU context to share: the program scene is
    /// planned alone with the switches the change makes and primed on the snapshot
    /// thread, and only then does the change apply and the call answer. The program
    /// stage then finds the pipelines a switch turned on draws with made, and its frame
    /// with them waits for no compile; the change shows a moment later instead (the
    /// time its shaders take). One that changes nothing, or a collection with no
    /// program scene, applies at once, unless another is still held: each is compared
    /// with the switches the held ones leave and queued behind them, so the calls apply
    /// in their order. A held change waits for every prime queued before it, so one made
    /// soon after another can take seconds to answer. The call is audited when it
    /// answers.
    fn held_rendering(
        &self,
        change: jstream_protocol::RenderFeaturesChange,
        audit: audit::Pending,
        client_id: &ClientId,
        request_id: &RequestId,
    ) -> SnapshotReply {
        let (reply, waiting) = snapshot::reply_pair();
        let shared = Arc::clone(&self.shared);
        let engine = self.clone();
        let (client_id, request_id) = (client_id.clone(), request_id.clone());
        let finish = move || {
            engine.apply_rendering(&change);
            // Counted down once applied: a call that finds none held compares with the
            // switches in force, this change among them.
            engine
                .shared
                .rendering_held_count
                .fetch_sub(1, Ordering::SeqCst);
            let result = Ok(CallResult::action());
            engine.record(audit.finish(&client_id, &request_id, &result));
            reply.send(result);
        };
        // Compared and queued under this lock, so the calls queue in the order they are
        // compared in. A change counts itself down without it, so a job the queue drops
        // at once (its thread gone) can run here.
        let mut held = lock(&shared.rendering_held);
        let waiting_ahead = shared.rendering_held_count.load(Ordering::SeqCst) > 0;
        let primed = {
            let mut state = lock(&shared.state);
            let now = state.live.filter_assets().features();
            let before = if waiting_ahead { *held } else { now };
            let features = before.with(&change);
            *held = features;
            let program = state.studio.program().cloned();
            match program {
                Some(scene_id) if features != before => state
                    .plan_scene_alone_with(&scene_id, Some(features))
                    .map(|shot| Some((shot, state.live.now()))),
                // Nothing to prime, but behind a change still held: it waits its turn.
                _ if waiting_ahead => Some(None),
                _ => None,
            }
        };
        // Counted before it can run, so its own count down balances.
        shared.rendering_held_count.fetch_add(1, Ordering::SeqCst);
        match primed {
            Some(Some((shot, at))) => shared.snapshots.prime_then(shot, at, Box::new(finish)),
            Some(None) => shared.snapshots.then_in_turn(Box::new(finish)),
            None => {
                drop(held);
                finish();
            }
        }
        waiting
    }

    /// Applies a checked `studio.set_rendering` change: the switches it names take its
    /// values, the engine re-plans and saves them when one changed, and every scene is
    /// primed with them.
    fn apply_rendering(&self, change: &jstream_protocol::RenderFeaturesChange) {
        let file = lock(&self.shared.rendering_file);
        let saved = {
            let mut state = lock(&self.shared.state);
            let features = state.live.filter_assets().features().with(change);
            let changed = state.live.set_features(features);
            if changed {
                state.redraw();
            }
            changed.then_some(features)
        };
        if let Some(features) = saved
            && let Some(path) = file.as_ref()
        {
            crate::rendering_file::save(path, features);
        }
        drop(file);
        // A switch turned on draws with pipelines no scene needed before (a shadow
        // map's, a screen-space reflection's): the other scenes are compiled now too.
        if saved.is_some() {
            self.prime_scenes();
        }
    }

    /// `studio.set_warm` (0.115; `gpu_mib` since 0.117), or
    /// `None` for any other call.
    fn warm_call(&self, call: &Call) -> Option<Result<CallResult, ProtocolError>> {
        let Call::Action {
            action: Action::StudioSetWarm { scenes, gpu_mib },
        } = call
        else {
            return None;
        };
        let scenes = *scenes;
        if scenes > MAX_WARM_SCENES {
            return Some(Err(ProtocolError::invalid_argument(
                "scenes",
                format!("at most {MAX_WARM_SCENES} scenes are kept warm"),
            )));
        }
        if gpu_mib.is_some_and(|mib| mib > MAX_WARM_GPU_MIB) {
            return Some(Err(ProtocolError::invalid_argument(
                "gpu_mib",
                format!("the GPU limit is at most {MAX_WARM_GPU_MIB} MiB"),
            )));
        }
        let file = lock(&self.shared.warm_file);
        let saved = {
            let mut state = lock(&self.shared.state);
            let mut changed = state.studio.set_budget(scenes as usize);
            if let Some(mib) = *gpu_mib {
                changed |= state.studio.set_gpu_mib(mib);
            }
            if changed {
                state.publish_warm();
            }
            changed.then(|| crate::warm_file::Budget {
                scenes,
                gpu_mib: state.studio.gpu_mib(),
            })
        };
        if let Some(budget) = saved
            && let Some(path) = file.as_ref()
        {
            crate::warm_file::save(path, budget);
        }
        Some(Ok(CallResult::action()))
    }

    /// The name the key store holds `output_id`'s stream key under in the open
    /// collection: `<scope>/<output_id>`, where the scope is derived from
    /// the collection file's path, or the bare output ID when the host named no file. A
    /// host's publish opener reads the key under it.
    pub fn stream_key_name(&self, output_id: &OutputId) -> String {
        crate::projects::key_name(lock(&self.shared.key_scope).as_deref(), output_id)
    }

    /// Moves the startup collection's stream keys from their bare output IDs, where they
    /// were stored before projects, to its scope once the engine has both a collection
    /// file and a key store. Each bare key is copied to its scoped name,
    /// unless one is there already, and then removed. A store failure leaves that key
    /// where it was and is logged; the next start tries again.
    fn scope_startup_keys(&self) {
        let Some(store) = self.key_store() else {
            return;
        };
        let Some(scope) = lock(&self.shared.key_scope).clone() else {
            return;
        };
        let outputs: Vec<OutputId> = lock(&self.shared.state)
            .graph
            .state()
            .outputs()
            .map(|o| o.id().clone())
            .collect();
        for output_id in outputs {
            let scoped = crate::projects::key_name(Some(&scope), &output_id);
            let moved = store.get(output_id.as_str()).and_then(|bare| match bare {
                None => Ok(false),
                Some(_) if store.is_set(&scoped)? => Ok(true),
                Some(key) => store.set(&scoped, &key).map(|()| true),
            });
            match moved {
                Ok(true) => {
                    if let Err(err) = store.clear(output_id.as_str()) {
                        tracing::warn!(output_id = %output_id, "an unscoped stream key was not removed: {err}");
                    }
                }
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(output_id = %output_id, "a stream key was not scoped: {err}");
                }
            }
        }
    }

    /// Puts the open collection file first in the recent list, when the host named
    /// both.
    fn note_recent(&self) {
        let path = lock(&self.shared.collection_file)
            .as_ref()
            .map(|file| crate::projects::path_text(&crate::projects::absolute(file.path())));
        if let (Some(path), Some(recent)) = (path, lock(&self.shared.recent).as_mut()) {
            recent.push(path);
        }
    }

    /// Scans the CLAP search directories with `hosts` and adds each audio
    /// effect found to `kind.list` and `kind.describe` as an audio-filter kind,
    /// `clap/<plugin id>`, with the plugin's parameters as its settings. A kind an
    /// earlier scan found stays. Each plugin file is scanned in its own host process, so
    /// this can take seconds: call it from a worker thread. The engine's locks are held
    /// only to add the kinds, after the scan.
    ///
    /// The engine keeps `hosts`, so `plugin.clap_rescan` (0.106) can scan again, and the
    /// scan, which `plugin.clap_scan` reports. A scan that starts while another runs
    /// waits for it.
    ///
    /// From then on a source's audio chain runs its CLAP filters, each in a host process
    /// `hosts` starts. A collection may hold CLAP filters before the scan that
    /// describes their kinds (it loads before the scan runs): they are bypassed until
    /// then.
    pub fn scan_clap_plugins(&self, hosts: Arc<dyn PluginHosts>) -> ClapScan {
        self.shared.clap.set_hosts(Arc::clone(&hosts));
        self.rescan_clap(hosts)
    }

    /// Records why this engine hosts no CLAP plugins, for `plugin.clap_scan` to report,
    /// when the host couldn't set up its plugin hosts. Ignored once it has given some.
    pub fn set_clap_unavailable(&self, reason: impl Into<String>) {
        self.shared.clap.set_unavailable(reason.into());
    }

    /// One scan with `hosts`, after any scan running now.
    fn rescan_clap(&self, hosts: Arc<dyn PluginHosts>) -> ClapScan {
        let _running = self.shared.clap.begin();
        let _one_at_a_time = lock(&self.shared.clap.scan_lock);
        let scan = clap_kinds::scan(hosts.as_ref());
        let mut wake = Vec::new();
        {
            let mut state = lock(&self.shared.state);
            // Only a kind that is new, or described differently, changes `kind.list`.
            let changed = scan
                .kinds
                .iter()
                .any(|k| state.graph.kind(&k.descriptor.kind_id) != Some(&k.descriptor));
            state.graph = std::mem::take(&mut state.graph)
                .with_kinds(scan.kinds.iter().map(|k| k.descriptor.clone()));
            state.audio.add_clap_plugins(
                hosts,
                scan.kinds.iter().map(|k| {
                    (
                        k.descriptor.kind_id.clone(),
                        (k.file.clone(), k.plugin_id.clone()),
                    )
                }),
            );
            if changed {
                state.subscribers.emit(
                    &Event::KindsChanged {
                        cause: KindsCause::ClapScan,
                    },
                    &mut wake,
                );
            }
        }
        wake_all(wake);
        self.shared.clap.finished(&scan);
        for (file, error) in &scan.failed {
            tracing::warn!(file = %file.display(), %error, "a CLAP plugin file could not be scanned");
        }
        tracing::info!(found = scan.kinds.len(), "scanned the CLAP plugins");
        scan
    }

    /// `plugin.clap_scan` and `plugin.clap_rescan` (0.106), or `None` for another call.
    fn clap_call(&self, call: &Call) -> Option<Result<CallResult, ProtocolError>> {
        match call {
            Call::Query {
                query: Query::PluginClapScan,
            } => Some(Ok(CallResult::Query {
                result: QueryResult::PluginClapScan {
                    scan: self.shared.clap.info(),
                },
            })),
            _ => None,
        }
    }

    /// `plugin.clap_rescan` (0.106): scans on a `jstream-clap-scan` thread, as the startup
    /// scan runs, and answers once it ends. Each plugin file is scanned in its own host
    /// process, so a scan can take seconds; the session that asked keeps its events,
    /// frames and other answers meanwhile. The call is audited when it answers.
    fn clap_rescan(
        &self,
        audit: audit::Pending,
        client_id: &ClientId,
        request_id: &RequestId,
    ) -> SnapshotReply {
        let (reply, waiting) = snapshot::reply_pair();
        let Some(hosts) = self.shared.clap.hosts() else {
            let result = Err(ProtocolError::Unsupported {
                call: "plugin.clap_rescan".into(),
            });
            self.record(audit.finish(client_id, request_id, &result));
            reply.send(result);
            return waiting;
        };
        let engine = self.clone();
        let (client_id, request_id) = (client_id.clone(), request_id.clone());
        let spawned = thread::Builder::new()
            .name("jstream-clap-scan".into())
            .spawn(move || {
                engine.rescan_clap(hosts);
                let result = Ok(CallResult::action());
                engine.record(audit.finish(&client_id, &request_id, &result));
                reply.send(result);
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "could not start a thread to rescan the CLAP plugins");
        }
        waiting
    }

    /// Loads the WGSL effect packs in `root`, a folder of pack folders, and
    /// keeps them in step with it while the engine lives. Each effect becomes a
    /// `video_filter` kind, `<pack>/<effect>`, in `kind.list` and `kind.describe`, and a
    /// chain draws its filters like a built-in kind's. The packs are loaded before this
    /// returns. A thread then polls the folder ([`jstream_effects::DEFAULT_POLL_INTERVAL`]):
    /// a pack added, edited or removed changes its kinds, and what draws them, on the
    /// next poll. A pack that fails to load is logged; one that fails a reload keeps its
    /// last good version. A filter of a kind no loaded pack has is bypassed, as before its
    /// pack loads. A missing `root` holds no packs, and is watched for packs to appear.
    ///
    /// The quarantine of effects a GPU device loss was blamed on (#349) is kept in
    /// `root` too. Call it once: a second call is logged and ignored.
    pub fn watch_effect_packs(&self, root: impl Into<PathBuf>) {
        {
            let mut packs = lock(&self.shared.effect_packs);
            if packs.is_some() {
                tracing::warn!("effect packs are already watched; one folder per engine");
                return;
            }
            let update = packs
                .insert(crate::effect_packs::Packs::new(root.into()))
                .poll();
            if let Some(update) = update {
                self.shared.install_effects(update);
            }
        }
        let shared = Arc::downgrade(&self.shared);
        let spawned = thread::Builder::new()
            .name("jstream-effect-packs".into())
            .spawn(move || {
                loop {
                    thread::sleep(jstream_effects::DEFAULT_POLL_INTERVAL);
                    let Some(shared) = shared.upgrade() else {
                        return;
                    };
                    // Installed under the packs' lock, so an update can't land after
                    // a newer one (a blame's or an enable's) and undo it.
                    let mut packs = lock(&shared.effect_packs);
                    if let Some(update) = packs.as_mut().and_then(Packs::poll) {
                        shared.install_effects(update);
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "effect pack watcher did not start; packs won't reload");
        }
    }

    /// `effect.enable`: lifts a quarantine, then re-plans. Runs with no engine lock
    /// held, as the poll takes the packs' lock. Every pack update is installed under
    /// the packs' lock (then the collection's; nothing takes them the other way round),
    /// so an older update can't overwrite a newer one.
    fn effect_enable(&self, kind_id: &str) -> Result<CallResult, ProtocolError> {
        let mut packs = lock(&self.shared.effect_packs);
        let update = match packs.as_mut() {
            Some(packs) => packs.enable(kind_id)?,
            None => {
                return Err(ProtocolError::invalid_argument(
                    "kind_id",
                    format!("no effect pack has a kind `{kind_id}`: the engine loads no packs"),
                ));
            }
        };
        if let Some(update) = update {
            self.shared.install_effects(update);
        }
        Ok(CallResult::action())
    }

    /// `pack.write`, `pack.delete`, `pack.list` and `pack.read`, or `None`
    /// for any other call. Run under the packs' lock, as `effect.enable` is, so the
    /// watcher is held while a write stages, swaps and loads, and its update is
    /// installed before the lock is let go.
    fn pack_call(
        &self,
        client_id: &ClientId,
        call: &Call,
    ) -> Option<Result<CallResult, ProtocolError>> {
        // An engine that watches no packs folder (`watch_effect_packs`) loads no packs.
        let no_packs = |call: &str| {
            Err(ProtocolError::Unsupported {
                call: call.to_owned(),
            })
        };
        match call {
            Call::Action {
                action: Action::PackWrite { pack, files },
            } => {
                let writer = lock(&self.shared.state)
                    .client_names
                    .get(client_id)
                    .cloned()
                    .unwrap_or_default();
                let mut packs = lock(&self.shared.effect_packs);
                let Some(packs) = packs.as_mut() else {
                    return Some(no_packs("pack.write"));
                };
                Some(packs.write(pack, files, &writer).map(|(info, update)| {
                    if let Some(update) = update {
                        self.shared.install_effects(update);
                    }
                    CallResult::Action {
                        result: Some(ActionResult::PackWrite { pack: info }),
                    }
                }))
            }
            Call::Action {
                action: Action::PackDelete { pack },
            } => {
                let mut packs = lock(&self.shared.effect_packs);
                let Some(packs) = packs.as_mut() else {
                    return Some(no_packs("pack.delete"));
                };
                Some(packs.delete(pack).map(|update| {
                    if let Some(update) = update {
                        self.shared.install_effects(update);
                    }
                    CallResult::action()
                }))
            }
            Call::Query {
                query: Query::PackList,
            } => {
                let packs = lock(&self.shared.effect_packs);
                let Some(packs) = packs.as_ref() else {
                    return Some(no_packs("pack.list"));
                };
                Some(Ok(CallResult::Query {
                    result: QueryResult::PackList {
                        packs: packs.list(),
                    },
                }))
            }
            Call::Query {
                query: Query::PackRead { pack, path },
            } => {
                let packs = lock(&self.shared.effect_packs);
                let Some(packs) = packs.as_ref() else {
                    return Some(no_packs("pack.read"));
                };
                Some(
                    packs
                        .read(pack, path.as_deref())
                        .map(|files| CallResult::Query {
                            result: QueryResult::PackRead { files },
                        }),
                )
            }
            _ => None,
        }
    }

    /// The rate of each live preview stream.
    #[cfg(test)]
    pub(crate) fn preview_rates(&self) -> Vec<u32> {
        self.shared.previews.rates()
    }

    /// Installs a pack update as the watcher, a blame or `effect.enable` does.
    #[cfg(test)]
    pub(crate) fn install_effects(&self, update: crate::effect_packs::Update) {
        self.shared.install_effects(update);
    }

    /// The body of the program stage's `jstream-device-losses` thread: for each GPU
    /// device the render thread lost (#349), with the pack kinds the frames before the
    /// loss drew, blames and quarantines them, re-plans without them, and sends
    /// `gpu.device_lost`; for each pack kind whose pass ran too long on the GPU, does
    /// the same for that kind and sends `gpu.effect_slow`. The render thread hands them
    /// over a channel, so it takes no lock and writes no file itself (R-RT-003). It ends
    /// once the render thread drops its sender, and holds the shared collection like
    /// the capture-sizes thread.
    pub(crate) fn device_loss_watch(
        &self,
        events: Receiver<crate::runtime::GpuEvent>,
    ) -> impl FnOnce() + Send + 'static {
        let shared = Arc::clone(&self.shared);
        move || {
            for event in events {
                match event {
                    crate::runtime::GpuEvent::Lost(loss) => shared.device_lost(loss),
                    crate::runtime::GpuEvent::Slow(slow) => shared.effect_slow(slow),
                }
            }
        }
    }

    /// Gives the engine YouTube: a Google OAuth client, the HTTPS transport
    /// and the store for the account's refresh token. The host passes
    /// [`YoutubeSetup::built_in`] when the build has a built-in client, or a
    /// developer's override built with [`YoutubeSetup::new`]. The YouTube actions
    /// and queries then work, and an output with a `youtube` target can start. Without
    /// it, YouTube's API features are off: `youtube.status` reports `unavailable`, the
    /// other YouTube calls fail with `action_failed` saying the build has no client, and
    /// clients hide them. Reads the store once, here: a token kept by an earlier sign-in
    /// signs the engine in. Configure this before [`connect`](Self::connect).
    #[must_use]
    pub fn with_youtube(self, setup: YoutubeSetup) -> Self {
        let shared = Arc::downgrade(&self.shared);
        let emit = Arc::new(move |event: Event| {
            if let Some(shared) = shared.upgrade() {
                let mut wake = Vec::new();
                lock(&shared.state).subscribers.emit(&event, &mut wake);
                wake_all(wake);
            }
        });
        *lock(&self.shared.youtube) = Some(Arc::new(Youtube::new(setup, emit)));
        self
    }

    /// The YouTube side, if the host gave one. The handle is cloned so no engine lock
    /// is held while it calls YouTube.
    pub(crate) fn youtube(&self) -> Option<Arc<Youtube>> {
        lock(&self.shared.youtube).clone()
    }

    /// Records every batch, undo, redo and action this engine executes in `sink`, after
    /// the call and with no engine lock held (see [`AuditSink`]). Without a sink nothing
    /// is written to it; the in-memory activity log (`activity.list`) keeps
    /// the last entries either way. Every clone of the engine shares it.
    #[must_use]
    pub fn with_audit(self, sink: Arc<dyn AuditSink>) -> Self {
        self.shared.audit.set(sink);
        self
    }

    /// Saves the installed WASM plugins and their grants in `plugins.json` in the folder
    /// `dir` from now on, after every install, grant, enable and disable, and loads the
    /// ones saved there now: each that was enabled is loaded again, as `plugin.enable`
    /// loads it. The folder and file are created if missing. A file that can't
    /// be read, or that a newer version wrote, is logged at `error` and left as it is, and
    /// then no plugin is loaded or saved this run. Built without the `wasm-plugins`
    /// feature, the engine runs no plugins and this does nothing.
    ///
    /// Call it once the engine is built, after [`with_backends`](Self::with_backends)
    /// and the other `with_` methods: a plugin it loads holds a handle to the engine as
    /// it is at this call, so one opened earlier would act on an engine without its
    /// media host. A second call is logged and ignored.
    pub fn open_plugin_dir(&self, dir: impl Into<PathBuf>) {
        #[cfg(feature = "wasm-plugins")]
        crate::plugins::automation::open_dir(self, dir.into());
        #[cfg(not(feature = "wasm-plugins"))]
        {
            let _ = dir.into();
            tracing::debug!("built without WASM plugins: no plugin folder to open");
        }
    }

    /// Keeps the open project's unsaved changes in `folder`: every change
    /// that leaves the collection different from the project file writes it to a file
    /// there named by the project's path, removed again once the project is saved or the
    /// changes are dropped. A project that opens with such a file restores it, unsaved
    /// and recovered, so a crash or a quit without saving loses nothing. Configure this
    /// before [`with_collection_file`](Self::with_collection_file). Without it, unsaved
    /// changes live only in memory.
    #[must_use]
    pub fn with_recovery_folder(self, folder: impl Into<PathBuf>) -> Self {
        *lock(&self.shared.recovery_folder) = Some(folder.into());
        self
    }

    /// Opens the project in the file at `path`: loads the collection from it, and
    /// writes it there only on `collection.save`. Configure this before
    /// [`connect`](Self::connect): it replaces the collection and its `rev` with the
    /// file's, or with the project's unsaved changes when the recovery folder
    /// ([`with_recovery_folder`](Self::with_recovery_folder)) keeps some.
    ///
    /// The file is a versioned JSON collection (`jstream-graph`), upgraded on load if it
    /// is older, and checked as edits are, against this engine's kinds. When there is
    /// no file at `path`, it is created with the current collection, given the
    /// prototype's four sample labels if it has none
    /// ([`Graph::with_sample_labels`](jstream_graph::Graph::with_sample_labels)), the
    /// default recording output and the default microphone and desktop audio sources
    /// ([`Graph::with_default_audio`](jstream_graph::Graph::with_default_audio)) when it
    /// has none of their kinds, still at its `rev`, so a path that can't be written fails
    /// here rather than at the first change.
    ///
    /// Every applied batch, undo and redo then marks the project unsaved, or saved again
    /// when it brings back the file's collection, and writes the recovery file before
    /// its call returns. A failed write is logged at `error` and leaves the call's
    /// result as it is: the change is applied, and the next change writes again. The
    /// `rev` is saved too, so revisions keep increasing across restarts and an
    /// `expected_rev` from before one can't match a different state. Undo history,
    /// idempotency keys and the program scene are not saved: the loaded collection's
    /// first scene goes on program.
    ///
    /// # Errors
    /// [`CollectionFileError`] when the file can't be read, holds no loadable
    /// collection (it is then left as it is), or can't be created.
    pub fn with_collection_file(
        self,
        path: impl Into<PathBuf>,
    ) -> Result<Self, CollectionFileError> {
        {
            let mut file = lock(&self.shared.collection_file);
            // The file is read (or created) with only the file's lock held, from a copy
            // of the graph taken under the collection lock.
            let current = lock(&self.shared.state).graph.clone();
            let recovery = lock(&self.shared.recovery_folder).clone();
            let (opened, graph) = CollectionFile::open(path.into(), &current, recovery.as_deref())?;
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            state.graph = graph;
            // A new collection, not an edit: its revisions may repeat the old one's.
            state.source_copies.clear();
            state.outputs.sync(state.graph.state());
            // Program is not saved: the loaded collection's first scene goes on it, with
            // no event, as no client is connected yet.
            state.studio = state.studio.fresh();
            state.studio.reconcile(state.graph.state());
            // `collection` asset references are relative to the file's folder.
            state
                .live
                .set_collection_folder(opened.folder().map(Path::to_path_buf));
            state.live.sync(state.graph.state());
            state
                .audio
                .sync(state.graph.state(), state.own_audio(state.graph.state()));
            state.camera_controls.sync(state.graph.state());
            state.route_audio();
            // The loaded collection is what the program mix draws now.
            state.publish_render();
            // No client is connected yet, so nobody is woken.
            state.sync_sizes(&mut Vec::new());
            state.feed_pages();
            // Its channels, bindings and triggers are followed from the start, not from
            // the first action or edit: until then a channel reads 0 to what follows it.
            state.wake_values();
            *lock(&self.shared.key_scope) = Some(crate::projects::key_scope(opened.path()));
            *file = Some(opened);
        }
        self.scope_startup_keys();
        self.note_recent();
        Ok(self)
    }

    /// Takes in a change to the collection: marks the open project unsaved,
    /// or saved again when the collection matches its file, and writes the recovery
    /// file, if the host named a project and `rev` moved since the last look. Takes the
    /// file's lock, then the collection lock only to serialize, and writes with only the
    /// file's lock held, so writes happen one at a time and a late one never overwrites
    /// a newer collection.
    fn autosave(&self) {
        self.shared.autosave();
    }

    /// Whether the open project has changes its file doesn't hold: `false`
    /// without a project file. The desktop app asks before it quits with any.
    pub fn collection_unsaved(&self) -> bool {
        lock(&self.shared.collection_file)
            .as_ref()
            .is_some_and(CollectionFile::unsaved)
    }

    /// Writes the collection over the open project's file: `collection.save`.
    ///
    /// # Errors
    /// `unsupported` without a project file, `action_failed` when it can't be written.
    pub fn save_collection_file(&self) -> Result<(), ProtocolError> {
        self.shared.save_project()
    }

    /// Removes the open project's recovery file, so the next start doesn't restore its
    /// unsaved changes: for a quit the person chose not to save. The changes
    /// stay in the collection while the engine runs, and a later change writes the file
    /// again.
    pub fn discard_unsaved(&self) {
        if let Some(file) = lock(&self.shared.collection_file).as_mut() {
            file.discard_recovery();
        }
    }

    /// `collection.open`, `collection.new`, `collection.save_as` and `collection.info`,
    /// or `None` for any other call. They run with the collection file's lock
    /// held for the whole call, so no save lands between the switch's steps.
    fn collection_call(
        &self,
        client_id: &ClientId,
        request_id: &RequestId,
        call: &Call,
        previews: &SessionPreviews,
    ) -> Option<Result<CallResult, ProtocolError>> {
        Some(match call {
            Call::Action {
                action:
                    Action::CollectionOpen {
                        path,
                        discard_unsaved,
                    },
            } => self
                .collection_switch(
                    client_id,
                    request_id,
                    Some(path),
                    Switch::Open,
                    *discard_unsaved,
                    previews,
                )
                .map(|()| CallResult::action()),
            Call::Action {
                action:
                    Action::CollectionNew {
                        path,
                        discard_unsaved,
                    },
            } => self
                .collection_switch(
                    client_id,
                    request_id,
                    Some(path),
                    Switch::New,
                    *discard_unsaved,
                    previews,
                )
                .map(|()| CallResult::action()),
            Call::Action {
                action: Action::CollectionRevert,
            } => self
                .collection_switch(client_id, request_id, None, Switch::Revert, true, previews)
                .map(|()| CallResult::action()),
            Call::Action {
                action: Action::CollectionSave,
            } => self.shared.save_project().map(|()| CallResult::action()),
            Call::Action {
                action: Action::CollectionSaveAs { path },
            } => self
                .collection_save_as(client_id, request_id, path)
                .map(|()| CallResult::action()),
            Call::Query {
                query: Query::CollectionInfo,
            } => self.collection_info(),
            _ => return None,
        })
    }

    /// `collection.info`: the open file, whether it is unsaved, and the recent list.
    fn collection_info(&self) -> Result<CallResult, ProtocolError> {
        let (path, unsaved, recovered) = lock(&self.shared.collection_file)
            .as_ref()
            .map(|file| {
                (
                    crate::projects::path_text(&crate::projects::absolute(file.path())),
                    file.unsaved(),
                    file.recovered(),
                )
            })
            .ok_or_else(|| unsupported("collection.info"))?;
        let recent = lock(&self.shared.recent)
            .as_ref()
            .map(|recent| recent.list().to_vec())
            .unwrap_or_default();
        Ok(CallResult::Query {
            result: QueryResult::CollectionInfo {
                path,
                recent,
                unsaved,
                recovered,
            },
        })
    }

    /// `collection.open`, `collection.new` and `collection.revert`
    /// (`path` `None`: the open file again): loads the new collection, and
    /// writes the file of a new one, before anything stops, so a file that can't be
    /// read, loaded or written leaves the open project as it was. So does an open
    /// project with unsaved changes, unless `discard` drops them. Then every output that
    /// isn't stopped stops, and the collection is replaced. An open reads the file and
    /// never writes it; it restores the project's kept unsaved changes, unless it is the
    /// project already open. `collection.new` only ever makes a new file, and removes it
    /// again if the switch fails after that.
    fn collection_switch(
        &self,
        client_id: &ClientId,
        request_id: &RequestId,
        path: Option<&str>,
        switch: Switch,
        discard: bool,
        previews: &SessionPreviews,
    ) -> Result<(), ProtocolError> {
        let new = switch == Switch::New;
        let name = match switch {
            Switch::Open => "collection.open",
            Switch::New => "collection.new",
            Switch::Revert => "collection.revert",
        };
        let checked = path.map(crate::projects::checked_path).transpose()?;
        let mut file = lock(&self.shared.collection_file);
        let Some(current) = file.as_mut() else {
            return Err(unsupported(name));
        };
        let target = checked.unwrap_or_else(|| current.path().to_path_buf());
        let shown = path.map_or_else(|| crate::projects::path_text(&target), str::to_owned);
        if current.unsaved() && !discard {
            return Err(ProtocolError::ActionFailed {
                reason: format!(
                    "the open project {} has unsaved changes, so it stays open: save them \
                     with `collection.save`, or pass `discard_unsaved` to drop them",
                    current.path().display()
                ),
            });
        }
        let recovery = lock(&self.shared.recovery_folder).clone();
        let empty = Graph::new().with_kinds(lock(&self.shared.state).graph.kinds().cloned());
        let (mut opened, graph) = if new {
            if fs_exists(&target) {
                return Err(file_exists(&shown));
            }
            let graph = empty
                .with_sample_labels()
                .with_default_recording()
                .with_default_audio();
            // Written now so a path that can't be written fails before anything stops.
            // A new project never replaces a file.
            let opened = CollectionFile::create_new(target.clone(), &graph, recovery.as_deref())
                .map_err(|err| written_error(&err, &shown, &target))?;
            (opened, graph)
        } else {
            // The open project's own kept changes are the ones being dropped.
            let same =
                crate::projects::key_scope(&target) == crate::projects::key_scope(current.path());
            let restore = switch == Switch::Open && !same;
            CollectionFile::load(&target, empty, recovery.as_deref(), restore).map_err(|err| {
                ProtocolError::ActionFailed {
                    reason: err.to_string(),
                }
            })?
        };
        // Removed under the old project's scope, which names them.
        let stale: Vec<OutputId> = lock(&self.shared.state)
            .stale_keys
            .iter()
            .cloned()
            .collect();
        self.remove_stale_keys(stale);
        self.stop_every_output(client_id, request_id, previews);
        let mut wake = Vec::new();
        let swapped = {
            let mut state = lock(&self.shared.state);
            let running = state.outputs.running();
            if let Some(output_id) = running.first() {
                Err(ProtocolError::ActionFailed {
                    reason: format!(
                        "output `{output_id}` did not stop, so the project was not switched: \
                         stop it and try again"
                    ),
                })
            } else {
                state.replace_collection(client_id, request_id, graph, opened.folder(), &mut wake);
                *lock(&self.shared.key_scope) = Some(crate::projects::key_scope(&target));
                Ok((state.graph.rev(), state.graph.to_collection_json()))
            }
        };
        wake_all(wake);
        if swapped.is_ok() {
            self.prime_scenes();
        }
        let (rev, json) = match swapped {
            Ok(swapped) => swapped,
            Err(err) => {
                if new && let Err(removed) = std::fs::remove_file(opened.path()) {
                    tracing::warn!(path = %opened.path().display(), error = %removed, "a new project file was not removed");
                }
                return Err(err);
            }
        };
        // The switch moved only `rev`: the project is as unsaved as it opened.
        if let Err(err) = opened.changed(rev, &json) {
            tracing::error!(path = %opened.path().display(), error = %err, "the unsaved changes were not kept");
        }
        // The old project's unsaved changes were dropped, so nothing restores them.
        if switch != Switch::Revert {
            current.discard_recovery();
        }
        *current = opened;
        drop(file);
        // A revert loads the file again, as an open of it does, and says so: a cause an
        // older client can't parse would end its session.
        let cause = if new {
            CollectionCause::New
        } else {
            CollectionCause::Open
        };
        self.switched(client_id, request_id, &target, cause);
        Ok(())
    }

    /// Stops every output that isn't stopped, as an `output.stop` from this client
    /// would, with its events and audit entry. A stop that fails is logged; the switch
    /// then finds the output still running and refuses.
    fn stop_every_output(
        &self,
        client_id: &ClientId,
        request_id: &RequestId,
        previews: &SessionPreviews,
    ) {
        let running = lock(&self.shared.state).outputs.running();
        for output_id in running {
            let stop = Call::Action {
                action: Action::OutputStop {
                    output_id: output_id.clone(),
                },
            };
            if let Executed::Ready(result) = self.execute(client_id, request_id, stop, previews)
                && let Err(error) = *result
            {
                tracing::warn!(output_id = %output_id, %error, "output not stopped for a project switch");
            }
        }
    }

    /// `collection.save_as`. It only ever makes a new file.
    fn collection_save_as(
        &self,
        client_id: &ClientId,
        request_id: &RequestId,
        path: &str,
    ) -> Result<(), ProtocolError> {
        let target = crate::projects::checked_path(path)?;
        let mut file = lock(&self.shared.collection_file);
        let Some(current) = file.as_mut() else {
            return Err(unsupported("collection.save_as"));
        };
        if fs_exists(&target) {
            return Err(file_exists(path));
        }
        let scope = crate::projects::key_scope(&target);
        let copied = self.copy_keys(&scope)?;
        let from = crate::projects::absolute(current.folder().unwrap_or(Path::new(".")));
        let to = target
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let recovery = lock(&self.shared.recovery_folder).clone();
        let mut wake = Vec::new();
        let saved = {
            // The file is written under the collection lock, so no batch lands between
            // the copy written and the one kept: a save as is rare, and the real-time
            // threads never take this lock.
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            let mut json: serde_json::Value =
                serde_json::from_str(&state.graph.to_collection_json())
                    .expect("invariant: the collection serializes to JSON");
            let moved = crate::projects::move_collection_assets(&mut json, &from, &to);
            let graph = if moved == 0 {
                Ok(state.graph.clone())
            } else {
                let rev = state.graph.rev().next().unwrap_or(state.graph.rev());
                Graph::new()
                    .with_kinds(state.graph.kinds().cloned())
                    .with_collection_json(&json.to_string())
                    .map(|graph| graph.with_rev(rev))
                    .map_err(|err| ProtocolError::Internal {
                        reason: format!("the moved asset references did not load: {err}"),
                    })
            };
            graph.and_then(|graph| {
                let opened =
                    CollectionFile::create_new(target.clone(), &graph, recovery.as_deref())
                        .map_err(|err| written_error(&err, path, &target))?;
                state.rebase_collection(
                    client_id,
                    request_id,
                    graph,
                    moved > 0,
                    opened.folder(),
                    &mut wake,
                );
                *lock(&self.shared.key_scope) = Some(scope);
                Ok(opened)
            })
        };
        wake_all(wake);
        match saved {
            Ok(saved) => {
                // The new file holds the changes, and the old one keeps what it last saved.
                current.discard_recovery();
                *current = saved;
            }
            Err(err) => {
                // No file holds the copies, so they must not wait for one at that path.
                self.clear_keys(&copied);
                return Err(err);
            }
        }
        drop(file);
        self.switched(client_id, request_id, &target, CollectionCause::SaveAs);
        Ok(())
    }

    /// Moves the open collection file to `to`, for a host whose default project moves to
    /// another folder. It is a `collection.save_as` to `to`, made by the
    /// engine itself: nothing at `to` is replaced, `collection` asset references keep
    /// naming the same files, and each output's stream key is copied to the new path's
    /// scope. Then the old path's keys are removed and the old file is renamed to
    /// [`MOVED_SUFFIX`](crate::MOVED_SUFFIX) appended to its name, so no later start
    /// finds it again. A failure to remove an old key or to rename the old file is logged:
    /// the move has happened by then. Returns the renamed file, or `None` when it
    /// couldn't be renamed.
    ///
    /// # Errors
    /// What a `collection.save_as` to `to` answers: `unsupported` without a collection
    /// file, `already_exists` when anything is at `to`, `invalid_argument` for a path
    /// the rules refuse or that isn't UTF-8, and `action_failed` when the file can't be
    /// written or the keys can't be copied. The open file is then left as it was.
    pub fn move_collection_file(&self, to: &Path) -> Result<Option<PathBuf>, ProtocolError> {
        let Some(target) = to.to_str() else {
            return Err(ProtocolError::invalid_argument(
                "path",
                "the path must be UTF-8",
            ));
        };
        let from = lock(&self.shared.collection_file)
            .as_ref()
            .map(|file| file.path().to_path_buf());
        let old_scope = lock(&self.shared.key_scope).clone();
        let outputs: Vec<OutputId> = lock(&self.shared.state)
            .graph
            .state()
            .outputs()
            .map(|o| o.id().clone())
            .collect();
        let client_id = ClientId::new(crate::history::ENGINE_CLIENT);
        self.collection_save_as(&client_id, &RequestId::new("move"), target)?;
        let old_keys: Vec<String> = old_scope
            .map(|scope| {
                outputs
                    .iter()
                    .map(|id| crate::projects::key_name(Some(&scope), id))
                    .collect()
            })
            .unwrap_or_default();
        self.clear_keys(&old_keys);
        let Some(from) = from else {
            return Ok(None);
        };
        let mut moved = from.clone().into_os_string();
        moved.push(crate::MOVED_SUFFIX);
        let moved = PathBuf::from(moved);
        match std::fs::rename(&from, &moved) {
            Ok(()) => Ok(Some(moved)),
            Err(err) => {
                tracing::warn!(path = %from.display(), error = %err, "the moved collection file was not renamed");
                Ok(None)
            }
        }
    }

    /// Copies each output's stream key from the open collection's scope to `scope`, for
    /// a save as, and returns the names it wrote. Without a key store
    /// there is nothing to copy. A failure removes the copies made so far.
    fn copy_keys(&self, scope: &str) -> Result<Vec<String>, ProtocolError> {
        let Some(store) = self.key_store() else {
            return Ok(Vec::new());
        };
        let outputs: Vec<OutputId> = lock(&self.shared.state)
            .graph
            .state()
            .outputs()
            .map(|o| o.id().clone())
            .collect();
        let mut copied = Vec::new();
        for output_id in outputs {
            let name = crate::projects::key_name(Some(scope), &output_id);
            let result = store
                .get(&self.stream_key_name(&output_id))
                .and_then(|key| match key {
                    Some(key) => store.set(&name, &key).map(|()| true),
                    None => Ok(false),
                });
            match result {
                Ok(true) => copied.push(name),
                Ok(false) => {}
                Err(err) => {
                    self.clear_keys(&copied);
                    return Err(ProtocolError::ActionFailed {
                        reason: format!("the credential store did not copy the stream keys: {err}"),
                    });
                }
            }
        }
        Ok(copied)
    }

    /// Removes the stream keys stored under `names`, logging any the store keeps.
    fn clear_keys(&self, names: &[String]) {
        let Some(store) = self.key_store() else {
            return;
        };
        for name in names {
            if let Err(err) = store.clear(name) {
                tracing::warn!(key = %name, "a copied stream key was not removed: {err}");
            }
        }
    }

    /// After a switch or save as: the file goes first in the recent list, and every
    /// client gets `collection.file_changed`.
    fn switched(
        &self,
        client_id: &ClientId,
        request_id: &RequestId,
        target: &Path,
        cause: CollectionCause,
    ) {
        let path = crate::projects::path_text(&crate::projects::absolute(target));
        if let Some(recent) = lock(&self.shared.recent).as_mut() {
            recent.push(path.clone());
        }
        let mut wake = Vec::new();
        lock(&self.shared.state).subscribers.emit(
            &Event::CollectionFileChanged {
                path,
                cause,
                client_id: client_id.clone(),
                request_id: Some(request_id.clone()),
            },
            &mut wake,
        );
        wake_all(wake);
        tracing::info!(path = %target.display(), cause = ?cause, "collection file changed");
    }

    /// What an output in the collection is and where it sends, or `None` if the
    /// collection has no such output. A host reads its target here when it opens the
    /// publish target for `output.start`, and its key from the store it injected. A
    /// recording output (`OutputKind::Record`) needs no publish target: the engine
    /// opens its file itself. Nor does the virtual camera (`OutputKind::VirtualCam`),
    /// which publishes to the backends' [`VcamSink`](jstream_platform::VcamSink).
    ///
    /// While an `output.start` of this output is opening, it answers the kind the start
    /// saw when it checked the output's key, not the collection's current one (#343). A
    /// retarget that lands during the opener then can't pair the new server's URL with
    /// the old server's key: the opener connects to the server the start was checked
    /// for, and the next start sees the new target.
    pub fn output_kind(&self, output_id: &OutputId) -> Option<OutputKind> {
        if let Some(kind) = self.starting_kind(output_id) {
            return kind;
        }
        lock(&self.shared.state)
            .graph
            .state()
            .output(output_id)
            .map(|output| output.kind().clone())
    }

    /// The kind an `output.start` of this output saw when it checked the output's key,
    /// while that start is opening (#343); `None` when no start of it is pending. Takes
    /// the gate lock alone.
    fn starting_kind(&self, output_id: &OutputId) -> Option<Option<OutputKind>> {
        let host = self.media.as_ref()?;
        let gate = lock(&host.gate);
        gate.pending
            .as_ref()
            .filter(|pending| pending.output_id == *output_id)
            .map(|pending| pending.kind.clone())
    }

    /// Drives the PTZ cameras `setup` lists: a socket and a
    /// thread for each, which the `ptz.*` actions, `ptz.list` and the scenes' shots use.
    /// Replaces the cameras of an earlier call, whose threads stop; an empty setup stops
    /// them all. Without a call the engine drives no camera and opens no socket.
    ///
    /// # Errors
    /// When a camera's socket can't be opened or its thread can't start; the cameras
    /// running before are kept then.
    pub fn start_ptz(&self, setup: &crate::ptz::PtzSetup) -> std::io::Result<()> {
        let ptz = crate::ptz::Ptz::start(setup)?;
        lock(&self.shared.state).ptz = ptz;
        Ok(())
    }

    /// Opens the PTZ controller endpoints `setup` lists: a
    /// socket, a thread and a session for each, which turn a controller's VISCA into
    /// `scene.drive_camera` and `scene.aim_camera` for its target's camera. They run
    /// until the returned handle is dropped, which closes them and stops their drives.
    /// Without a call no controller socket is open.
    ///
    /// # Errors
    /// When an endpoint's socket can't be opened (its port in use, say) or its thread
    /// can't start; nothing is left listening then.
    pub fn start_ptz_controllers(
        &self,
        setup: &crate::ptz::controller::PtzControllerSetup,
    ) -> std::io::Result<crate::ptz::controller::PtzControllers> {
        crate::ptz::controller::start(self, setup)
    }

    /// Adds running controller endpoints to `profile.get`'s `ptz_controllers`, and
    /// forgets the ones that stopped.
    pub(crate) fn watch_ptz_controllers(
        &self,
        endpoints: &[Arc<crate::ptz::controller::EndpointStats>],
    ) {
        let mut watched = lock(&self.shared.ptz_controllers);
        watched.retain(|weak| weak.strong_count() > 0);
        watched.extend(endpoints.iter().map(Arc::downgrade));
    }

    /// `profile.get`'s `ptz_controllers`: the endpoints running, in the order they
    /// opened.
    fn ptz_controller_profile(&self) -> Vec<jstream_protocol::PtzControllerProfile> {
        lock(&self.shared.ptz_controllers)
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .map(|endpoint| endpoint.profile())
            .collect()
    }

    /// Injects platform backends. `output.start` then runs the media pipeline
    /// instead of the placeholder state machine. Configure this before
    /// [`connect`](Self::connect); clones made earlier do not see it.
    ///
    /// A start still needs a publish target ([`with_publish`](Self::with_publish))
    /// or an opener ([`with_publish_opener`](Self::with_publish_opener)). Without
    /// either it fails with `action_failed` and changes no output state. A recording
    /// output needs neither: its start records to the file the collection names. Nor
    /// does a virtual-camera output: its start publishes the program, video only, to
    /// `backends.vcam` at the canvas size. The engine keeps that sink for its whole
    /// life, starting it on each such start and stopping it on the stop.
    #[must_use]
    pub fn with_backends(mut self, mut backends: Backends) -> Self {
        // Animated sources run on the platform's media clock from here on, and media
        // files play through the platform's decoders.
        {
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            state.live.set_clock(Arc::clone(&backends.clock));
            // MIDI is stamped on the media clock, and the sources draw against it.
            // The engine's own clock, which a client may hold, over the
            // platform's.
            let clock = Arc::clone(state.live.clock()) as Arc<dyn jstream_platform::MediaClock>;
            if let Some(midi) = state.live.midi() {
                midi.set_clock(clock);
            }
            state
                .live
                .set_media(Arc::clone(&backends.media), state.graph.state());
            state.forget = ForgetSources::spawn(Arc::clone(&backends.capture));
        }
        // Device cameras decode what they're sent with the platform's decoder for
        // received video.
        self.shared.cameras.set_codecs(Arc::clone(&backends.codecs));
        // A webcam or capture card opens once, shared by the program stage's capture of
        // it and the preview's.
        backends.video_devices = Arc::new(SharedVideoDevices::new(backends.video_devices));
        {
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            let drawn = state.shown.as_ref().unwrap_or(&state.graph);
            state
                .camera_controls
                .set_devices(Arc::clone(&backends.video_devices), drawn.state());
        }
        // One GPU context for the whole engine: every stage, the preview
        // and snapshots open on it, and the browser engine paints on it.
        self.shared.gpu.set_interop(backends.gpu);
        backends.gpu = Arc::clone(&self.shared.gpu) as Arc<dyn jstream_platform::GpuInterop>;
        // The collection the engine was made with is compiled now, off this thread.
        self.prime_scenes();
        // A context that replaces a lost one goes to the browser engine, whichever
        // holder saw the loss.
        {
            let shared = Arc::downgrade(&self.shared);
            self.shared.gpu.on_replaced(Arc::new(move |context| {
                if let Some(shared) = shared.upgrade() {
                    set_gpu(&shared, Some(context));
                }
            }));
        }
        let host = self.host();
        // The preview draws the program on the program stage, which it opens when no
        // output has, and captures what scenes and drafts show itself. The
        // opener holds the engine weakly: the hub belongs to it.
        let stage: crate::preview::StageOpener = {
            let shared = Arc::downgrade(&self.shared);
            let media = Arc::downgrade(&host);
            let drops = Arc::downgrade(&self.drops);
            Arc::new(move || {
                let (Some(shared), Some(media), Some(drops)) =
                    (shared.upgrade(), media.upgrade(), drops.upgrade())
                else {
                    return Ok(None);
                };
                Engine {
                    shared,
                    media: Some(media),
                    drops,
                }
                .preview_stage()
            })
        };
        let capture = PreviewCapture {
            capture: Arc::clone(&backends.capture),
            devices: Arc::clone(&backends.video_devices),
            codecs: Arc::clone(&backends.codecs),
            clock: backends.clock.timebase(),
            stage: Some(stage),
            gpu: Arc::clone(&self.shared.gpu),
            cameras: Arc::clone(&self.shared.cameras),
        };
        // Snapshots capture what they show the same way as the preview, on their own
        // thread (#1184). The stage opener is the preview's alone.
        self.shared.snapshots.set_capture(PreviewCapture {
            stage: None,
            ..capture.clone()
        });
        self.shared.previews.set_capture(capture);
        let vcam = backends.vcam.take();
        host.has_vcam.store(vcam.is_some(), Ordering::Release);
        *lock(&host.vcam) = vcam;
        *lock(&host.backends) = Some(backends);
        self
    }

    /// Turns on receiving from JTunnel senders: binds the receive
    /// socket and starts the thread that subscribes to each sender `setup` accepts, so
    /// `network_audio` sources naming one record its audio. Off, the default, no socket
    /// is open; starting again replaces the receiver. Requires
    /// [`with_backends`](Self::with_backends) first, for the media clock arrivals are
    /// stamped with. Returns the address it receives on.
    ///
    /// # Errors
    /// No backends yet, or the socket could not be bound or the thread started.
    pub fn start_jtunnel(&self, setup: &JtunnelSetup) -> std::io::Result<std::net::SocketAddr> {
        let clock = self
            .media
            .as_ref()
            .and_then(|host| lock(&host.backends).as_ref().map(|b| Arc::clone(&b.clock)))
            .ok_or_else(|| std::io::Error::other("JTunnel needs the platform's backends first"))?;
        let (wanted, midi) = {
            let state = lock(&self.shared.state);
            (state.audio.wanted(), state.live.midi())
        };
        // One waiting message stands for any number of changes (`Receiver::start`).
        let (changed, heard) = std::sync::mpsc::sync_channel(1);
        let receiver = Arc::new(crate::jtunnel::Receiver::start_raised(
            setup,
            clock,
            midi.clone(),
            self.shared.data.clone(),
            Some(changed),
            self.thread_priority(),
        )?);
        spawn_jtunnel_events(Arc::downgrade(&self.shared), heard);
        // Only a sender with "Use this sender's MIDI" on runs action bindings;
        // every sender's MIDI is drawn.
        if let Some(midi) = &midi {
            midi.set_bindable(
                setup
                    .accepted
                    .iter()
                    .filter(|sender| sender.uses_midi())
                    .map(|sender| sender.name().to_owned()),
            );
        }
        let local = receiver.local_addr();
        wanted.set_jtunnel(Some(receiver));
        // What the collection names its senders' params, given to the new
        // receiver whatever the last one was told.
        {
            let mut state = lock(&self.shared.state);
            state.jtunnel_names = crate::jtunnel::names::ParamNames::new();
            state.name_jtunnel_params();
        }
        self.jtunnel_turned();
        if let Some(midi) = midi
            && !self.shared.tempo.swap(true, Ordering::Relaxed)
            && !spawn_tempo(Arc::downgrade(&self.shared), midi)
        {
            // The next start tries again.
            self.shared.tempo.store(false, Ordering::Relaxed);
        }
        Ok(local)
    }

    /// Turns receiving from JTunnel senders off: the receiver is let go, so its socket
    /// closes and its thread stops once no `network_audio` source still holds it, and
    /// `jtunnel.senders` reports it off. Succeeds when it is already off. With
    /// [`start_jtunnel`](Self::start_jtunnel), a host applies a changed setting at once,
    /// with no restart.
    pub fn stop_jtunnel(&self) {
        let wanted = lock(&self.shared.state).audio.wanted();
        if wanted.jtunnel_receiver().is_none() {
            return;
        }
        wanted.set_jtunnel(None);
        if let Some(midi) = lock(&self.shared.state).live.midi() {
            midi.set_bindable(Vec::new());
        }
        self.jtunnel_turned();
    }

    /// Tells clients `jtunnel.senders` changed because receiving turned on, off or
    /// started again, so a settings page reads it again.
    fn jtunnel_turned(&self) {
        let mut wake = Vec::new();
        lock(&self.shared.state)
            .subscribers
            .emit(&Event::JtunnelSendersChanged {}, &mut wake);
        wake_all(wake);
    }

    /// What the JTunnel receiver has dropped and played, while it is on.
    #[must_use]
    pub fn jtunnel_stats(&self) -> Option<crate::jtunnel::JtunnelStats> {
        let wanted = lock(&self.shared.state).audio.wanted();
        wanted.jtunnel_receiver().map(|receiver| receiver.stats())
    }

    /// `cast.devices`: the Cast devices the latest scan found, starting one when due;
    /// `cast.devices_changed` goes out when it ends.
    fn cast_devices(&self) -> QueryResult {
        let shared = Arc::downgrade(&self.shared);
        self.shared.casting.devices(move || {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let mut wake = Vec::new();
            lock(&shared.state)
                .subscribers
                .emit(&Event::CastDevicesChanged {}, &mut wake);
            wake_all(wake);
        })
    }

    /// Test support, not a product option: Cast discovery asks `to` instead of the mDNS
    /// group, for a fake device that answers on loopback where the system's multicast
    /// is not open to the test (macOS's Local Network privacy). A cast it finds opens
    /// as one found on the network does.
    #[doc(hidden)]
    pub fn discover_cast_at(&self, to: std::net::SocketAddrV4) {
        self.shared.casting.discover_at(to);
    }

    /// Test support, not a product option: a cast checks its device's certificate
    /// against `roots` (DER) instead of Google's Cast roots, for a fake device that
    /// signs with a test chain. Nothing in the protocol reaches it.
    #[doc(hidden)]
    pub fn trust_cast_roots(&self, roots: Vec<Vec<u8>>) {
        self.shared.casting.trust_roots(roots);
    }

    /// Replaces the Cast scan and opener with fakes.
    #[cfg(test)]
    pub(crate) fn replace_casting(&self, scan: crate::cast::ScanFn, open: crate::cast::OpenFn) {
        self.shared.casting.replace(scan, open);
    }

    /// `jtunnel.senders`: the senders heard on the LAN, while the receiver is on.
    fn jtunnel_senders(&self) -> QueryResult {
        let wanted = lock(&self.shared.state).audio.wanted();
        match wanted.jtunnel_receiver() {
            Some(receiver) => QueryResult::JtunnelSenders {
                on: true,
                senders: receiver.heard(),
            },
            None => QueryResult::JtunnelSenders {
                on: false,
                senders: Vec::new(),
            },
        }
    }

    /// `data.list` and `data.get`, from the live data; `None` for
    /// any other query.
    fn data_query(&self, query: &Query) -> Option<QueryResult> {
        match query {
            Query::DataList => Some(QueryResult::DataList {
                inputs: self
                    .shared
                    .data
                    .list()
                    .into_iter()
                    .map(|(input, remote_keys)| jstream_protocol::DataInputInfo {
                        input,
                        remote_keys,
                    })
                    .collect(),
            }),
            Query::ChannelValues => Some(QueryResult::ChannelValues {
                channels: lock(&self.shared.state).channels.values(),
            }),
            Query::MidiLastNotes => Some(QueryResult::MidiLastNotes {
                notes: lock(&self.shared.state)
                    .live
                    .midi()
                    .map(|midi| midi.last_notes())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(input, (count, note))| jstream_protocol::MidiNoteInfo {
                        input,
                        channel: note.channel + 1,
                        note: note.key,
                        velocity: note.velocity,
                        count,
                    })
                    .collect(),
            }),
            Query::MidiLastControls => Some(QueryResult::MidiLastControls {
                controls: lock(&self.shared.state)
                    .live
                    .midi()
                    .map(|midi| midi.last_controls())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(input, (count, channel, controller, value))| {
                        jstream_protocol::MidiControlInfo {
                            input,
                            channel: channel + 1,
                            controller,
                            value,
                            count,
                        }
                    })
                    .collect(),
            }),
            Query::DataGet { input, key } => Some(QueryResult::DataGet {
                remote_value: self
                    .shared
                    .data
                    .get(input, key)
                    .map(|value| (*value).clone()),
            }),
            _ => None,
        }
    }

    /// The live data JTunnel senders' state fills, which a watch
    /// reads without a lock.
    #[must_use]
    pub fn live_data(&self) -> &jstream_sources::LiveData {
        &self.shared.data
    }

    /// `profile.get`'s `network`: the JTunnel receiver's senders, while it is on.
    fn jtunnel_profile(&self) -> Option<jstream_protocol::NetworkProfile> {
        let wanted = lock(&self.shared.state).audio.wanted();
        wanted.jtunnel_receiver().map(|receiver| receiver.profile())
    }

    /// Gives `browser` sources and their `youtube_chat` preset the browser engine they
    /// open their pages in. Without one, such a source shows nothing and logs
    /// that no backend is set; giving one builds the ones already there again.
    /// The engine hands the backend its GPU context (`use_device`), the one every stage,
    /// the preview and snapshots draw on, so call this after
    /// [`with_backends`](Self::with_backends). Pages paint on it from their first frame
    /// and move only when a lost context is replaced.
    #[must_use]
    pub fn with_browser(self, browser: Arc<dyn jstream_sources::BrowserBackend>) -> Self {
        // Opened before the collection lock: opening a device can take a while.
        let context = self.shared.gpu.context();
        {
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            state.live.set_browser(browser, context.as_ref());
            state.live.sync(state.graph.state());
        }
        self
    }

    /// Stores the destination `output.start` publishes into. The start consumes it.
    /// A failed launch drops it, so the host sets another before retrying. Requires
    /// [`with_backends`](Self::with_backends) first; otherwise the target is not kept.
    #[must_use]
    pub fn with_publish(self, publish: Box<dyn LivePublish>) -> Self {
        if let Some(host) = &self.media {
            *lock(&host.publish) = Some(publish);
        }
        self
    }

    /// Stores how `output.start` opens its publish target when no one-shot target
    /// ([`with_publish`](Self::with_publish)) is waiting: every start calls `open`
    /// once, after `starting` and outside the engine's locks (except for a recording
    /// output, which never calls it), so a host that is live
    /// (with [`connect_rtmp`](crate::connect_rtmp)) connects on each start and can
    /// start again after a stop or a failure. An `open` error fails that start with
    /// `action_failed`. Requires [`with_backends`](Self::with_backends) first;
    /// otherwise it is not kept.
    #[must_use]
    pub fn with_publish_opener(self, open: OpenPublish) -> Self {
        if let Some(host) = &self.media {
            *lock(&host.open_publish) = Some(open);
        }
        self
    }

    /// Encoder and subscriber counters for the running output with the lowest ID, if
    /// one is up. [`output_stats_of`](Self::output_stats_of) names the output.
    pub fn output_stats(&self) -> Option<OutputStats> {
        let host = self.media.as_ref()?;
        lock(&host.gate).running.values().next().map(Running::stats)
    }

    /// Whether the program stage runs, for tests of what holds it.
    #[cfg(test)]
    pub(crate) fn stage_running(&self) -> bool {
        self.media
            .as_ref()
            .is_some_and(|host| lock(&host.gate).program().is_some())
    }

    /// How many encoder sessions the stage's preview streams hold between them, for
    /// tests of what they share.
    #[cfg(test)]
    pub(crate) fn preview_encodes_open(&self) -> usize {
        self.media.as_ref().map_or(0, |host| {
            lock(&host.gate)
                .program()
                .map_or(0, |program| program.preview_encodes().open())
        })
    }

    /// Each encoder session the stage's preview streams hold, by identity, and the scene
    /// it shows, for tests of `preview.show`.
    #[cfg(test)]
    pub(crate) fn preview_encodes_shown(&self) -> Vec<(u64, Option<SceneId>)> {
        self.media.as_ref().map_or_else(Vec::new, |host| {
            lock(&host.gate)
                .program()
                .map_or_else(Vec::new, |program| program.preview_encodes().shown())
        })
    }

    /// A hold on the program stage's open preview sessions, for tests (#1807).
    #[cfg(test)]
    pub(crate) fn hold_preview_encodes(&self) -> Option<crate::preview::HeldEncodes> {
        let host = self.media.as_ref()?;
        let gate = lock(&host.gate);
        Some(gate.program()?.preview_encodes().hold())
    }

    /// Encoder and subscriber counters for `output_id`, if it is running.
    pub fn output_stats_of(&self, output_id: &OutputId) -> Option<OutputStats> {
        let host = self.media.as_ref()?;
        lock(&host.gate).running.get(output_id).map(Running::stats)
    }

    /// Registers `source` as a contributor to `stats.tick`.
    ///
    /// The returned id removes it. Removing latches the source's last total, so a
    /// finished stage does not make the running total fall. `source`'s
    /// [`drops`](DropSource::drops) runs on the control thread and must not call back
    /// into this engine.
    pub fn add_drop_source(&self, source: impl DropSource + 'static) -> DropSourceId {
        drops::lock_ledger(&self.drops).add(source)
    }

    /// Stops reading `id`, keeping the total it last reported. An unknown id does nothing.
    pub fn remove_drop_source(&self, id: DropSourceId) {
        drops::lock_ledger(&self.drops).remove(id);
    }

    /// Sums every drop source and emits one `stats.tick` to every subscriber, and brings
    /// `source.sizes` up to date (a `source.size_changed` for each source whose state
    /// changed since the last plan, such as a page that didn't load).
    ///
    /// Totals are running sums since the engine started. `seq` starts at 1. The
    /// running pipeline calls this about once a second from its own sampler thread,
    /// which only takes the drop ledger and then the collection lock. A test or a
    /// host can call it too. An idle engine emits nothing on its own. Safe to call
    /// with no sources: the tick then carries zeros.
    pub fn emit_stats_tick(&self) {
        emit_sampled(&self.shared, &self.drops);
    }

    /// Reads the process's CPU time from `cpu` for each `stats.tick`'s load from now
    /// on (protocol 0.48). Without one a tick's `cpu_ms` is left out. The engine's
    /// stats threads call it about once a second, outside the collection lock.
    pub fn set_process_cpu(&self, cpu: Arc<dyn ProcessCpu>) {
        self.shared.load.set_cpu(cpu);
    }

    /// Reads how busy the process keeps the GPU from `gpu` for each `stats.tick`'s load
    /// from now on (protocol 0.216). Without one a tick's `gpu_permille` is left out.
    /// The engine's stats threads call it about once a second, outside the collection
    /// lock, and each reading covers the time since the one before.
    pub fn set_process_gpu(&self, gpu: Arc<dyn ProcessGpu>) {
        self.shared.load.set_gpu(gpu);
    }

    /// Reads each of the process's threads' CPU time from `threads` for `profile.get`
    /// from now on (protocol 0.73). Without one the profile's `threads` is
    /// empty. Read outside the collection lock, at most about once a second.
    pub fn set_thread_cpu(&self, threads: Arc<dyn ThreadCpu>) {
        self.shared.profile.set_threads(threads);
    }

    /// Raises the render and mixer threads with `priority` (on Windows their MMCSS
    /// tasks) on each program stage started from now on. Without one they
    /// run at the OS's normal priority.
    pub fn set_thread_priority(&self, priority: Arc<dyn ThreadPriority>) {
        *lock(&self.shared.priority) = Some(priority);
    }

    /// What raises the real-time threads, if the host set one.
    pub(crate) fn thread_priority(&self) -> Option<Arc<dyn ThreadPriority>> {
        lock(&self.shared.priority).clone()
    }

    /// The engine's profiler, which the drawing threads' meters publish to.
    pub(crate) fn profiler(&self) -> &Profiler {
        &self.shared.profile
    }

    /// Starts the engine's stats heartbeat: a `jstream-stats-idle` thread that emits a
    /// `stats.tick` about once a second while no output runs, so a client sees the
    /// engine's load while it is idle too (protocol 0.48). While the program stage runs,
    /// its own sampler emits the ticks and the heartbeat stays quiet. A host calls it
    /// once; later calls do nothing. The thread holds the engine weakly and ends once
    /// the last engine handle is gone.
    pub fn start_stats_heartbeat(&self) {
        if !self.shared.load.claim_heartbeat() {
            return;
        }
        let shared = Arc::downgrade(&self.shared);
        let ledger = Arc::downgrade(&self.drops);
        if let Err(err) = thread::Builder::new()
            .name("jstream-stats-idle".into())
            .spawn(move || stats_heartbeat(&shared, &ledger))
        {
            tracing::error!(error = %err, "stats heartbeat did not start");
        }
    }

    /// Meters `output_id`'s run, which began at `started`, in each `stats.tick` until
    /// the returned guard drops (protocol 0.57).
    pub(crate) fn add_output_meter(
        &self,
        output_id: OutputId,
        started: Instant,
        read: ReadSample,
    ) -> MeterGuard {
        let id = lock(&self.shared.output_meters).add(output_id, started, read);
        MeterGuard::new(Arc::clone(&self.shared.output_meters), id)
    }

    /// The ledger the pipeline's [`DropGuard`](crate::drops::DropGuard) removes from.
    pub(crate) fn drop_ledger(&self) -> Arc<Mutex<DropLedger>> {
        Arc::clone(&self.drops)
    }

    /// The scopes the mixer thread feeds: the program mix's, and one per bus a source
    /// draws.
    pub(crate) fn audio_scopes(&self) -> Arc<AudioScopes> {
        Arc::clone(&self.shared.audio_scopes)
    }

    /// The MIDI inputs the engine reads, which a test pushes messages to as an input
    /// thread would.
    #[cfg(test)]
    pub(crate) fn midi_inputs(&self) -> Arc<jstream_sources::MidiInputs> {
        lock(&self.shared.state)
            .live
            .midi()
            .expect("the engine has MIDI inputs")
    }

    /// The scope the program mix's audio goes to.
    #[cfg(test)]
    pub(crate) fn audio_scope(&self) -> Arc<jstream_sources::AudioScope> {
        Arc::clone(self.shared.audio_scopes.program())
    }

    /// The body of the program stage's `jstream-capture-sizes` thread: records each
    /// capture's size as the render thread reports it, and announces the sources whose
    /// size it changes. When the render thread lets go of its captures,
    /// every capture's size is forgotten. It holds the shared collection, not the
    /// [`MediaHost`], like the ticker.
    pub(crate) fn capture_sizes_watch(
        &self,
        changes: Receiver<SizeChange>,
    ) -> impl FnOnce() + Send + 'static {
        let shared = Arc::clone(&self.shared);
        move || {
            for change in changes {
                shared.capture_sizes(|sizes| match change.size {
                    Some(size) => {
                        sizes.insert(change.key, size);
                    }
                    None => {
                        sizes.remove(&change.key);
                    }
                });
            }
            shared.capture_sizes(BTreeMap::clear);
        }
    }

    /// A thread that emits `stats.tick` about once a second until `stop` is set.
    ///
    /// It holds the shared collection and the drop ledger, not the [`MediaHost`], so
    /// dropping the last engine can still stop the pipeline and then join this thread.
    pub(crate) fn spawn_stats_ticker(&self, stop: Arc<AtomicBool>) -> Option<JoinHandle<()>> {
        let shared = Arc::clone(&self.shared);
        let ledger = Arc::clone(&self.drops);
        match thread::Builder::new()
            .name("jstream-stats".into())
            .spawn(move || {
                stats_ticker(shared, ledger, stop);
            }) {
            Ok(handle) => Some(handle),
            Err(err) => {
                tracing::error!(error = %err, "stats ticker did not start");
                None
            }
        }
    }

    /// Routes the collection's audio into the program's mixer, until the returned
    /// closure is called, when the program stops. The closure holds the collection, not
    /// the [`MediaHost`], like the ticker.
    pub(crate) fn attach_mixer(&self, mixer: MixerHandles) -> Box<dyn FnOnce() + Send> {
        let generation = {
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            let inputs = state.audio.inputs();
            let generation =
                state
                    .routing
                    .attach(mixer, state.graph.state(), state.studio.program(), &inputs);
            drop(inputs);
            // A page given a bus reads its levels from now on.
            state.feed_pages();
            generation
        };
        let shared = Arc::clone(&self.shared);
        Box::new(move || {
            let mut state = lock(&shared.state);
            state.routing.detach(generation);
            // ...and `null` once the mixer has gone.
            state.feed_pages();
        })
    }

    /// Adds an output tap for `output_id` to the program's mixer, running the output's
    /// audio chain, and returns its id and the closure that removes it once the output
    /// has stopped. The closure holds the collection, not the [`MediaHost`].
    ///
    /// # Errors
    /// When no program mixer runs, or the mixer refuses the tap.
    pub(crate) fn add_output_tap(
        &self,
        output_id: &OutputId,
    ) -> Result<(OutputTapId, Release), String> {
        let tap = {
            let mut state = lock(&self.shared.state);
            let state = &mut *state;
            state
                .routing
                .add_output_tap(output_id, state.graph.state())?
        };
        let id = tap.id();
        let shared = Arc::clone(&self.shared);
        let output_id = output_id.clone();
        Ok((
            id,
            Box::new(move || {
                lock(&shared.state)
                    .routing
                    .remove_output_tap(&output_id, id);
            }),
        ))
    }

    /// Adds kinds the built-in registry doesn't have: the parity fixture's `mic`, an
    /// audio kind with no parameters.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_extra_kinds(self, kinds: Vec<jstream_protocol::KindDescriptor>) -> Self {
        {
            let mut state = lock(&self.shared.state);
            let graph = std::mem::take(&mut state.graph);
            state.graph = graph.with_kinds(kinds);
        }
        self
    }

    /// Emits one `meters.tick` now, if the program mixer runs. The stats ticker calls
    /// this about ten times a second.
    #[cfg(test)]
    pub(crate) fn emit_meters_tick(&self) {
        let mut wake = Vec::new();
        lock(&self.shared.state).emit_meters(&mut wake);
        wake_all(wake);
    }

    /// Lists `input` as audio source `source_id`'s mixer input, as the program stage
    /// does when it opens one, and routes it as the collection says.
    #[cfg(test)]
    pub(crate) fn set_audio_input(&self, source_id: SourceId, input: jstream_audio::InputControl) {
        let mut state = lock(&self.shared.state);
        state.audio.insert_input(source_id, input);
        state.route_audio();
    }

    /// Lets live sources that paint on the GPU (`browser`) paint on `context`, the
    /// program stage's platform GPU context, and re-plans the program mix. That is the
    /// engine's own context, which they already paint on, so nothing moves.
    /// The returned call hands them the engine's context as it is then: the same one
    /// when the stage stops, a new one when the stage left a lost context, or none. The
    /// stage makes it before it stops.
    pub(crate) fn use_gpu(&self, context: &GpuContext) -> Box<dyn FnOnce() + Send + Sync> {
        set_gpu(&self.shared, Some(context));
        let shared = Arc::clone(&self.shared);
        Box::new(move || {
            // Opened before the collection lock, which `set_gpu` takes.
            let context = shared.gpu.context();
            set_gpu(&shared, context.as_ref());
        })
    }

    /// Emits one `stats.tick` when called: the pipeline's final tick after it stops.
    /// Holds the collection and the ledger, not the [`MediaHost`], like the ticker.
    pub(crate) fn stats_emitter(&self) -> Box<dyn FnOnce() + Send> {
        let shared = Arc::clone(&self.shared);
        let ledger = Arc::clone(&self.drops);
        Box::new(move || emit_sampled(&shared, &ledger))
    }

    /// Whether a frame is stored for `source_id`.
    #[cfg(test)]
    pub(crate) fn has_source_frame(&self, source_id: &SourceId) -> bool {
        lock(&self.shared.state).frames.contains_key(source_id)
    }

    /// Raises how long `output.start` waits for the compositor to open. The GPU tests
    /// use it: lavapipe on a loaded CI runner can take longer than the 10 s default.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_open_timeout(self, timeout: std::time::Duration) -> Self {
        if let Some(host) = &self.media {
            *lock(&host.open_timeout) = timeout;
        }
        self
    }

    /// Replaces how the render thread composites. Tests use it to run the pipeline
    /// without a wgpu adapter. Requires [`with_backends`](Self::with_backends) first.
    #[must_use]
    pub(crate) fn with_draw(self, open: crate::runtime::OpenDraw) -> Self {
        if let Some(host) = &self.media {
            *lock(&host.draw) = open;
        }
        self
    }

    /// Test support, not a product option: the render thread composites on the CPU
    /// instead of opening the wgpu compositor, so the pipeline runs on a machine with
    /// no adapter. It copies the captured frame, or draws black, which is what this
    /// cut's one-item composite produces. Engine scenario tests
    /// (`crates/jstream-core/tests/scenarios.rs`) use it with the platform fakes.
    /// Requires [`with_backends`](Self::with_backends) first; otherwise it does nothing.
    #[doc(hidden)]
    #[must_use]
    pub fn with_cpu_compositor(self) -> Self {
        self.shared.previews.set_draw(crate::preview::cpu_draw());
        self.with_draw(crate::runtime::cpu_draw())
    }

    /// Keeps every preview stream on the preview thread's own compositor, for tests of
    /// that path: the program stage draws none. Call after
    /// [`with_backends`](Self::with_backends).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn without_preview_stage(self) -> Self {
        self.shared.previews.clear_stage();
        self
    }

    /// Asks every preview stream for a keyframe, as a channel that lost a frame does.
    #[cfg(test)]
    pub(crate) fn ask_preview_keyframes(&self) {
        self.shared.previews.ask_keyframes();
    }

    /// Replaces how the preview thread draws, for tests that watch what it is given.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_preview_draw(self, draw: crate::preview::OpenPreviewDraw) -> Self {
        self.shared.previews.set_draw(draw);
        self
    }

    /// How many handles on this engine there are, this one included: every clone and
    /// every open session holds one. The engine stops when the last one goes, so a host
    /// shutting down logs this to say whether its own drop will stop it (#1564).
    #[must_use]
    pub fn handles(&self) -> usize {
        Arc::strong_count(&self.shared)
    }

    /// Opens a new client session. It must send `hello` before any call.
    pub fn connect(&self) -> InProcessControl {
        InProcessControl::new(self.clone())
    }

    /// A handle to this engine that doesn't keep it alive.
    #[cfg(feature = "wasm-plugins")]
    pub(crate) fn downgrade(&self) -> WeakEngine {
        WeakEngine {
            shared: Arc::downgrade(&self.shared),
            media: self.media.as_ref().map(Arc::downgrade),
            drops: Arc::downgrade(&self.drops),
        }
    }

    /// Sends `event` to every subscriber, outside any call.
    #[cfg(feature = "wasm-plugins")]
    pub(crate) fn emit(&self, event: &Event) {
        let mut wake = Vec::new();
        lock(&self.shared.state).subscribers.emit(event, &mut wake);
        wake_all(wake);
    }

    /// The installed WASM automation plugins.
    #[cfg(feature = "wasm-plugins")]
    pub(crate) fn automation(&self) -> &crate::plugins::automation::Registry {
        &self.shared.automation
    }

    /// The current state revision.
    pub fn rev(&self) -> Rev {
        lock(&self.shared.state).graph.rev()
    }

    /// Whether a gesture's live source settings are drawn from a copy of the collection,
    /// for tests. A placed keyframe alone does not make one.
    #[cfg(test)]
    pub(crate) fn has_settings_copy(&self) -> bool {
        lock(&self.shared.state).shown.is_some()
    }

    /// The master bus's fader as the engine hears it: the collection's, or a value
    /// binding's.
    #[cfg(test)]
    pub(crate) fn drawn_master_gain(&self) -> f32 {
        let state = lock(&self.shared.state);
        let graph = state.shown.as_ref().unwrap_or(&state.graph);
        graph
            .state()
            .bus(&jstream_protocol::BusId::master())
            .map_or(f32::NAN, |bus| bus.gain_db().get())
    }

    /// A source's setting as the engine draws it, with open gestures' live values
    /// applied.
    #[cfg(test)]
    pub(crate) fn drawn_setting(&self, source_id: &str, param: &str) -> Option<serde_json::Value> {
        let state = lock(&self.shared.state);
        let graph = state.shown.as_ref().unwrap_or(&state.graph);
        graph
            .state()
            .source(&jstream_protocol::SourceId::new(source_id))?
            .settings()
            .get(param)
            .cloned()
    }

    /// `read` of the collection as the engine draws and hears it, with open gestures'
    /// drawn values applied.
    #[cfg(test)]
    pub(crate) fn drawn<R>(&self, read: impl FnOnce(&jstream_graph::State) -> R) -> R {
        let state = lock(&self.shared.state);
        let graph = state.shown.as_ref().unwrap_or(&state.graph);
        read(graph.state())
    }

    /// Sets how many undo steps each client keeps (100 by default). The oldest steps
    /// are dropped first, and 0 keeps none.
    #[must_use]
    pub fn with_history_limit(self, limit: usize) -> Self {
        lock(&self.shared.state).history.set_limit(limit);
        self
    }

    /// Drops `client_id`'s undo and redo history and expires its open gestures: its
    /// session ended. Each gesture's parameters show their collection values
    /// again, `live.ended` (`expired`) goes out after any values not sent yet, and each
    /// gets an audit entry. A PTZ camera or a scene camera's live aim its drive left moving
    /// stops. What `plugin.list` showed it is forgotten too.
    pub(crate) fn forget_client(&self, client_id: &ClientId) {
        self.shared.profile.end_views(client_id);
        let mut wake = Vec::new();
        let (ended, rev, client_name) = {
            let mut state = lock(&self.shared.state);
            state.history.forget(client_id);
            // A camera its drive left moving stops.
            state.ptz.forget_client(client_id);
            // So does a scene camera's live aim.
            state.forget_aims(client_id);
            // A pilot it drove stops where it is.
            state.forget_pilots(client_id, &mut wake);
            for gesture_id in state.gestures.of_client(client_id) {
                state.end_gesture(
                    client_id,
                    &gesture_id,
                    LiveOutcome::Expired,
                    None,
                    &mut wake,
                );
            }
            let name = state
                .client_names
                .get(client_id)
                .cloned()
                .unwrap_or_default();
            (std::mem::take(&mut state.ended), state.graph.rev(), name)
        };
        wake_all(wake);
        self.audit_gestures(ended, rev, &client_name);
        #[cfg(feature = "wasm-plugins")]
        crate::plugins::automation::forget(self, client_id);
    }

    /// Records one audit entry for each gesture in `ended`, which ended at `rev`
    /// cancelled or expired: a committed gesture's entry is its batch's.
    fn audit_gestures(&self, ended: Vec<(Option<RequestId>, Ended)>, rev: Rev, client_name: &str) {
        if ended.is_empty() {
            return;
        }
        for (request_id, ended) in ended {
            self.record(audit::gesture_entry(
                ended,
                client_name.to_owned(),
                request_id,
                rev,
            ));
        }
    }

    /// Records `entry`: it joins the activity log, then goes to the host's audit sink,
    /// if any, with no lock held.
    fn record(&self, entry: AuditEntry) {
        lock(&self.shared.state).activity.push(&entry);
        if let Some(sink) = self.shared.audit.sink() {
            sink.record(entry);
        }
    }

    /// How many steps `client_id` can undo and redo.
    #[cfg(test)]
    pub(crate) fn history_depths(&self, client_id: &ClientId) -> (u32, u32) {
        lock(&self.shared.state).history.depths(client_id)
    }

    /// Assigns the next client ID, records `client_name` for it (the name the audit log
    /// shows), and returns the ID with the current `rev`.
    pub(crate) fn register_client(&self, client_name: &str) -> (ClientId, Rev) {
        let mut state = lock(&self.shared.state);
        state.clients += 1;
        let client_id = ClientId::new(format!("client_{}", state.clients));
        state
            .client_names
            .insert(client_id.clone(), audit::client_name(client_name));
        (client_id, state.graph.rev())
    }

    /// Records `client_name` as the name of `client_id`, which sent `hello` again, and
    /// returns the current `rev`.
    pub(crate) fn rename_client(&self, client_id: &ClientId, client_name: &str) -> Rev {
        let mut state = lock(&self.shared.state);
        state
            .client_names
            .insert(client_id.clone(), audit::client_name(client_name));
        state.graph.rev()
    }

    /// What an audit entry needs before `call` runs: the current `rev`, the client's
    /// name from its latest `hello`, and the activity log's sentence for the call.
    fn audit_context(&self, client_id: &ClientId, call: &Call) -> audit::Pending {
        let state = lock(&self.shared.state);
        let name = state
            .client_names
            .get(client_id)
            .cloned()
            .unwrap_or_default();
        let summary = activity_log::describe(call, state.graph.state());
        audit::Pending::new(call, state.graph.rev(), name, summary)
    }

    /// Opens an event subscription: the stream, and the weak handle its session keeps
    /// to end it.
    pub(crate) fn subscribe(&self) -> (Subscription, QueueRef) {
        lock(&self.shared.state).subscribers.subscribe()
    }

    /// Executes `call` for `client_id`, whose request it is, and wakes the subscribers
    /// its events reached.
    ///
    /// The call runs in a `command` span naming the command and the request. Its outcome
    /// is logged after the lock is released, so a slow log writer never holds up other
    /// sessions. Only names, IDs and error codes are logged, never a command's arguments
    /// (R-SEC-001).
    ///
    /// Every call but `video.snapshot`, `video.frames`, `quality.probe`, `scene.switch_and_watch` and
    /// `plugin.clap_rescan` runs to completion here. Those are answered from another
    /// thread and come back [`Executed::Pending`], with their span; their outcome is
    /// logged when they complete.
    pub(crate) fn execute(
        &self,
        client_id: &ClientId,
        request_id: &RequestId,
        call: Call,
        previews: &SessionPreviews,
    ) -> Executed {
        let span = tracing::info_span!(
            "command",
            command = command_name(&call),
            client_id = %client_id,
            request_id = %request_id,
        );
        let _entered = span.enter();
        // `output.toggle` runs as the `output.start` or `output.stop` it resolves to,
        // with that action's events, audit entry and errors.
        if let Call::Action {
            action: Action::OutputToggle { output_id },
        } = &call
        {
            let running = lock(&self.shared.state)
                .outputs
                .running()
                .contains(output_id);
            let output_id = output_id.clone();
            let action = if running {
                Action::OutputStop { output_id }
            } else {
                Action::OutputStart { output_id }
            };
            drop(_entered);
            return self.execute(client_id, request_id, Call::Action { action }, previews);
        }
        if matches!(
            call,
            Call::Query {
                query: Query::VideoSnapshot
            }
        ) {
            drop(_entered);
            return Executed::Pending(self.video_snapshot(), span);
        }
        if let Call::Action {
            action: Action::StudioSetRendering { change },
        } = &call
            && self.shared.gpu.lends()
            && rendering_refusal(change).is_none()
        {
            let audit = self.audit_context(client_id, &call);
            drop(_entered);
            return Executed::Pending(
                self.held_rendering(*change, audit, client_id, request_id),
                span,
            );
        }
        if matches!(
            call,
            Call::Action {
                action: Action::PluginClapRescan
            }
        ) {
            let audit = self.audit_context(client_id, &call);
            drop(_entered);
            return Executed::Pending(self.clap_rescan(audit, client_id, request_id), span);
        }
        if let Call::Query {
            query: Query::QualityProbe { stream, frames },
        } = &call
        {
            drop(_entered);
            return Executed::Pending(self.quality_probe(stream, *frames), span);
        }
        if let Call::Query {
            query: Query::VideoFrames { strip, scene_id },
        } = call
        {
            drop(_entered);
            let reply = self.frame_sheet(strip, scene_id, None, frames::query_answer);
            return Executed::Pending(reply, span);
        }
        if let Call::Action {
            action:
                Action::SceneSwitchAndWatch {
                    scene_id,
                    preset_id,
                    via,
                    strip,
                },
        } = call
        {
            drop(_entered);
            if let Err(error) = strip.check() {
                return Executed::Ready(Box::new(Err(error)));
            }
            // The switch runs, is logged and audited as the `scene.switch` it is.
            let switch = Call::Action {
                action: Action::SceneSwitch {
                    scene_id,
                    preset_id,
                    via,
                },
            };
            return match self.execute(client_id, request_id, switch, previews) {
                Executed::Ready(result) => match *result {
                    Ok(_) => {
                        #[cfg(test)]
                        thread::sleep(Duration::from_millis(
                            SHEET_STALL_MS.load(Ordering::Relaxed),
                        ));
                        let switched_at = lock(&self.shared.state).switched_at;
                        Executed::Pending(
                            self.frame_sheet(strip, None, switched_at, frames::action_answer),
                            span,
                        )
                    }
                    Err(error) => Executed::Ready(Box::new(Err(error))),
                },
                pending @ Executed::Pending(..) => pending,
            };
        }
        let audit = Audit::records(&call).then(|| self.audit_context(client_id, &call));
        let output = match &call {
            Call::Action {
                action:
                    Action::OutputStart { output_id }
                    | Action::OutputStop { output_id }
                    | Action::OutputSetKey { output_id, .. }
                    | Action::OutputClearKey { output_id },
            } => Some(output_id.clone()),
            _ => None,
        };
        let result = if let Some(result) = self.plugin_call(client_id, &call) {
            result
        } else if let Some(result) = self.pack_call(client_id, &call) {
            result
        } else if let Some(result) = self.clap_call(&call) {
            result
        } else if let Some(result) = self.warm_call(&call) {
            result
        } else if let Some(result) = self.rendering_call(&call) {
            result
        } else if let Some(result) = self.collection_call(client_id, request_id, &call, previews) {
            result
        } else if let Call::Action {
            action: Action::EffectEnable { kind_id },
        } = &call
        {
            self.effect_enable(kind_id)
        } else if let Some(result) = crate::codec_downloads::is_codec_call(&call)
            .then(|| crate::codec_downloads::call(self.codecs(), &call))
            .flatten()
        {
            result
        } else if let Some(result) = self.youtube_call(&call) {
            result
        } else if let Call::Action {
            action: action @ (Action::OutputSetKey { .. } | Action::OutputClearKey { .. }),
        } = call
        {
            self.key_action(action)
        } else if matches!(
            call,
            Call::Query {
                query: Query::CaptureTargets
            }
        ) {
            self.capture_targets()
        } else if matches!(
            call,
            Call::Query {
                query: Query::FontList
            }
        ) {
            Ok(self.font_list())
        } else if let Call::Query {
            query: Query::JtunnelSenders,
        } = &call
        {
            Ok(CallResult::Query {
                result: self.jtunnel_senders(),
            })
        } else if let Call::Query {
            query: Query::CastDevices,
        } = &call
        {
            Ok(CallResult::Query {
                result: self.cast_devices(),
            })
        } else if let Call::Query {
            query: Query::CameraControls { source_id },
        } = &call
        {
            self.camera_controls(source_id)
        } else if let Call::Query { query } = &call
            && let Some(result) = self.data_query(query)
        {
            // Outside the collection lock: live data has its own.
            Ok(CallResult::Query { result })
        } else if let Call::Query {
            query: Query::ProfileGet { seconds, top },
        } = &call
        {
            // Outside the collection lock: reading the threads makes system calls.
            let cpu = self.shared.load.cpu_time();
            let inputs = drops::lock_ledger(&self.drops).input_totals();
            let mut profile = self.shared.profile.profile(*seconds, *top, cpu, inputs);
            profile.network = self.jtunnel_profile();
            {
                let state = lock(&self.shared.state);
                profile.warm = state.warm.report().to_vec();
                profile.ptz_cameras = state.ptz.profile();
            }
            profile.ptz_controllers = self.ptz_controller_profile();
            Ok(CallResult::Query {
                result: QueryResult::ProfileGet {
                    profile: Box::new(profile),
                },
            })
        } else if let Call::Query {
            query: Query::SceneDrawnCamera { scene_id },
        } = &call
        {
            // Read from the drawers' slots, never from the render thread itself; the
            // collection lock is held only to check that the scene exists.
            let known = lock(&self.shared.state)
                .graph
                .state()
                .scene(scene_id)
                .is_some();
            if known {
                let now = std::time::Instant::now();
                Ok(CallResult::Query {
                    result: QueryResult::SceneDrawnCamera {
                        camera: self.shared.profile.drawn_camera(scene_id, now),
                    },
                })
            } else {
                Err(ProtocolError::NotFound {
                    entity: EntityKind::Scene,
                    id: scene_id.as_str().to_owned(),
                })
            }
        } else if let Call::Action {
            action:
                action @ (Action::PreviewSubscribe { .. }
                | Action::PreviewUnsubscribe { .. }
                | Action::PreviewShow { .. }
                | Action::PreviewSetView { .. }
                | Action::PreviewRequestKeyframe { .. }),
        } = call
        {
            self.preview_action(previews, action)
        } else if let Call::Action {
            action:
                action @ (Action::CameraAttach { .. }
                | Action::CameraDetach { .. }
                | Action::CameraReportControls { .. }),
        } = call
        {
            self.camera_action(previews, action)
        } else if let Call::Action {
            action: Action::PreviewReport { view, counts },
        } = &call
        {
            self.preview_report(client_id, view, *counts)
        } else if self.backends_ready()
            && matches!(
                call,
                Call::Action {
                    action: Action::OutputStart { .. } | Action::OutputStop { .. }
                }
            )
        {
            self.run_media_action(call)
        } else {
            let mut wake = Vec::new();
            let lends = self.shared.gpu.lends();
            let (result, stale, ended, rev, client_name, save, primes) = {
                let mut state = lock(&self.shared.state);
                let (result, stale) =
                    state.execute_and_unbind_keys(client_id, request_id, call, &mut wake);
                // A scene made or given new items is compiled now, on the snapshot
                // thread, so a switch to it waits for no shader.
                // Without a context to share they wait, for the first call that has one.
                let primes = if lends {
                    state.take_primes()
                } else {
                    (Vec::new(), MediaTime::zero(jstream_media::Timebase::MILLIS))
                };
                // A warm scene it touched waits for a prime of its own.
                state.sync_warm(&mut wake);
                let ended = std::mem::take(&mut state.ended);
                let name = if ended.is_empty() {
                    String::new()
                } else {
                    state
                        .client_names
                        .get(client_id)
                        .cloned()
                        .unwrap_or_default()
                };
                let save = std::mem::take(&mut state.save_pending);
                (result, stale, ended, state.graph.rev(), name, save, primes)
            };
            for waker in wake {
                waker.wake();
            }
            let (primes, at) = primes;
            for (scene_id, shot) in primes {
                self.shared.snapshots.prime_scene(shot, at, Some(scene_id));
            }
            flush_warm(&self.shared);
            self.remove_stale_keys(stale);
            self.audit_gestures(ended, rev, &client_name);
            if save {
                self.autosave();
            }
            self.with_key_set(result)
        };
        // Before the save, so a client that reads `activity.list` after the call's events
        // usually finds the entry; one that reads faster than this finds it on its next
        // read.
        if let Some(pending) = audit {
            self.record(pending.finish(client_id, request_id, &result));
        }
        if matches!(
            result,
            Ok(CallResult::Batch { .. } | CallResult::History { .. })
        ) {
            self.autosave();
        }
        match (&result, output) {
            (Ok(CallResult::Batch { rev, .. }), _) => tracing::debug!(rev = %rev, "batch applied"),
            (Ok(CallResult::History { rev, step_rev, .. }), _) => {
                tracing::debug!(rev = %rev, step_rev = %step_rev, "history step applied");
            }
            (Ok(_), Some(output_id)) => {
                tracing::info!(output_id = %output_id, "output action done");
            }
            (Ok(_), None) => tracing::debug!("call done"),
            (Err(error), Some(output_id)) => {
                tracing::info!(output_id = %output_id, code = error.code(), "output action failed");
            }
            (Err(error), None) => tracing::debug!(code = error.code(), "call failed"),
        }
        Executed::Ready(Box::new(result))
    }

    /// `plugin.install`, `plugin.grant`, `plugin.enable` and `plugin.list`, or `None` for any other call
    /// or without the `wasm-plugins` feature. They run with no engine lock held: a plugin
    /// loads, and may call back into the engine, while its install waits.
    #[cfg(feature = "wasm-plugins")]
    fn plugin_call(
        &self,
        client_id: &ClientId,
        call: &Call,
    ) -> Option<Result<CallResult, ProtocolError>> {
        match call {
            Call::Action { action } => crate::plugins::automation::action(self, client_id, action),
            Call::Query {
                query: Query::PluginList,
            } => Some(Ok(CallResult::Query {
                result: QueryResult::PluginList {
                    plugins: crate::plugins::automation::list(self, client_id),
                },
            })),
            _ => None,
        }
    }

    #[cfg(not(feature = "wasm-plugins"))]
    fn plugin_call(&self, _: &ClientId, _: &Call) -> Option<Result<CallResult, ProtocolError>> {
        None
    }

    /// The YouTube actions and queries, or `None` for any other call. They run with no
    /// engine lock held, since most of them call the Live API.
    fn youtube_call(&self, call: &Call) -> Option<Result<CallResult, ProtocolError>> {
        let youtube = self.youtube();
        let unavailable = || ProtocolError::ActionFailed {
            reason: NO_YOUTUBE_CLIENT.into(),
        };
        let action = |result: Result<ActionResult, ProtocolError>| {
            result.map(|result| CallResult::Action {
                result: Some(result),
            })
        };
        let query = |result: Result<QueryResult, ProtocolError>| {
            result.map(|result| CallResult::Query { result })
        };
        Some(match call {
            Call::Action { action: a } => match a {
                Action::YoutubeSignIn => {
                    action(youtube.ok_or_else(unavailable).and_then(|y| y.sign_in()))
                }
                Action::YoutubeSignOut => youtube
                    .ok_or_else(unavailable)
                    .and_then(|y| y.sign_out())
                    .map(|()| CallResult::action()),
                Action::YoutubeCreateBroadcast {
                    title,
                    description,
                    scheduled_start_time,
                    privacy,
                    made_for_kids,
                } => action(youtube.ok_or_else(unavailable).and_then(|y| {
                    y.create_broadcast(
                        title.clone(),
                        description.clone(),
                        scheduled_start_time.clone(),
                        *privacy,
                        *made_for_kids,
                    )
                })),
                Action::YoutubeBindBroadcast {
                    broadcast_id,
                    stream_id,
                } => action(
                    youtube
                        .ok_or_else(unavailable)
                        .and_then(|y| y.bind_broadcast(broadcast_id, stream_id.clone())),
                ),
                Action::YoutubeTransitionBroadcast { broadcast_id, to } => action(
                    youtube
                        .ok_or_else(unavailable)
                        .and_then(|y| y.transition_broadcast(broadcast_id, *to)),
                ),
                _ => return None,
            },
            Call::Query { query: q } => match q {
                Query::YoutubeStatus => Ok(CallResult::Query {
                    result: youtube.map_or(
                        QueryResult::YoutubeStatus {
                            auth: YoutubeAuth::Unavailable,
                        },
                        |y| y.status(),
                    ),
                }),
                Query::YoutubeListBroadcasts {
                    status,
                    broadcast_type,
                    page_token,
                } => {
                    query(youtube.ok_or_else(unavailable).and_then(|y| {
                        y.list_broadcasts(*status, *broadcast_type, page_token.clone())
                    }))
                }
                Query::YoutubeListStreams { page_token } => query(
                    youtube
                        .ok_or_else(unavailable)
                        .and_then(|y| y.list_streams(page_token.clone())),
                ),
                Query::YoutubeStats => query(youtube.ok_or_else(unavailable).map(|y| y.audience())),
                _ => return None,
            },
            _ => return None,
        })
    }

    /// `preview.report`: records the view's counts for `profile.get`. Only
    /// reads the client's name from the collection state; changes nothing in it.
    fn preview_report(
        &self,
        client_id: &ClientId,
        view: &str,
        counts: jstream_protocol::ViewCounts,
    ) -> Result<CallResult, ProtocolError> {
        jstream_protocol::check_view_label(view)?;
        let client = lock(&self.shared.state)
            .client_names
            .get(client_id)
            .cloned()
            .unwrap_or_default();
        self.shared
            .profile
            .report_view(client_id, &client, view, counts)?;
        Ok(CallResult::Action { result: None })
    }

    /// `preview.subscribe`, `preview.unsubscribe`, `preview.show`, `preview.set_view` and
    /// `preview.request_keyframe`, on the calling session's previews. Nothing here holds
    /// the collection lock past reading `rev`.
    fn preview_action(
        &self,
        previews: &SessionPreviews,
        action: Action,
    ) -> Result<CallResult, ProtocolError> {
        match action {
            Action::PreviewSubscribe {
                channel,
                max_width,
                max_height,
                fps,
                codecs,
                scene_id,
                source,
                source_id,
            } => {
                let mut settings = PreviewSettings::resolve(max_width, max_height, fps, &codecs)?;
                // `source_id` first, so the error names the later field however many
                // of the three are given.
                if source_id.is_some() && (scene_id.is_some() || source.is_some()) {
                    return Err(ProtocolError::invalid_argument(
                        "source_id",
                        "a preview stream shows one scene or one source, not both",
                    ));
                }
                if scene_id.is_some() && source.is_some() {
                    return Err(ProtocolError::invalid_argument(
                        "source",
                        "a preview stream shows a scene or a source, not both",
                    ));
                }
                let (rev, kinds, canvas, base_fps) = {
                    let state = lock(&self.shared.state);
                    if let Some(scene_id) = &scene_id
                        && state.graph.state().scene(scene_id).is_none()
                    {
                        return Err(ProtocolError::NotFound {
                            entity: EntityKind::Scene,
                            id: scene_id.as_str().to_owned(),
                        });
                    }
                    if let Some(source_id) = &source_id
                        && state.graph.state().source(source_id).is_none()
                    {
                        return Err(ProtocolError::NotFound {
                            entity: EntityKind::Source,
                            id: source_id.as_str().to_owned(),
                        });
                    }
                    // No faster than the program: a 60 fps ask of a 30 fps collection
                    // gets 30, on the hub as on the program stage.
                    settings.fps = settings.fps.min(state.graph.state().base_fps().max(1));
                    // Only the kinds and the canvas: the draft is planned unlocked.
                    let kinds = source
                        .as_ref()
                        .map(|_| state.graph.kinds().cloned().collect::<Vec<_>>());
                    let base_fps = state.graph.state().base_fps();
                    (
                        state.graph.rev(),
                        kinds,
                        state.graph.state().canvas(),
                        base_fps,
                    )
                };
                let draft = match (&source, kinds) {
                    (Some(source), Some(kinds)) => {
                        Some(crate::preview::plan_draft(kinds, canvas, base_fps, source)?)
                    }
                    _ => None,
                };
                let codecs = self.media.as_ref().and_then(|host| {
                    lock(&host.backends)
                        .as_ref()
                        .map(|backends| Arc::clone(&backends.codecs))
                });
                let shared: Arc<dyn PreviewSource> = self.shared.clone();
                previews.subscribe(
                    &self.shared.previews,
                    Arc::downgrade(&shared),
                    channel,
                    settings,
                    Opening {
                        codecs,
                        rev,
                        scene: scene_id.clone(),
                        source_id: source_id.clone(),
                        draft,
                        streams: Some(self.shared.profile.stream_registry()),
                    },
                )?;
                if scene_id.is_some() || source_id.is_some() {
                    // Plans the scene or the source, which the stream waits for.
                    self.shared.replan_and_sync();
                }
                Ok(CallResult::Action { result: None })
            }
            Action::PreviewUnsubscribe { channel } => {
                if previews.unsubscribe(channel) {
                    // Stops planning the scene or the source, unless another stream
                    // shows it.
                    self.shared.replan_and_sync();
                }
                Ok(CallResult::Action { result: None })
            }
            Action::PreviewShow { channel, scene_id } => {
                if let Some(scene_id) = &scene_id
                    && lock(&self.shared.state)
                        .graph
                        .state()
                        .scene(scene_id)
                        .is_none()
                {
                    return Err(ProtocolError::NotFound {
                        entity: EntityKind::Scene,
                        id: scene_id.as_str().to_owned(),
                    });
                }
                if previews.show(&self.shared.previews, channel, scene_id)? {
                    // Plans the new scene, which the stream waits for, and stops planning
                    // the old one unless another stream shows it.
                    self.shared.replan_and_sync();
                }
                Ok(CallResult::Action { result: None })
            }
            Action::PreviewSetView { channel, view } => {
                previews.set_view(&self.shared.previews, channel, view)?;
                Ok(CallResult::Action { result: None })
            }
            Action::PreviewRequestKeyframe { channel } => {
                previews.keyframe(&self.shared.previews, channel);
                Ok(CallResult::Action { result: None })
            }
            other => Err(not_implemented(other.name())),
        }
    }

    /// `camera.controls`: what the device feeding a source offers. The
    /// collection lock is held only to check the source exists.
    fn camera_controls(&self, source_id: &SourceId) -> Result<CallResult, ProtocolError> {
        if lock(&self.shared.state)
            .graph
            .state()
            .source(source_id)
            .is_none()
        {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Source,
                id: source_id.as_str().to_owned(),
            });
        }
        Ok(CallResult::Query {
            result: QueryResult::CameraControls {
                controls: self.shared.cameras.controls(source_id),
            },
        })
    }

    /// `camera.attach`, `camera.detach` and `camera.report_controls`:
    /// which session feeds a `remote_camera` source, and what its camera
    /// offers. The collection lock is held only to read the source.
    fn camera_action(
        &self,
        previews: &SessionPreviews,
        action: Action,
    ) -> Result<CallResult, ProtocolError> {
        match action {
            Action::CameraAttach {
                source_id,
                audio_channels,
            } => {
                if audio_channels > 2 {
                    return Err(ProtocolError::invalid_argument(
                        "audio_channels",
                        "must be 0, 1 or 2",
                    ));
                }
                let (format, controls) = {
                    let state = lock(&self.shared.state);
                    let source = state.graph.state().source(&source_id).ok_or_else(|| {
                        ProtocolError::NotFound {
                            entity: EntityKind::Source,
                            id: source_id.as_str().to_owned(),
                        }
                    })?;
                    match source.kind() {
                        jstream_protocol::SourceKind::Builtin { kind } => {
                            jstream_sources::remote_camera_format(kind, source.settings()).map(
                                |format| {
                                    let controls =
                                        jstream_sources::remote_camera_controls(source.settings());
                                    (format, controls)
                                },
                            )
                        }
                        _ => None,
                    }
                }
                .ok_or_else(|| {
                    ProtocolError::invalid_argument(
                        "source_id",
                        "a device camera feeds only a `remote_camera` source",
                    )
                })?;
                let audio_channels = if format.microphone { audio_channels } else { 0 };
                let channel = self.shared.cameras.attach(
                    &previews.cameras,
                    &source_id,
                    audio_channels,
                    controls.clone(),
                );
                Ok(CallResult::Action {
                    result: Some(ActionResult::CameraAttach {
                        channel,
                        format,
                        controls,
                    }),
                })
            }
            Action::CameraDetach { source_id } => {
                self.detach_camera(&previews.cameras, &source_id);
                Ok(CallResult::Action { result: None })
            }
            Action::CameraReportControls {
                source_id,
                controls,
            } => {
                self.shared
                    .cameras
                    .report(&previews.cameras, &source_id, controls)?;
                Ok(CallResult::Action { result: None })
            }
            other => Err(not_implemented(other.name())),
        }
    }

    /// One of a session's camera frames, outside any call: see
    /// [`Cameras::ingest`](crate::cameras::Cameras::ingest).
    pub(crate) fn ingest_camera(
        &self,
        session: &crate::cameras::SessionCameras,
        frame: &jstream_protocol::BinaryFrame,
    ) -> Result<(), ProtocolError> {
        self.shared.cameras.ingest(session, frame)
    }

    /// Ends a session's feed of `source_id`, if it still feeds it.
    pub(crate) fn detach_camera(
        &self,
        session: &crate::cameras::SessionCameras,
        source_id: &SourceId,
    ) {
        self.shared.cameras.detach(session, source_id);
    }

    /// The key store, if the host gave one. The handle is cloned so the store is
    /// called with no engine lock held.
    fn key_store(&self) -> Option<Arc<dyn StreamKeyStore>> {
        lock(&self.shared.keys).clone()
    }

    /// `output.set_key` and `output.clear_key`. The collection lock is held only to
    /// check that the output exists; the store is called after it is released. Nothing
    /// here logs, returns or emits the key: errors carry fixed reasons, and a store's
    /// error must not contain one (R-SEC-001).
    fn key_action(&self, action: Action) -> Result<CallResult, ProtocolError> {
        match action {
            Action::OutputSetKey { output_id, key } => {
                let exists = lock(&self.shared.state)
                    .graph
                    .state()
                    .output(&output_id)
                    .is_some();
                if !exists {
                    return Err(ProtocolError::NotFound {
                        entity: EntityKind::Output,
                        id: output_id.as_str().to_owned(),
                    });
                }
                check_key(&key)?;
                // The opener of a start that is opening reads the server the start
                // checked (`output_kind`), which a retarget since may have changed, so
                // a key set now could be paired with the old server (#343).
                if self.starting_kind(&output_id).is_some() {
                    return Err(ProtocolError::ActionFailed {
                        reason: format!(
                            "output `{output_id}` is starting: set its key once the start \
                             has settled"
                        ),
                    });
                }
                let store = self.key_store().ok_or_else(no_key_store)?;
                store
                    .set(
                        &self.stream_key_name(&output_id),
                        &Secret::new(key.expose()),
                    )
                    .map_err(|err| ProtocolError::ActionFailed {
                        reason: format!("the credential store did not store the key: {err}"),
                    })?;
                lock(&self.shared.state).stale_keys.remove(&output_id);
                Ok(CallResult::action())
            }
            Action::OutputClearKey { output_id } => {
                let store = self.key_store().ok_or_else(no_key_store)?;
                store
                    .clear(&self.stream_key_name(&output_id))
                    .map_err(|err| ProtocolError::ActionFailed {
                        reason: format!("the credential store did not remove the key: {err}"),
                    })?;
                lock(&self.shared.state).stale_keys.remove(&output_id);
                Ok(CallResult::action())
            }
            other => Err(not_implemented(other.name())),
        }
    }

    /// Removes the stream keys of outputs that an applied batch, undo or redo deleted or
    /// pointed at another server (`OutputKind::key_server`, #343), after the collection
    /// lock is released. Each stays in `State::stale_keys`, which refuses its
    /// `output.start`, until its key is gone: a store that refuses keeps it there until an
    /// `output.set_key` or `output.clear_key` succeeds. The batch itself has already
    /// succeeded, so a refusal is logged, never returned. Without a store there is no
    /// key to remove.
    fn remove_stale_keys(&self, stale: Vec<OutputId>) {
        if stale.is_empty() {
            return;
        }
        let store = self.key_store();
        for output_id in stale {
            let removed = match &store {
                Some(store) => store.clear(&self.stream_key_name(&output_id)),
                None => Ok(()),
            };
            match removed {
                Ok(()) => {
                    lock(&self.shared.state).stale_keys.remove(&output_id);
                }
                Err(err) => tracing::warn!(
                    output_id = %output_id,
                    "the credential store did not remove the stream key of an output whose \
                     server changed: {err}"
                ),
            }
        }
    }

    /// Fills `output.status`'s `key_set` from the key store, after the collection lock
    /// is released, and with a key set, `key_unencrypted_file` from the store
    /// (`StreamKeyStore::unencrypted_file`; a store that fails to say is logged and
    /// leaves it absent). Without a store it stays `false`.
    fn with_key_set(
        &self,
        result: Result<CallResult, ProtocolError>,
    ) -> Result<CallResult, ProtocolError> {
        let Ok(CallResult::Query {
            result:
                QueryResult::OutputStatus {
                    output_id,
                    state,
                    key_set: _,
                    key_unencrypted_file: _,
                    encoder: _,
                    encoder_sessions: _,
                    hardware_sessions: _,
                    cleartext,
                    recording_file: _,
                    recordings_folder: _,
                    reason,
                },
        }) = result
        else {
            return result;
        };
        let (encoder, encoder_sessions, hardware_sessions) = self.encoder_status(&output_id);
        let (recording_file, recordings_folder) = self.recording_status(&output_id);
        let key_set = match self.key_store() {
            Some(store) => store
                .is_set(&self.stream_key_name(&output_id))
                .map_err(|err| ProtocolError::Internal {
                    reason: format!("reading the credential store: {err}"),
                })?,
            None => false,
        };
        let key_unencrypted_file = match self.key_store() {
            Some(store) if key_set => store.unencrypted_file().unwrap_or_else(|err| {
                tracing::warn!("could not ask the credential store where keys are kept: {err}");
                None
            }),
            _ => None,
        };
        Ok(CallResult::Query {
            result: QueryResult::OutputStatus {
                output_id,
                state,
                key_set,
                key_unencrypted_file,
                encoder,
                encoder_sessions,
                hardware_sessions,
                cleartext,
                recording_file,
                recordings_folder,
                reason,
            },
        })
    }

    /// `output.status`'s `recording_file` and `recordings_folder`: the file
    /// the output's running recording writes, and for a `record` output the engine's own
    /// recordings folder. Takes the collection lock, then the recordings lock, each on
    /// its own, after the query has released both.
    fn recording_status(&self, output_id: &OutputId) -> (Option<String>, Option<String>) {
        let recording_file = self.media.as_ref().and_then(|host| {
            lock(&host.gate)
                .running
                .get(output_id)
                .and_then(Running::recording)
                .map(|path| path.to_string_lossy().into_owned())
        });
        let records = lock(&self.shared.state)
            .graph
            .state()
            .output(output_id)
            .is_some_and(|output| matches!(output.kind(), OutputKind::Record { .. }));
        let recordings_folder = if records {
            lock(&self.shared.recordings)
                .folder
                .as_ref()
                .map(|folder| folder.to_string_lossy().into_owned())
        } else {
            None
        };
        (recording_file, recordings_folder)
    }

    /// The encoder session `output_id` runs on, with the other running outputs that
    /// share it, and how many video sessions (and of those, hardware ones) every
    /// running output holds together. Read from the running pipelines; the placeholder
    /// path opens no encoders, so it reports none.
    fn encoder_status(&self, output_id: &OutputId) -> (Option<EncoderSessionInfo>, u32, u32) {
        let Some(host) = &self.media else {
            return (None, 0, 0);
        };
        let gate = lock(&host.gate);
        let mut sessions: Vec<&Arc<Encoders>> = Vec::new();
        for encoders in gate.running.values().filter_map(Running::encoders) {
            if !sessions.iter().any(|seen| Arc::ptr_eq(seen, encoders)) {
                sessions.push(encoders);
            }
        }
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        // The preview streams' hardware sessions count too (#1691): they are among the
        // sessions a capped encoder has given out.
        let preview = gate
            .program()
            .map_or(0, |program| program.preview_hardware().taken());
        let hardware = count(sessions.iter().filter(|e| e.hardware()).count() + preview);
        let encoder = gate
            .running
            .get(output_id)
            .and_then(Running::encoders)
            .map(|own| EncoderSessionInfo {
                profile_id: own.profile_id().cloned(),
                shared_with: gate
                    .running
                    .iter()
                    .filter(|(id, running)| {
                        *id != output_id && running.encoders().is_some_and(|e| Arc::ptr_eq(e, own))
                    })
                    .map(|(id, _)| id.clone())
                    .collect(),
                hardware: own.hardware(),
                dedicated: own.dedicated(),
            });
        (encoder, count(sessions.len() + preview), hardware)
    }

    fn host(&mut self) -> Arc<MediaHost> {
        let host = self.media.get_or_insert_with(|| Arc::new(MediaHost::new()));
        Arc::clone(host)
    }

    /// `font.list`: the installed fonts, read on the first call with no engine
    /// lock held and kept.
    fn font_list(&self) -> CallResult {
        let fonts = self.shared.fonts.get_or_init(|| {
            #[cfg(test)]
            let dirs = lock(&self.shared.font_dirs)
                .clone()
                .unwrap_or_else(jstream_sources::system_font_dirs);
            #[cfg(not(test))]
            let dirs = jstream_sources::system_font_dirs();
            // A path that isn't UTF-8 is left out: a lossy copy would name another file.
            jstream_sources::installed_fonts(&dirs)
                .into_iter()
                .filter_map(|font| {
                    Some(FontInfo {
                        path: font.path.to_str()?.to_owned(),
                        remote_family: font.family,
                        remote_style: font.style,
                    })
                })
                .collect()
        });
        CallResult::Query {
            result: QueryResult::FontList {
                fonts: fonts.clone(),
            },
        }
    }

    /// Makes `font.list` read `dirs` instead of the OS's font folders, for tests. Only
    /// before the first `font.list`.
    #[cfg(test)]
    pub(crate) fn with_font_dirs(self, dirs: Vec<PathBuf>) -> Self {
        *lock(&self.shared.font_dirs) = Some(dirs);
        self
    }

    /// `capture.targets`: what the platform's capture backend can capture now, then the
    /// video devices with the formats the engine reads of each, then the audio input and
    /// output devices, listed with no engine lock held, since listing windows and
    /// devices calls the OS. A list that fails is left out, and logged; the query fails
    /// only when all three do.
    fn capture_targets(&self) -> Result<CallResult, ProtocolError> {
        let backends = self.media.as_ref().and_then(|host| {
            lock(&host.backends).as_ref().map(|backends| {
                (
                    Arc::clone(&backends.capture),
                    Arc::clone(&backends.video_devices),
                    Arc::clone(&backends.audio),
                )
            })
        });
        let Some((capture, devices, audio)) = backends else {
            return Err(ProtocolError::ActionFailed {
                reason: "the engine has no capture backend".into(),
            });
        };
        let captured = capture
            .targets()
            .map_err(|err| format!("listing capture targets: {err}"));
        let listed = devices
            .devices()
            .map_err(|err| format!("listing video devices: {err}"));
        let heard = audio
            .devices()
            .map_err(|err| format!("listing audio devices: {err}"));
        if let (Err(capture), Err(devices), Err(audio)) = (&captured, &listed, &heard) {
            return Err(ProtocolError::ActionFailed {
                reason: format!("{capture}; {devices}; {audio}"),
            });
        }
        let mut targets: Vec<_> = match captured {
            Ok(targets) => targets
                .into_iter()
                .filter_map(capture_target_info)
                .collect(),
            Err(err) => {
                tracing::warn!(error = %err, "capture.targets lists no displays or windows");
                Vec::new()
            }
        };
        let rank = |kind: CaptureTargetKind| match kind {
            CaptureTargetKind::Display => 0,
            CaptureTargetKind::Window => 1,
            _ => 2,
        };
        // Spout senders go last, after the audio devices (since protocol 0.225).
        let (senders, rest): (Vec<_>, Vec<_>) = targets
            .into_iter()
            .partition(|info| info.kind == CaptureTargetKind::Spout);
        targets = rest;
        targets.sort_by_key(|info| rank(info.kind));
        match listed {
            Ok(listed) => targets.extend(
                listed
                    .into_iter()
                    .map(|device| device_target_info(devices.as_ref(), device)),
            ),
            Err(err) => tracing::warn!(error = %err, "capture.targets lists no video devices"),
        }
        match heard {
            Ok(heard) => targets.extend(audio_target_infos(heard)),
            Err(err) => tracing::warn!(error = %err, "capture.targets lists no audio devices"),
        }
        targets.extend(senders);
        Ok(CallResult::Query {
            result: QueryResult::CaptureTargets { targets },
        })
    }

    /// `quality.probe`: PSNR and SSIM of a running output's
    /// stream against the frames its encoder was given, measured on a thread of its own
    /// ([`quality`](crate::quality)). Checks the call and finds the session under the
    /// locks, which it lets go of before the probe starts.
    fn quality_probe(&self, stream: &ProbeStream, frames: Option<u32>) -> SnapshotReply {
        let job = (|| {
            let frames = jstream_protocol::probe_frames(frames)?;
            let ProbeStream::Output { output_id } = stream else {
                return Err(ProtocolError::invalid_argument(
                    "stream",
                    "this engine probes only an output's stream",
                ));
            };
            if lock(&self.shared.state)
                .graph
                .state()
                .output(output_id)
                .is_none()
            {
                return Err(ProtocolError::NotFound {
                    entity: EntityKind::Output,
                    id: output_id.to_string(),
                });
            }
            let not_running = || ProtocolError::ActionFailed {
                reason: format!("output `{output_id}` is not running, so it has no stream"),
            };
            let codecs = self.codecs().ok_or_else(not_running)?;
            let host = self.media.as_ref().ok_or_else(not_running)?;
            let gate = lock(&host.gate);
            let encoders = gate
                .running
                .get(output_id)
                .ok_or_else(not_running)?
                .encoders()
                .ok_or_else(|| ProtocolError::ActionFailed {
                    reason: format!(
                        "output `{output_id}` sends no video, so there is none to probe"
                    ),
                })?;
            Ok(encoders.probe_job(codecs, frames))
        })();
        match job {
            Ok(job) => crate::quality::start(job),
            Err(error) => {
                let (reply, waiting) = snapshot::reply_pair();
                reply.send(Err(error));
                waiting
            }
        }
    }

    /// The codec backend, when the engine has media backends.
    fn codecs(&self) -> Option<Arc<dyn Codecs>> {
        self.media.as_ref().and_then(|host| {
            lock(&host.backends)
                .as_ref()
                .map(|backends| Arc::clone(&backends.codecs))
        })
    }

    fn backends_ready(&self) -> bool {
        self.media
            .as_ref()
            .is_some_and(|host| lock(&host.backends).is_some())
    }

    /// `output.start` / `output.stop` when backends are injected. Events are emitted
    /// on this thread. The real-time pipeline threads (render, mixer) never take the
    /// collection lock.
    fn run_media_action(&self, call: Call) -> Result<CallResult, ProtocolError> {
        let Call::Action { action } = call else {
            return Err(not_implemented("this kind of call"));
        };
        match action {
            Action::OutputStart { output_id } => self.start_pipeline(output_id),
            Action::OutputStop { output_id } => self.stop_pipeline(output_id),
            other => Err(not_implemented(other.name())),
        }
    }

    /// The program stage a preview stream of the program draws on: the
    /// running one, or one opened now. `Ok(None)` while an output is starting or a
    /// failed one still joins, or when the engine has no backends: the preview then
    /// draws on its own for now and asks again later. Never waits for a start.
    pub(crate) fn preview_stage(&self) -> Result<Option<Arc<Program>>, String> {
        let Some(host) = &self.media else {
            return Ok(None);
        };
        // Taken as a start takes it, so only one ever opens the stage; a start under
        // way is not waited for.
        let _starting = match host.starts.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
        };
        {
            let gate = lock(&host.gate);
            if let Some(program) = gate.program() {
                return Ok(Some(program));
            }
            if gate.must_wait() || gate.pending.is_some() {
                return Ok(None);
            }
        }
        let parts = {
            let state = lock(&self.shared.state);
            let backends = lock(&host.backends);
            let Some(backends) = backends.as_ref() else {
                return Ok(None);
            };
            parts_from(
                backends,
                Arc::clone(&lock(&host.draw)),
                *lock(&host.open_timeout),
                Arc::clone(&state.render),
                state.audio.wanted(),
                canvas_size(&state.graph),
                state.graph.state().base_fps(),
            )
            .with_cameras(Arc::clone(&self.shared.cameras))
        };
        let program = launch_program(self, parts)?;
        lock(&host.gate).set_program(&program);
        tracing::info!("program stage opened for the preview");
        Ok(Some(program))
    }

    fn start_pipeline(&self, output_id: OutputId) -> Result<CallResult, ProtocolError> {
        // Where the output's uptime in `stats.tick` counts from (protocol 0.57).
        let started = Instant::now();
        let Some(host) = &self.media else {
            return Err(not_implemented("output.start"));
        };
        // One start at a time: a second waits here until the first has settled, so
        // only one ever opens the program stage. A stop never takes this lock.
        let _starting = lock(&host.starts);
        // A `youtube` output needs a signed-in client. Checked under the start lock,
        // before the output goes `starting`, and without the collection lock, since it
        // waits for a YouTube call in flight: the guard is dropped at the end of this
        // statement, before the match below.
        let broadcast = youtube_broadcast(&lock(&self.shared.state).graph, &output_id);
        let youtube = match broadcast {
            Some(_) => match self.youtube() {
                Some(youtube) if youtube.signed_in() => Some(youtube),
                Some(_) => {
                    return Err(ProtocolError::ActionFailed {
                        reason: "not signed in to YouTube: send `youtube.sign_in`".into(),
                    });
                }
                None => {
                    return Err(ProtocolError::ActionFailed {
                        reason: NO_YOUTUBE_CLIENT.into(),
                    });
                }
            },
            None => None,
        };
        // What a recording with no encoder profile of its own records with.
        let fallback = lock(&self.shared.recordings).fallback();
        let mut wake = Vec::new();
        let (parts, publish, generation, program, key, own_audio, hardware_held) = loop {
            // A failed pipeline may still be joining. When it held the program stage,
            // wait that out before opening devices, and do not hold the collection
            // lock across the wait.
            {
                let mut gate = lock(&host.gate);
                while gate.must_wait() {
                    gate = host
                        .gate_cv
                        .wait(gate)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
            let mut state = lock(&self.shared.state);
            let mut gate = lock(&host.gate);
            if gate.must_wait() {
                continue;
            }
            let current = state.outputs.state(&output_id)?;
            if let Some(lead) = state.live.clock().lead() {
                return Err(clock_held("output.start", lead));
            }
            let idle = matches!(current, OutputState::Stopped | OutputState::Failed);
            if !idle {
                return Err(already_running(&output_id));
            }
            if gate.pending.is_some() {
                return Err(ProtocolError::ActionFailed {
                    reason: "another output is starting".into(),
                });
            }
            if state.stale_keys.contains(&output_id) {
                return Err(ProtocolError::ActionFailed {
                    reason: format!(
                        "output `{output_id}` changed server and its old stream key is not \
                         removed yet: send `output.clear_key`, or `output.set_key` with the \
                         new server's key"
                    ),
                });
            }
            let key = encode_key(&state.graph, &output_id, fallback);
            let own_audio = encodes_own_audio(&state.graph, &output_id);
            let publish = match (
                own_target(&state.graph, &output_id),
                youtube_broadcast(&state.graph, &output_id),
                &youtube,
            ) {
                (Some(OwnTarget::Record(path)), _, _) => Target::Record(path),
                (Some(OwnTarget::RecordInto(path)), _, _) => {
                    let folder = lock(&self.shared.recordings).folder_for(&path);
                    match folder {
                        Ok(folder) => Target::RecordInto(folder),
                        Err(reason) => return Err(ProtocolError::ActionFailed { reason }),
                    }
                }
                (Some(OwnTarget::Cast(device_id)), _, _) => {
                    // Cast devices differ in what else they decode.
                    if key.2.video.codec != jstream_protocol::VideoCodec::H264 {
                        return Err(ProtocolError::ActionFailed {
                            reason: "a cast plays H.264 only: pick an H.264 encoder profile".into(),
                        });
                    }
                    Target::Cast {
                        device_id,
                        open: self.shared.casting.opener(),
                    }
                }
                (Some(OwnTarget::Vcam(canvas)), _, _) => {
                    let sink = lock(&host.vcam).take();
                    let Some(sink) = sink else {
                        let reason = if host.has_vcam.load(Ordering::Acquire) {
                            "the virtual camera is in use by another output"
                        } else {
                            "this engine has no virtual camera"
                        };
                        return Err(ProtocolError::ActionFailed {
                            reason: reason.into(),
                        });
                    };
                    Target::Vcam(VcamOut::new(sink, Arc::clone(&host.vcam)), canvas)
                }
                (None, Some(broadcast_id), Some(youtube)) => Target::YouTube {
                    broadcast_id,
                    youtube: Arc::clone(youtube),
                },
                // Retargeted to YouTube since the check above: sign-in wasn't checked.
                (None, Some(_), None) => {
                    return Err(ProtocolError::ActionFailed {
                        reason: format!("output `{output_id}` changed while starting"),
                    });
                }
                (None, None, _) => match lock(&host.publish).take() {
                    Some(publish) => Target::Ready(publish),
                    None => match lock(&host.open_publish).as_ref() {
                        Some(open) => Target::Open(Arc::clone(open)),
                        None => {
                            return Err(ProtocolError::ActionFailed {
                                reason: "output.start has no publish target".into(),
                            });
                        }
                    },
                },
            };
            let parts = {
                let backends = lock(&host.backends);
                let Some(backends) = backends.as_ref() else {
                    drop(backends);
                    publish.give_back(host);
                    return Err(not_implemented("output.start"));
                };
                parts_from(
                    backends,
                    Arc::clone(&lock(&host.draw)),
                    *lock(&host.open_timeout),
                    Arc::clone(&state.render),
                    state.audio.wanted(),
                    canvas_size(&state.graph),
                    state.graph.state().base_fps(),
                )
                .with_cameras(Arc::clone(&self.shared.cameras))
            };
            let generation = host.next_generation.fetch_add(1, Ordering::Relaxed);
            gate.pending = Some(Pending {
                output_id: output_id.clone(),
                generation,
                cancel: false,
                kind: state
                    .graph
                    .state()
                    .output(&output_id)
                    .map(|output| output.kind().clone()),
            });
            match state.outputs.begin(&output_id, true) {
                Ok(step) => {
                    // What this run's frames are drawn as, for `stats.tick`'s output
                    // stage: its session's mix (the program for a camera, `shown_mix`)
                    // and owner.
                    let frames = (key.0.mix.clone(), key.0.owner.clone());
                    state.started_frames.insert(output_id.clone(), frames);
                    emit_output(&mut state, &output_id, step, &mut wake);
                }
                Err(err) => {
                    gate.pending = None;
                    publish.give_back(host);
                    return Err(err);
                }
            }
            // The outputs holding hardware video sessions now, stopping ones included:
            // while there is one, a new session that hardware refuses is the session
            // limit.
            let hardware_held = gate.hardware_held();
            // A running program stage is shared; holding it here keeps it running
            // until this start has its own hold, or gives up. Taken last, so no early
            // return drops it under the locks.
            let program = gate.program();
            break (
                parts,
                publish,
                generation,
                program,
                key,
                own_audio,
                hardware_held,
            );
        };
        wake_all(std::mem::take(&mut wake));
        // A recording that starts is the last recording, whose encoding a recording with
        // no profile of its own takes next.
        let recorded =
            matches!(publish, Target::Record(_) | Target::RecordInto(_)).then_some(key.2);

        // Cleared once this start settles, or on drop if the start is cancelled.
        let mut inflight = Inflight {
            host: Arc::clone(host),
            generation,
            armed: true,
        };
        let (fail_tx, fail_rx) = mpsc::channel();
        let mut health = None;
        let launched =
            publish
                .open(&output_id)
                .map_err(StartError::from)
                .and_then(|(opened, watch)| {
                    health = watch;
                    let program = match program {
                        Some(program) => program,
                        None => {
                            let program = launch_program(self, parts)?;
                            lock(&host.gate).set_program(&program);
                            program
                        }
                    };
                    match opened {
                        Opened::Muxed(destination) => launch(
                            self,
                            program,
                            OutputEncode {
                                key,
                                own_audio,
                                hardware_held,
                                started,
                            },
                            destination,
                            output_id.clone(),
                            generation,
                            fail_tx,
                        ),
                        Opened::Vcam(vcam, canvas) => launch_vcam(
                            program,
                            vcam,
                            canvas,
                            (output_id.clone(), key.0.owner.clone()),
                            generation,
                            fail_tx,
                        )
                        .map_err(StartError::from),
                    }
                });
        // A link change the output thread reported before `active` is replayed once
        // the start settles; the watcher takes every later one.
        let mut link_down = false;
        let first = loop {
            match fail_rx.try_recv() {
                Ok(PipelineEvent::LinkDown) => link_down = true,
                Ok(PipelineEvent::LinkUp) => link_down = false,
                other => break other,
            }
        };
        let outcome = {
            let mut state = lock(&self.shared.state);
            let mut gate = lock(&host.gate);
            let cancelled = gate
                .pending
                .as_ref()
                .is_some_and(|pending| pending.generation == generation && pending.cancel);
            if cancelled {
                StartOutcome::Cancelled(launched.ok())
            } else {
                match launched {
                    Ok(running) => match first {
                        Ok(PipelineEvent::Failed(reason)) => {
                            let err = ProtocolError::ActionFailed { reason };
                            abandon_start(
                                &mut state,
                                &mut gate,
                                &mut inflight,
                                &output_id,
                                &err,
                                &mut wake,
                            );
                            // Joined below, outside the locks. A new start waits.
                            gate.drain(&output_id, &running);
                            StartOutcome::Failed(Some(running), err)
                        }
                        Ok(PipelineEvent::LinkDown | PipelineEvent::LinkUp)
                        | Err(TryRecvError::Disconnected) => {
                            let err = ProtocolError::ActionFailed {
                                reason: "the output thread ended before the pipeline was \
                                         active"
                                    .into(),
                            };
                            abandon_start(
                                &mut state,
                                &mut gate,
                                &mut inflight,
                                &output_id,
                                &err,
                                &mut wake,
                            );
                            gate.drain(&output_id, &running);
                            StartOutcome::Failed(Some(running), err)
                        }
                        Err(TryRecvError::Empty) => {
                            let watched = output_id.clone();
                            let host_for_watch = Arc::downgrade(host);
                            let shared_for_watch = Arc::downgrade(&self.shared);
                            match thread::Builder::new()
                                .name("jstream-publish-watch".into())
                                .spawn(move || {
                                    watch_publish(
                                        shared_for_watch,
                                        host_for_watch,
                                        watched,
                                        generation,
                                        fail_rx,
                                    );
                                }) {
                                Ok(watcher) => {
                                    let recording_file = running
                                        .recording()
                                        .map(|path| path.to_string_lossy().into_owned());
                                    gate.running.insert(output_id.clone(), running);
                                    gate.watchers.insert(output_id.clone(), watcher);
                                    gate.pending = None;
                                    inflight.armed = false;
                                    host.gate_cv.notify_all();
                                    state.outputs.settle(&output_id, OutputState::Active);
                                    // A recording names its file: a folder
                                    // output's start picked a new one.
                                    state.subscribers.emit(
                                        &Event::OutputStateChanged {
                                            output_id: output_id.clone(),
                                            state: OutputState::Active,
                                            recording_file,
                                            reason: None,
                                        },
                                        &mut wake,
                                    );
                                    if link_down {
                                        state.outputs.settle(&output_id, OutputState::Reconnecting);
                                        emit_output(
                                            &mut state,
                                            &output_id,
                                            OutputState::Reconnecting,
                                            &mut wake,
                                        );
                                    }
                                    StartOutcome::Active
                                }
                                Err(err) => {
                                    let err = ProtocolError::ActionFailed {
                                        reason: format!("starting the publish watcher: {err}"),
                                    };
                                    abandon_start(
                                        &mut state,
                                        &mut gate,
                                        &mut inflight,
                                        &output_id,
                                        &err,
                                        &mut wake,
                                    );
                                    gate.drain(&output_id, &running);
                                    StartOutcome::Failed(Some(running), err)
                                }
                            }
                        }
                    },
                    Err(err) => {
                        let err = ProtocolError::from(err);
                        abandon_start(
                            &mut state,
                            &mut gate,
                            &mut inflight,
                            &output_id,
                            &err,
                            &mut wake,
                        );
                        StartOutcome::Failed(None, err)
                    }
                }
            }
        };
        wake_all(std::mem::take(&mut wake));
        match outcome {
            StartOutcome::Active => {
                if let Some(watch) = health {
                    self.watch_health(&output_id, watch);
                }
                if let Some(profile) = recorded {
                    let file = lock(&self.shared.recordings).started_with(profile);
                    if let Some(file) = file {
                        crate::recordings::save(&file, profile);
                    }
                }
                Ok(CallResult::action())
            }
            StartOutcome::Cancelled(running) => {
                drop(running);
                drop(inflight);
                Err(ProtocolError::ActionFailed {
                    reason: format!("output `{output_id}` stopped while starting"),
                })
            }
            StartOutcome::Failed(running, err) => {
                // `failed` is already out and `pending` cleared, so `draining` (set
                // above when there is a pipeline) holds a new start off until this
                // join ends, including when it unwinds.
                let _clear_drain = ClearDrain::arm(Arc::clone(host), running.as_ref());
                drop(running);
                Err(err)
            }
        }
    }

    fn stop_pipeline(&self, output_id: OutputId) -> Result<CallResult, ProtocolError> {
        let Some(host) = &self.media else {
            return Err(not_implemented("output.stop"));
        };
        if let Some(youtube) = self.youtube() {
            youtube.unwatch(&output_id);
        }
        let mut wake = Vec::new();
        let (running, watcher, wait_for) = {
            let mut state = lock(&self.shared.state);
            let mut gate = lock(&host.gate);
            if state.outputs.state(&output_id)? == OutputState::Stopping {
                return Err(ProtocolError::ActionFailed {
                    reason: format!("output `{output_id}` is already stopping"),
                });
            }
            let step = state.outputs.begin(&output_id, false)?;
            emit_output(&mut state, &output_id, step, &mut wake);
            if let Some(pending) = gate.pending.as_mut()
                && pending.output_id == output_id
            {
                pending.cancel = true;
                (None, None, Some(pending.generation))
            } else {
                let running = gate.running.remove(&output_id);
                let watcher = if let Some(running) = &running {
                    // A start waits until this join ends, if it took the program stage
                    // down with it, and counts its hardware session until that closes.
                    gate.drain(&output_id, running);
                    gate.watchers.remove(&output_id)
                } else {
                    None
                };
                (running, watcher, None)
            }
        };
        wake_all(wake);
        if let Some(generation) = wait_for {
            // The start drops its threads, then clears `pending` and notifies.
            let mut gate = lock(&host.gate);
            while gate
                .pending
                .as_ref()
                .is_some_and(|pending| pending.generation == generation)
            {
                gate = host
                    .gate_cv
                    .wait(gate)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
        // Join outside the collection lock. `Running`'s drop stops the threads. If
        // that teardown unwinds, the guards still settle the output (`failed`, since
        // the teardown did not finish) and then clear `draining`, so it is not left
        // `stopping` and a later start is not left waiting.
        let clear_drain = ClearDrain::arm(Arc::clone(host), running.as_ref());
        let mut settle = SettleOnDrop {
            engine: self,
            output_id: &output_id,
            state: OutputState::Failed,
        };
        drop(running);
        if let Some(watcher) = watcher
            && watcher.join().is_err()
        {
            tracing::error!("publish watcher panicked");
        }
        settle.state = OutputState::Stopped;
        drop(settle);
        drop(clear_drain);
        Ok(CallResult::action())
    }

    /// Polls the health of the stream a `youtube` output started on, and its
    /// broadcast's audience, while the output is `active` or `reconnecting`.
    fn watch_health(&self, output_id: &OutputId, watch: HealthTarget) {
        let shared = Arc::downgrade(&self.shared);
        let watched = output_id.clone();
        let alive = Box::new(move || {
            shared.upgrade().is_some_and(|shared| {
                matches!(
                    lock(&shared.state).outputs.state(&watched),
                    Ok(OutputState::Active | OutputState::Reconnecting)
                )
            })
        });
        watch.youtube.watch(
            output_id.clone(),
            watch.broadcast_id,
            watch.stream_id,
            alive,
        );
    }

    fn settle(&self, output_id: &OutputId, state: OutputState) {
        let mut wake = Vec::new();
        {
            let mut engine = lock(&self.shared.state);
            engine.outputs.settle(output_id, state);
            emit_output(&mut engine, output_id, state, &mut wake);
        }
        wake_all(wake);
    }

    /// Has every scene of the collection drawn once on the snapshot thread, planned
    /// alone, so what each draws with is compiled before it goes on air
    /// ([`SnapshotWorker::prime`]): a switch to a scene the program never showed, a 3D
    /// one above all, then waits for no shader. Called when a collection is opened and
    /// when the engine gets its backends; a scene made or changed after that is
    /// compiled where it is first drawn, which while it is edited is its preview.
    /// Nothing without a GPU context: a device of the snapshot thread's own shares no
    /// pipelines with the stage. The scenes are planned under the collection lock and
    /// queued after it is released.
    fn prime_scenes(&self) {
        if !self.shared.gpu.lends() {
            return;
        }
        let (shots, now) = lock(&self.shared.state).plan_every_scene();
        for shot in shots {
            self.shared.snapshots.prime(shot, now);
        }
        // And the warm scenes' own, which say when each is ready.
        flush_warm(&self.shared);
    }

    /// `video.snapshot`. The `rev`, the render snapshot published for it and the live
    /// values on the parameter channel are read together under the collection lock; the
    /// snapshot thread renders them after that lock is released, so the image shows
    /// open gestures as the output does.
    fn video_snapshot(&self) -> SnapshotReply {
        let (snapshot, live, rev, at) = {
            let state = lock(&self.shared.state);
            let snapshot = state.render.load();
            let at = state.live.now();
            self.shared.hear_program(&state, snapshot.shot(), at);
            (snapshot, state.render.load_live(), state.graph.rev(), at)
        };
        self.shared.snapshots.request(snapshot, live, rev, at)
    }

    /// A frame sheet (#1061): `strip`'s pictures of the program mix, or of `scene_id`'s
    /// scene alone, taken in real time from now by a `jstream-frames` thread and drawn
    /// by the snapshot thread ([`frames`]). Each picture's `at_ms` counts from `since`
    /// (the switch, for `scene.switch_and_watch`), else from now. Its answer is
    /// `answer`'s wrapping of the sheet, or the error that stopped it.
    fn frame_sheet(
        &self,
        strip: FrameStrip,
        scene_id: Option<SceneId>,
        since: Option<jstream_media::MediaTime>,
        answer: fn(FrameSheet) -> CallResult,
    ) -> SnapshotReply {
        let (reply, waiting) = snapshot::reply_pair();
        if let Err(error) = strip.check() {
            reply.send(Err(error));
            return waiting;
        }
        let begin = Instant::now();
        let start = match self.shared.sample(scene_id.as_ref(), None) {
            Ok(sample) => since.unwrap_or(sample.at),
            Err(error) => {
                reply.send(Err(error));
                return waiting;
            }
        };
        let taken = self.shared.sheets.fetch_add(1, Ordering::AcqRel);
        if taken >= frames::MAX_SHEETS {
            self.shared.sheets.fetch_sub(1, Ordering::AcqRel);
            reply.send(Err(frames::busy()));
            return waiting;
        }
        let shared = Arc::downgrade(&self.shared);
        // The thread owns the reply: if it can't start, dropping it answers `internal`.
        let spawned = thread::Builder::new()
            .name("jstream-frames".into())
            .spawn(move || {
                let samples = take_samples(&shared, &strip, scene_id.as_ref(), begin);
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                shared.sheets.fetch_sub(1, Ordering::AcqRel);
                match samples {
                    Ok(samples) => shared.snapshots.request_sheet(
                        frames::Sheet {
                            samples,
                            start,
                            answer,
                        },
                        reply,
                    ),
                    Err(error) => reply.send(Err(error)),
                }
            });
        if let Err(err) = spawned {
            self.shared.sheets.fetch_sub(1, Ordering::AcqRel);
            tracing::error!(error = %err, "starting a frame sheet thread failed");
        }
        waiting
    }

    /// The render hub the pipeline's render thread reads, for tests.
    #[cfg(test)]
    pub(crate) fn render_hub(&self) -> Arc<RenderHub> {
        Arc::clone(&lock(&self.shared.state).render)
    }

    /// Shows or hides an item of the show scene as the show runner does, for tests
    /// (`State::set_show_scene_item_shown`).
    #[cfg(test)]
    pub(crate) fn set_show_scene_item_shown(
        &self,
        item_id: &jstream_protocol::ItemId,
        visible: bool,
        fade_ms: Option<u32>,
    ) -> Result<(), ProtocolError> {
        let mut wake = Vec::new();
        let result = lock(&self.shared.state)
            .set_show_scene_item_shown(item_id, visible, fade_ms, &mut wake);
        wake_all(wake);
        result
    }

    /// What the preview hub reads for its next picture, for tests: it follows the
    /// program's motion controls as a picture drawn with no output running does.
    #[cfg(test)]
    pub(crate) fn preview_current(&self) -> crate::preview::Current {
        self.shared.current()
    }

    /// The scenes planned for preview streams, for tests.
    #[cfg(test)]
    pub(crate) fn previewed_scenes(&self) -> Vec<SceneId> {
        lock(&self.shared.state)
            .scene_shots
            .keys()
            .cloned()
            .collect()
    }

    /// The sources planned alone for preview streams, for tests.
    #[cfg(test)]
    pub(crate) fn previewed_sources(&self) -> Vec<SourceId> {
        lock(&self.shared.state)
            .source_shots
            .keys()
            .cloned()
            .collect()
    }

    /// How many CLAP filters run on a host's block in the master chain and in each
    /// output tap's chain, for tests.
    #[cfg(test)]
    pub(crate) fn routed_clap_hosted(&self) -> (usize, BTreeMap<OutputId, usize>) {
        lock(&self.shared.state).routing.hosted()
    }

    /// How many master CLAP filters each bus other than the master runs on hosts of its
    /// own, and the bus each output tap reads, for tests.
    #[cfg(test)]
    pub(crate) fn routed_bus_hosted(
        &self,
    ) -> (
        BTreeMap<jstream_protocol::BusId, usize>,
        BTreeMap<OutputId, jstream_protocol::BusId>,
    ) {
        lock(&self.shared.state).routing.bus_hosted()
    }

    /// How the program stage fares with audio source `source_id`, for tests.
    #[cfg(test)]
    pub(crate) fn audio_status(
        &self,
        source_id: &SourceId,
    ) -> Option<crate::audio_sources::AudioStatus> {
        lock(&self.shared.state).audio.status(source_id)
    }

    /// How the program stage fares with bus `bus_id`'s monitor, for tests.
    #[cfg(test)]
    pub(crate) fn monitor_status(
        &self,
        bus_id: &jstream_protocol::BusId,
    ) -> Option<crate::audio_sources::AudioStatus> {
        lock(&self.shared.state).audio.monitor_status(bus_id)
    }

    /// The packets the mixer input of `source_id` has received, for tests.
    #[cfg(test)]
    pub(crate) fn audio_packets(&self, source_id: &SourceId) -> Option<u64> {
        lock(&self.shared.state).audio.packets(source_id)
    }

    /// Audio source `source_id`'s mixer input and its chain's filters, as the program
    /// stage's last pass saw them, for tests.
    #[cfg(test)]
    pub(crate) fn audio_keyed(&self, source_id: &SourceId) -> Option<crate::audio_sources::Keyed> {
        lock(&self.shared.state).audio.keyed(source_id)
    }

    /// The same, as the first pass that recorded `source_id` saw it, for tests.
    #[cfg(test)]
    pub(crate) fn first_audio_keyed(
        &self,
        source_id: &SourceId,
    ) -> Option<crate::audio_sources::Keyed> {
        lock(&self.shared.state).audio.first_keyed(source_id)
    }

    /// Waits until the live sources have built everything asked of them, for tests.
    #[cfg(test)]
    pub(crate) fn settle_sources(&self) -> bool {
        let worker = lock(&self.shared.state).live.worker();
        worker.settled(Duration::from_secs(10))
    }

    /// The scene a show runs to next ([`State::set_upcoming`]), for tests.
    #[cfg(test)]
    pub(crate) fn upcoming(&self) -> Option<String> {
        lock(&self.shared.state)
            .studio
            .upcoming()
            .map(|id| id.as_str().to_owned())
    }

    /// [`State::set_upcoming`], for tests that name it without a show.
    #[cfg(test)]
    pub(crate) fn set_upcoming(&self, scene_id: Option<&str>) -> Result<(), ProtocolError> {
        let scene_id = scene_id.map(SceneId::new);
        lock(&self.shared.state).set_upcoming(scene_id.as_ref())
    }

    /// How many plans of the program mix ran (the cache meters), for tests.
    #[cfg(test)]
    pub(crate) fn plans(&self) -> u64 {
        lock(&self.shared.state).live.meters().plans()
    }

    /// The first pixel of the frame `source_id`'s painter holds now, for tests.
    #[cfg(test)]
    pub(crate) fn painted_pixel(&self, source_id: &str) -> Option<[u8; 4]> {
        lock(&self.shared.state)
            .live
            .painted_pixel(&SourceId::new(source_id))
    }

    /// Whether `source_id`'s live instance rests because no mix draws it (#1071), for
    /// tests; `None` while it has none.
    #[cfg(test)]
    pub(crate) fn resting(&self, source_id: &str) -> Option<bool> {
        lock(&self.shared.state)
            .live
            .resting(&SourceId::new(source_id))
    }

    /// How many times the live sources painted `source_id` (the cache meters), for
    /// tests.
    #[cfg(test)]
    pub(crate) fn paints(&self, source_id: &str) -> u64 {
        let meters = lock(&self.shared.state).live.meters();
        meters.paints(&SourceId::new(source_id))
    }

    /// Forgets every source's size without telling anyone, as if plans had taken new
    /// frames since the last `sync_sizes`, so a test sees which re-plan catches up.
    #[cfg(test)]
    pub(crate) fn forget_sizes(&self) {
        lock(&self.shared.state).sizes.clear();
    }

    /// Hands the first video filter asset back to the engine as if its load had just
    /// finished, through [`LiveHost::install_asset`]. Returns whether there was one.
    #[cfg(test)]
    pub(crate) fn reinstall_asset(&self) -> bool {
        let Some(loaded) = lock(&self.shared.state).live.reload_asset() else {
            return false;
        };
        LiveHost::install_asset(&*self.shared, loaded);
        true
    }

    /// The engine's media clock now, for tests.
    #[cfg(test)]
    pub(crate) fn media_now(&self) -> jstream_media::MediaTime {
        lock(&self.shared.state).live.now()
    }

    /// Runs the live sources on `clock`, for tests that move time by hand.
    #[cfg(test)]
    pub(crate) fn set_source_clock(&self, clock: Arc<dyn jstream_platform::MediaClock>) {
        lock(&self.shared.state).live.set_clock(clock);
    }

    /// Plays `media` sources through `media`, for tests that give no full backends.
    #[cfg(test)]
    pub(crate) fn set_source_media(&self, media: Arc<dyn jstream_platform::MediaDecoders>) {
        let mut state = lock(&self.shared.state);
        let state = &mut *state;
        state.live.set_media(media, state.graph.state());
    }

    /// Re-plans now, so the scenes preview streams show follow streams that a session's
    /// end closed.
    pub(crate) fn replan_previews(&self) {
        self.shared.replan_and_sync();
    }

    /// Re-plans the program mix and each video mix's scene now, as the live sources'
    /// thread does when a frame is due, for tests that move time by hand.
    #[cfg(test)]
    pub(crate) fn replan(&self) {
        self.shared.replan_and_sync();
    }

    /// A `studio.set_rendering` as it is with a GPU context to share
    /// ([`Self::held_rendering`]), whether or not this engine has one.
    #[cfg(test)]
    pub(crate) fn set_rendering_held(
        &self,
        change: jstream_protocol::RenderFeaturesChange,
    ) -> SnapshotReply {
        let client_id = ClientId::new("test");
        let call = Call::Action {
            action: Action::StudioSetRendering { change },
        };
        let audit = self.audit_context(&client_id, &call);
        self.held_rendering(change, audit, &client_id, &RequestId::new("held"))
    }

    /// The 3D rendering switches in force.
    #[cfg(test)]
    pub(crate) fn rendering_features(&self) -> jstream_protocol::RenderFeatures {
        lock(&self.shared.state).live.filter_assets().features()
    }

    /// Holds the snapshot thread's primes until the returned sender is dropped or sent to.
    #[cfg(test)]
    pub(crate) fn hold_primes(&self) -> mpsc::Sender<()> {
        let (go, wait) = mpsc::channel::<()>();
        self.shared.snapshots.then_in_turn(Box::new(move || {
            let _ = wait.recv();
        }));
        go
    }

    /// The scenes a settings patch skipped that the stats tick at `now` marks
    /// ([`State::mark_settings_due`]), taken as [`Self::take_primes`] takes them.
    #[cfg(test)]
    pub(crate) fn take_settings_due(&self, now: Instant) -> Vec<SceneId> {
        let mut state = lock(&self.shared.state);
        state.mark_settings_due(now);
        let (shots, _) = state.take_primes();
        shots.into_iter().map(|(scene_id, _)| scene_id).collect()
    }

    /// The scenes a call would prime now ([`State::take_primes`]), taken.
    #[cfg(test)]
    pub(crate) fn take_primes(&self) -> Vec<SceneId> {
        let (shots, _) = lock(&self.shared.state).take_primes();
        shots.into_iter().map(|(scene_id, _)| scene_id).collect()
    }
}

/// A frame sheet's samples, each read when it is due (`begin` plus its offset). Stops
/// with `internal` if the engine ends, and with the read's error (a scene deleted
/// meanwhile) if one fails.
/// A pause between a `scene.switch_and_watch`'s switch and its sheet's start, for tests:
/// a loaded machine's delay, made on purpose.
#[cfg(test)]
pub(crate) static SHEET_STALL_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// How often a settings patch marks one scene for priming
/// ([`State::prime_scenes_showing`]).
pub(crate) const SETTINGS_PRIME_EVERY: Duration = Duration::from_secs(1);

/// Why a `studio.set_rendering` change is refused (`invalid_argument`), if it is.
fn rendering_refusal(change: &jstream_protocol::RenderFeaturesChange) -> Option<ProtocolError> {
    if let Some(steps) = change.screen_space_steps
        && !jstream_protocol::SCREEN_SPACE_STEPS.contains(&steps)
    {
        return Some(ProtocolError::invalid_argument(
            "screen_space_steps",
            format!(
                "a screen-space reflection takes {:?} steps, not {steps}",
                jstream_protocol::SCREEN_SPACE_STEPS
            ),
        ));
    }
    if let Some(percent) = change.model_resolution
        && percent != 0
        && !jstream_protocol::MODEL_RESOLUTION_RANGE.contains(&percent)
    {
        return Some(ProtocolError::invalid_argument(
            "model_resolution",
            format!(
                "3D models are drawn at 0 (the engine chooses) or {:?} percent, not {percent}",
                jstream_protocol::MODEL_RESOLUTION_RANGE
            ),
        ));
    }
    if let Some(percent) = change.min_model_resolution
        && !jstream_protocol::MODEL_RESOLUTION_RANGE.contains(&percent)
    {
        return Some(ProtocolError::invalid_argument(
            "min_model_resolution",
            format!(
                "the engine lowers 3D models to no less than {:?} percent, not {percent}",
                jstream_protocol::MODEL_RESOLUTION_RANGE
            ),
        ));
    }
    if change.model_post_antialiasing == Some(jstream_protocol::PostAntialiasing::Unknown) {
        return Some(ProtocolError::invalid_argument(
            "model_post_antialiasing",
            "3D models are smoothed with off, fxaa or temporal".to_owned(),
        ));
    }
    if let Some(percent) = change.model_temporal_history
        && !jstream_protocol::TEMPORAL_HISTORY.contains(&percent)
    {
        return Some(ProtocolError::invalid_argument(
            "model_temporal_history",
            format!(
                "the temporal pass keeps {:?} percent of its history, not {percent}",
                jstream_protocol::TEMPORAL_HISTORY
            ),
        ));
    }
    if let Some(samples) = change.model_antialiasing
        && !jstream_protocol::MODEL_ANTIALIASING.contains(&samples)
    {
        return Some(ProtocolError::invalid_argument(
            "model_antialiasing",
            format!(
                "a 3D model's pixel is drawn with {:?} samples, not {samples}",
                jstream_protocol::MODEL_ANTIALIASING
            ),
        ));
    }
    if let Some(size) = change.max_probe_resolution
        && !jstream_protocol::PROBE_RESOLUTIONS.contains(&size)
    {
        return Some(ProtocolError::invalid_argument(
            "max_probe_resolution",
            format!(
                "a probe's faces are {:?} pixels a side, not {size}",
                jstream_protocol::PROBE_RESOLUTIONS
            ),
        ));
    }
    if let Some((field, why)) = change.model_limit_refusal() {
        return Some(ProtocolError::invalid_argument(field, why));
    }
    None
}

fn take_samples(
    shared: &Weak<Shared>,
    strip: &FrameStrip,
    scene_id: Option<&SceneId>,
    begin: Instant,
) -> Result<Vec<frames::Sample>, ProtocolError> {
    // A scene sheet has no render-thread follower. This one measures the same scopes
    // for the sheet's pictures, so an audio modifier hears the mix (#1189). A program
    // sheet uses the published snapshot, whose levels the render thread already set.
    let mut heard = scene_id.map(|_| SceneHearing::default());
    let mut samples = Vec::with_capacity(strip.count as usize);
    let mut taken = None;
    for index in 0..strip.count {
        let due = sample_due(strip, begin, index, taken);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
        taken = Some(Instant::now());
        let shared = shared.upgrade().ok_or_else(|| ProtocolError::Internal {
            reason: "the engine ended while taking the frame sheet".into(),
        })?;
        samples.push(shared.sample(scene_id, heard.as_mut())?);
    }
    Ok(samples)
}

/// When picture `index` is due: `begin` plus its offset, but never sooner than
/// `interval_ms` after the previous picture was `taken`. A sheet that starts late, or
/// falls behind on a loaded machine, keeps its pictures apart rather than taking every
/// overdue one at the same instant, which would show the same frame in each (#1538).
pub(crate) fn sample_due(
    strip: &FrameStrip,
    begin: Instant,
    index: u32,
    taken: Option<Instant>,
) -> Instant {
    let scheduled = begin + Duration::from_millis(strip.offset_ms(index));
    match taken {
        Some(taken) => scheduled.max(taken + Duration::from_millis(u64::from(strip.interval_ms))),
        None => scheduled,
    }
}

/// The envelope a scene frame sheet keeps across its pictures.
#[derive(Default)]
struct SceneHearing {
    follower: crate::reactive::Follower,
    /// Whether the lead step has run. The follower's first step is zero time, which
    /// stays at silence; the lead gives the first picture audio that is already playing.
    primed: bool,
}

/// How far before a picture the first measure steps, so a short attack has time to rise.
const HEAR_LEAD_MS: i64 = 50;

fn hear_scene(hearing: &mut SceneHearing, bindings: &crate::reactive::Bindings, at: MediaTime) {
    if !hearing.primed {
        if let Some(earlier) = earlier_by(at, HEAR_LEAD_MS) {
            hearing.follower.follow(bindings, earlier);
        }
        hearing.primed = true;
    }
    hearing.follower.follow(bindings, at);
}

/// `at` minus `ms` milliseconds, or `None` when that instant is not in `at`'s time base.
fn earlier_by(at: MediaTime, ms: i64) -> Option<MediaTime> {
    let lead = MediaTime::new(ms, Timebase::MILLIS)
        .rescale(at.timebase(), Rounding::Down)
        .ok()?;
    at.checked_sub(lead).ok()
}

impl Shared {
    /// What `video.snapshot` would draw now, for a frame sheet: the program mix's
    /// published render snapshot, or `scene_id`'s scene planned alone as its preview
    /// stream plans it, with the live values, `rev` and the media clock's time, all
    /// read under the collection lock. `heard` follows a scene sheet's audio modifiers
    /// (#1189); a program sheet passes `None` and keeps the render thread's levels.
    /// `not_found` for a scene not in the collection.
    fn sample(
        &self,
        scene_id: Option<&SceneId>,
        heard: Option<&mut SceneHearing>,
    ) -> Result<frames::Sample, ProtocolError> {
        let mut state = lock(&self.state);
        let snapshot = match scene_id {
            None => state.render.load(),
            Some(scene_id) => {
                let shot =
                    state
                        .plan_scene_alone(scene_id)
                        .ok_or_else(|| ProtocolError::NotFound {
                            entity: EntityKind::Scene,
                            id: scene_id.to_string(),
                        })?;
                if let Some(heard) = heard {
                    hear_scene(heard, shot.audio(), state.live.now());
                }
                RenderSnapshot::following(None, shot)
            }
        };
        Ok(frames::Sample {
            pinned: snapshot.shot().pin(),
            snapshot,
            live: state.render.load_live(),
            rev: state.graph.rev(),
            at: state.live.now(),
        })
    }
}

/// What [`Engine::execute`] produced: an answer, or a snapshot still being drawn.
pub(crate) enum Executed {
    /// Boxed: a `state.get` result is large, and the snapshot case is small.
    Ready(Box<Result<CallResult, ProtocolError>>),
    /// `video.snapshot`, `video.frames` or `scene.switch_and_watch`, answered by the
    /// snapshot thread, and the call's `command` span.
    Pending(SnapshotReply, tracing::Span),
}

/// Settles an output in `state` when dropped, including during an unwind.
struct SettleOnDrop<'a> {
    engine: &'a Engine,
    output_id: &'a OutputId,
    state: OutputState,
}

impl Drop for SettleOnDrop<'_> {
    fn drop(&mut self) {
        self.engine.settle(self.output_id, self.state);
    }
}

/// Which encoder sessions `output_id` shares: the video mix it shows with that mix's
/// size and rate now, its profile with that profile's encoding now, and the output
/// itself when it has its own video chain, so it shares with no one. An
/// output with no mix, or one the host declared, gets the program at the program
/// stage's size and base rate; one with no profile the engine's default, or a recording
/// with none `fallback`, the last recording's encoding.
pub(crate) fn encode_key(
    graph: &Graph,
    output_id: &OutputId,
    fallback: EncoderProfile,
) -> EncodeKey {
    let state = graph.state();
    let output = state.output(output_id);
    let profile_id = output.and_then(|output| output.encoder_profile()).cloned();
    let recording = output.is_some_and(|output| matches!(output.kind(), OutputKind::Record { .. }));
    let casting = output.is_some_and(|output| matches!(output.kind(), OutputKind::Cast { .. }));
    let profile = if recording && profile_id.is_none() {
        fallback
    } else if casting && profile_id.is_none() {
        crate::cast::DEFAULT_PROFILE
    } else {
        state
            .encoding_of(output_id)
            .unwrap_or(EncoderProfile::DEFAULT)
    };
    let mix = output
        .and_then(|output| crate::snapshot::shown_mix(state, output))
        .and_then(|id| state.video_mix(&id))
        .map_or(MixKey::PROGRAM, |mix| {
            let spec = mix.mix();
            MixKey {
                mix: Some(mix.id().clone()),
                // The graph keeps every resolution in range, so this is never `None`.
                size: jstream_media::FrameSize::new(spec.resolution.width, spec.resolution.height)
                    .ok(),
                divisor: spec.fps_divisor,
                owner: None,
            }
        });
    let owner = output
        .filter(|output| output.has_video_chain())
        .map(|_| output_id.clone());
    (MixKey { owner, ..mix }, profile_id, profile)
}

/// Whether `output_id` starts with its own audio encode, from a tap on its bus: it has
/// an audio chain, even one whose filters are all off, so switching one on
/// later changes nothing but the chain, or it carries a bus other than the master. A
/// chain added to a running output, or another bus chosen, takes effect at its next
/// start.
fn encodes_own_audio(graph: &Graph, output_id: &OutputId) -> bool {
    graph.state().output(output_id).is_some_and(|output| {
        !output.filters().chain(FilterChain::Audio).is_empty() || !output.audio_bus().is_master()
    })
}

/// Where an output the engine sends to itself goes, rather than to a publish target
/// the host opens.
enum OwnTarget {
    /// A recording, to this file.
    Record(PathBuf),
    /// A folder recording, into the folder its `path` names: empty for the
    /// engine's own.
    RecordInto(String),
    /// The virtual camera, at the canvas size.
    Vcam(FrameSize),
    /// A cast to the device with this ID.
    Cast(String),
}

/// The collection's canvas, width and height.
fn canvas_size(graph: &Graph) -> (u32, u32) {
    let canvas = graph.state().canvas();
    (canvas.width, canvas.height)
}

/// Where a recording output in the collection records to, or the size a virtual camera
/// runs at. `None` when the output needs a publish target (or is not in the
/// collection).
fn own_target(graph: &Graph, output_id: &OutputId) -> Option<OwnTarget> {
    match graph.state().output(output_id)?.kind() {
        OutputKind::Record {
            path,
            container: RecordContainer::Mp4,
            folder: false,
        } => Some(OwnTarget::Record(PathBuf::from(path))),
        OutputKind::Record {
            path,
            container: RecordContainer::Mp4,
            folder: true,
        } => Some(OwnTarget::RecordInto(path.clone())),
        OutputKind::Cast { device_id, .. } => Some(OwnTarget::Cast(device_id.clone())),
        OutputKind::VirtualCam => {
            let canvas = graph.state().canvas();
            // The graph keeps both sides above zero, so this always succeeds.
            FrameSize::new(canvas.width, canvas.height)
                .ok()
                .map(OwnTarget::Vcam)
        }
        _ => None,
    }
}

/// The broadcast a `youtube` output in the collection sends to, or `None` when the
/// output has another target (or is not in the collection).
fn youtube_broadcast(graph: &Graph, output_id: &OutputId) -> Option<String> {
    match graph.state().output(output_id)?.kind() {
        OutputKind::Rtmp {
            target: RtmpTarget::YouTube { broadcast_id },
        } => Some(broadcast_id.clone()),
        _ => None,
    }
}

/// Where a start sends its output: a one-shot publish target the host set, the opener
/// it calls once the locks are released, a recording file, the virtual camera, or a
/// YouTube broadcast.
enum Target {
    Ready(Box<dyn LivePublish>),
    Open(OpenPublish),
    Record(PathBuf),
    /// A folder recording: a new file in this folder, named when it opens.
    RecordInto(PathBuf),
    Vcam(VcamOut, FrameSize),
    /// A cast: the device is found and the cast opened when it opens.
    Cast {
        device_id: String,
        open: crate::cast::OpenFn,
    },
    /// A `youtube` output: the ingest is read from the Live API when it opens.
    YouTube {
        broadcast_id: String,
        youtube: Arc<Youtube>,
    },
}

/// The stream a started `youtube` output sends to, whose health the engine polls.
struct HealthTarget {
    youtube: Arc<Youtube>,
    broadcast_id: String,
    stream_id: String,
}

/// A start's opened target: a stream the output thread muxes, or the virtual camera.
enum Opened {
    Muxed(Destination),
    Vcam(VcamOut, FrameSize),
}

impl Target {
    /// Puts a one-shot target back for the next start, when this one refused
    /// before `starting`. An opener was never taken out of the host. The virtual
    /// camera's sink goes back to the host when its [`VcamOut`] drops.
    fn give_back(self, host: &MediaHost) {
        if let Target::Ready(publish) = self {
            *lock(&host.publish) = Some(publish);
        }
    }

    /// Where to send the output, and for a `youtube` output the stream to watch. Runs
    /// the opener, or reads the YouTube ingest and connects, outside the engine's locks.
    /// A recording's file is opened by `launch`, once the frame size is known.
    fn open(self, output_id: &OutputId) -> Result<(Opened, Option<HealthTarget>), String> {
        match self {
            Target::Ready(publish) => Ok((Opened::Muxed(Destination::Publish(publish)), None)),
            Target::Open(open) => open(output_id)
                .map(|publish| (Opened::Muxed(Destination::Publish(publish)), None))
                .map_err(|err| format!("opening the publish target: {err}")),
            Target::Record(path) => Ok((Opened::Muxed(Destination::Record(path)), None)),
            Target::RecordInto(folder) => {
                let stamp = crate::recordings::stamp_now();
                let path = jstream_outputs::record::new_recording_in(&folder, &stamp, "mp4")
                    .map_err(|err| {
                        format!(
                            "making a new recording in the folder `{}`: {err}",
                            folder.display()
                        )
                    })?;
                tracing::info!(path = %path.display(), "a new recording in the output's folder");
                Ok((Opened::Muxed(Destination::Record(path)), None))
            }
            Target::Vcam(vcam, canvas) => Ok((Opened::Vcam(vcam, canvas), None)),
            Target::Cast { device_id, open } => open(&device_id, "JStream")
                .map(|dest| (Opened::Muxed(Destination::Cast(dest)), None)),
            Target::YouTube {
                broadcast_id,
                youtube,
            } => {
                let ingest = youtube.ingest(&broadcast_id)?;
                let publish = youtube
                    .connect(&ingest)
                    .map_err(|err| format!("connecting to YouTube's ingest: {err}"))?;
                Ok((
                    Opened::Muxed(Destination::Publish(publish)),
                    Some(HealthTarget {
                        youtube,
                        broadcast_id,
                        stream_id: ingest.stream_id,
                    }),
                ))
            }
        }
    }
}

enum StartOutcome {
    Active,
    /// Stop won. Any threads `launch` opened are dropped before the in-flight
    /// generation is cleared, so stop can settle `stopped`.
    Cancelled(Option<Running>),
    Failed(Option<Running>, ProtocolError),
}

/// Clears `pending` on drop unless the start already settled.
struct Inflight {
    host: Arc<MediaHost>,
    generation: u64,
    armed: bool,
}

impl Drop for Inflight {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut gate = lock(&self.host.gate);
        if gate
            .pending
            .as_ref()
            .is_some_and(|pending| pending.generation == self.generation)
        {
            gate.pending = None;
            self.host.gate_cv.notify_all();
        }
    }
}

fn abandon_start(
    state: &mut State,
    gate: &mut Gate,
    inflight: &mut Inflight,
    output_id: &OutputId,
    err: &ProtocolError,
    wake: &mut Vec<Waker>,
) {
    gate.pending = None;
    inflight.armed = false;
    inflight.host.gate_cv.notify_all();
    fail_output(state, output_id, Some(&start_failure(err)), wake);
}

/// Follows the pipeline until it fails: a lost publish link settles `reconnecting`,
/// a regained one `active`, and a fatal error `failed`, which ends the watch. A
/// disconnected channel is a clean stop.
///
/// The pointers are weak, so this thread does not keep the engine alive. Dropping
/// the last [`Engine`] drops [`MediaHost`], which joins the pipeline and then this
/// thread. Each event upgrades the pointers only long enough to settle.
fn watch_publish(
    shared: Weak<Shared>,
    host: Weak<MediaHost>,
    output_id: OutputId,
    generation: u64,
    fail_rx: Receiver<PipelineEvent>,
) {
    loop {
        let Ok(event) = fail_rx.recv() else {
            return;
        };
        let (Some(shared), Some(host)) = (shared.upgrade(), host.upgrade()) else {
            return;
        };
        match event {
            PipelineEvent::Failed(reason) => {
                publish_failed(&shared, &host, &output_id, generation, &reason);
                return;
            }
            PipelineEvent::LinkDown => link_changed(
                &shared,
                &host,
                &output_id,
                generation,
                [OutputState::Active, OutputState::Reconnecting],
            ),
            PipelineEvent::LinkUp => link_changed(
                &shared,
                &host,
                &output_id,
                generation,
                [OutputState::Reconnecting, OutputState::Active],
            ),
        }
    }
}

/// Whether `output_id`'s running pipeline is the one `generation` started.
fn is_ours(gate: &Gate, output_id: &OutputId, generation: u64) -> bool {
    gate.running.get(output_id).is_some_and(|running| {
        running.output_id() == output_id && running.generation() == generation
    })
}

/// Settles `to` if the output is still this pipeline's and in `from`. A stop that
/// has taken the pipeline, or a state the output has already left, wins.
fn link_changed(
    shared: &Shared,
    host: &MediaHost,
    output_id: &OutputId,
    generation: u64,
    [from, to]: [OutputState; 2],
) {
    let mut wake = Vec::new();
    let settled = {
        let mut state = lock(&shared.state);
        let gate = lock(&host.gate);
        let settle = is_ours(&gate, output_id, generation)
            && state.outputs.state(output_id).ok() == Some(from);
        if settle {
            state.outputs.settle(output_id, to);
            emit_output(&mut state, output_id, to, &mut wake);
        }
        settle
    };
    if settled && to == OutputState::Reconnecting {
        tracing::warn!(output_id = %output_id, "publish link lost; reconnecting");
    } else if settled {
        tracing::info!(output_id = %output_id, "publish link restored");
    }
    wake_all(wake);
}

/// Settles `failed` and joins the pipeline, outside the locks.
fn publish_failed(
    shared: &Shared,
    host: &Arc<MediaHost>,
    output_id: &OutputId,
    generation: u64,
    reason: &str,
) {
    tracing::error!(output_id = %output_id, error = %reason, "publish failed");
    let mut wake = Vec::new();
    let running = {
        let mut state = lock(&shared.state);
        let mut gate = lock(&host.gate);
        let ours = is_ours(&gate, output_id, generation);
        let live = matches!(
            state.outputs.state(output_id),
            Ok(OutputState::Active | OutputState::Reconnecting)
        );
        if ours && live {
            fail_output(&mut state, output_id, Some(reason), &mut wake);
            // The join happens below, outside the locks. A new start waits until
            // `draining` clears so it does not open devices over this teardown.
            let running = gate.running.remove(output_id);
            match &running {
                Some(running) => gate.drain(output_id, running),
                None => gate.draining += 1,
            }
            // Detach this watcher. `JoinHandle`'s drop does not join, so the
            // thread can go on to drop `Running` without joining itself.
            drop(gate.watchers.remove(output_id));
            running
        } else {
            None
        }
    };
    // `pipeline` is bound after the guard. On the normal path it is dropped
    // first, and an unwind (`wake_all`, or the join itself) drops it first too,
    // so `draining` clears only after the join.
    let _clear_drain = ClearDrain::arm(Arc::clone(host), running.as_ref());
    let pipeline = running;
    wake_all(wake);
    drop(pipeline);
}

/// Undoes `Gate::drain` after the pipeline has been joined, including when that join
/// unwinds: clears `draining`, and stops counting its hardware session as held.
struct ClearDrain {
    host: Arc<MediaHost>,
    armed: bool,
    session: Option<Weak<Encoders>>,
}

impl ClearDrain {
    /// Armed when there is a pipeline to join.
    fn arm(host: Arc<MediaHost>, running: Option<&Running>) -> Self {
        Self {
            host,
            armed: running.is_some(),
            session: running.and_then(Running::encoders).map(Arc::downgrade),
        }
    }
}

impl Drop for ClearDrain {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut gate = lock(&self.host.gate);
        gate.drained(self.session.as_ref());
        self.host.gate_cv.notify_all();
    }
}

fn already_running(output_id: &OutputId) -> ProtocolError {
    ProtocolError::ActionFailed {
        reason: format!("output `{output_id}` is already running"),
    }
}

fn emit_output(state: &mut State, output_id: &OutputId, step: OutputState, wake: &mut Vec<Waker>) {
    state.subscribers.emit(
        &Event::OutputStateChanged {
            output_id: output_id.clone(),
            state: step,
            recording_file: None,
            reason: None,
        },
        wake,
    );
}

/// Settles `failed` and says so, with why when there is a reason.
fn fail_output(
    state: &mut State,
    output_id: &OutputId,
    reason: Option<&str>,
    wake: &mut Vec<Waker>,
) {
    let reason = state.outputs.fail(output_id, reason);
    state.subscribers.emit(
        &Event::OutputStateChanged {
            output_id: output_id.clone(),
            state: OutputState::Failed,
            recording_file: None,
            reason,
        },
        wake,
    );
}

/// What a failed start's error says, as its `output.state_changed` carries it.
fn start_failure(err: &ProtocolError) -> String {
    match err {
        ProtocolError::ActionFailed { reason }
        | ProtocolError::HardwareSessionLimit { reason, .. } => reason.clone(),
        other => other.to_string(),
    }
}

/// [`Engine::use_gpu`] and its undo.
fn set_gpu(shared: &Shared, context: Option<&GpuContext>) {
    let mut wake = Vec::new();
    {
        let mut state = lock(&shared.state);
        state.live.use_gpu(context);
        state.publish_render();
        state.sync_sizes(&mut wake);
        state.feed_pages();
    }
    wake_all(wake);
    flush_warm(shared);
}

/// The warm scenes' primes and the time they were planned at.
type WarmPrimes = (
    Vec<(SceneId, crate::warm_ready::Print, snapshot::Shot)>,
    MediaTime,
);

/// Queues the primes the warm scenes asked for ([`State::sync_warm`]) on the snapshot
/// thread, with the collection lock released: each says when it is drawn, and its
/// scene may then be ready.
fn flush_warm(shared: &Shared) {
    let (primes, weak) = {
        let mut state = lock(&shared.state);
        (state.take_warm_primes(), state.shared.clone())
    };
    let (primes, at) = primes;
    for (scene_id, print, shot) in primes {
        let weak = weak.clone();
        let id = scene_id.clone();
        shared.snapshots.prime_scene_then(
            shot,
            at,
            scene_id,
            Box::new(move || warm_primed(&weak, &id, print)),
        );
    }
}

/// A warm scene's prime of `print` was drawn, or let go of: the scene may be ready,
/// which `studio.warm_changed` reports, and anything it changed meanwhile is drawn
/// ahead next. On the snapshot thread, with no lock of its own held.
fn warm_primed(shared: &Weak<Shared>, scene_id: &SceneId, print: crate::warm_ready::Print) {
    let Some(shared) = shared.upgrade() else {
        return;
    };
    let mut wake = Vec::new();
    {
        let mut state = lock(&shared.state);
        state.warm_ready.primed(scene_id, print);
        state.sync_warm(&mut wake);
    }
    wake_all(wake);
    flush_warm(&shared);
}

fn emit_sampled(shared: &Shared, ledger: &Mutex<DropLedger>) {
    let sampled = drops::lock_ledger(ledger).sample();
    // Read before the collection lock: the CPU and GPU readers make system calls.
    let cpu = shared.load.cpu_time();
    let gpu = shared.load.gpu_busy();
    // And the outputs' meters, whose lock is never taken with the collection's.
    let outputs = lock(&shared.output_meters).sample(Instant::now());
    // A profile reading too, whose locks are its own.
    let inputs = drops::lock_ledger(ledger).input_totals();
    shared.profile.sample(cpu, inputs);
    let mut wake = Vec::new();
    {
        let mut state = lock(&shared.state);
        let load = shared.load.load(state.render.drawn(), cpu, gpu);
        state.emit_stats(sampled, load, outputs, &mut wake);
        // A running source can stop showing with no plan to notice (a page that didn't
        // load, a file that stopped decoding: `Source::failure`), so each tick also
        // brings `source.sizes` up to date. Sends nothing when nothing changed.
        state.sync_sizes(&mut wake);
    }
    for waker in wake {
        waker.wake();
    }
    prime_settings_due(shared, Instant::now());
}

/// Primes the scenes a settings patch skipped whose second is up
/// ([`State::mark_settings_due`]), with the collection lock released, as a call's primes
/// are. Without a context to share they wait in [`State::to_prime`] for a call that has
/// one.
fn prime_settings_due(shared: &Shared, now: Instant) {
    let lends = shared.gpu.lends();
    let mut wake = Vec::new();
    let primes = {
        let mut state = lock(&shared.state);
        if !state.mark_settings_due(now) || !lends {
            return;
        }
        let primes = state.take_primes();
        // A warm scene it touched waits for a prime of its own.
        state.sync_warm(&mut wake);
        primes
    };
    wake_all(wake);
    let (primes, at) = primes;
    for (scene_id, shot) in primes {
        shared.snapshots.prime_scene(shot, at, Some(scene_id));
    }
    flush_warm(shared);
}

/// The idle heartbeat ([`Engine::start_stats_heartbeat`]): about once a second, a
/// `stats.tick` unless a program stage's sampler runs, until the engine is gone.
fn stats_heartbeat(shared: &Weak<Shared>, ledger: &Weak<Mutex<DropLedger>>) {
    loop {
        thread::sleep(Duration::from_secs(1));
        let (Some(shared), Some(ledger)) = (shared.upgrade(), ledger.upgrade()) else {
            return;
        };
        if !shared.load.ticking() {
            emit_sampled(&shared, &ledger);
        }
    }
}

/// Wakes every 100 ms so a stop joins promptly, emits `meters.tick` on each wake, and
/// `stats.tick` once those waits add up to a second.
fn stats_ticker(shared: Arc<Shared>, ledger: Arc<Mutex<DropLedger>>, stop: Arc<AtomicBool>) {
    shared.load.ticker_started();
    let mut waited_ms = 0u32;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(100));
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let mut wake = Vec::new();
        lock(&shared.state).emit_meters(&mut wake);
        wake_all(wake);
        waited_ms += 100;
        if waited_ms < 1_000 {
            continue;
        }
        waited_ms = 0;
        emit_sampled(&shared, &ledger);
    }
    shared.load.ticker_ended();
}

/// A source's size as `source.sizes` reports it: its frame's size, the depth of a source
/// with depth, and a 3D model's named objects ([`crate::snapshot::Objects`]).
type Known = (FrameSize, Option<u32>, Option<crate::snapshot::Objects>);

/// `objects` as `source.sizes` lists them (protocol 0.198): each box in fractions of
/// the model's whole box, which the size and depth beside it scale. Empty for a model
/// with none.
pub(crate) fn model_objects(objects: &Option<crate::snapshot::Objects>) -> Vec<ModelObject> {
    let Some((whole, objects, _)) = objects else {
        return Vec::new();
    };
    let at = |value: f32, axis: usize| {
        let span = whole.max[axis] - whole.min[axis];
        if span > 0.0 {
            ((value - whole.min[axis]) / span).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    objects
        .iter()
        .map(|object| ModelObject {
            name: object.name.clone(),
            min: [0, 1, 2].map(|axis| at(object.bounds.min[axis], axis)),
            max: [0, 1, 2].map(|axis| at(object.bounds.max[axis], axis)),
        })
        .collect()
}

/// A model's materials' textures as `source.sizes` lists them (protocol 0.222). Empty for a
/// model with none.
pub(crate) fn model_textures(
    objects: &Option<crate::snapshot::Objects>,
) -> Vec<jstream_protocol::MaterialTexture> {
    objects
        .as_ref()
        .map(|(_, _, textures)| textures.to_vec())
        .unwrap_or_default()
}

/// A frame size as the protocol reports it.
fn pixel_size(size: FrameSize) -> PixelSize {
    PixelSize {
        width: size.width(),
        height: size.height(),
    }
}

fn wake_all(wake: Vec<Waker>) {
    for waker in wake {
        waker.wake();
    }
}

/// The name a `command` span carries: `batch`, or the action's or query's own name.
fn command_name(call: &Call) -> &'static str {
    match call {
        Call::Batch(_) => "batch",
        Call::Action { action } => action.name(),
        Call::Query { query } => query.name(),
        Call::History(history) => history.op.name(),
        _ => "unknown",
    }
}

/// The captures and sources of the scenes the studio keeps warm, planned
/// again only when the collection's revision, its placed keyframes (which are no
/// revision), the warm scenes or a running source changed: a plan of the
/// program mix, which may run every frame, rarely has to plan them. The GPU-byte limit
/// is applied to what was planned on every update, since the sizes it reads
/// change without a new plan.
#[derive(Default)]
struct WarmCaptures {
    /// What `planned` was planned at.
    of: Option<WarmKey>,
    /// What each scene the count picked draws, in the studio's warm order.
    planned: Vec<WarmScene>,
    /// Which of `planned` the GPU-byte limit keeps warm, as `captures` and `sources`
    /// were gathered.
    kept: Vec<bool>,
    captures: Arc<BTreeSet<CaptureKey>>,
    /// The video devices the collection's `webcam` sources keep open (`keep_open`),
    /// planned with the warm scenes and run with their captures whatever is shown, so a
    /// webcam or capture card is open from the moment the project opens ([`held_devices`]).
    held: BTreeSet<CaptureKey>,
    /// Every source the warm scenes draw, which the live sources keep from resting.
    sources: BTreeSet<SourceId>,
    /// The 3D models those sources show now, which the program stage keeps uploaded.
    models: Arc<crate::runtime::WarmModels>,
    /// The size each source's frame last had, so a source that stopped or rests is
    /// still estimated at it.
    seen: BTreeMap<SourceId, [u32; 2]>,
    /// What each of `planned` is estimated to hold, for `profile.get`'s `warm`.
    report: Vec<jstream_protocol::WarmSceneProfile>,
}

/// What one scene the warm count picked draws, as [`WarmCaptures`] planned it.
struct WarmScene {
    id: SceneId,
    captures: BTreeSet<CaptureKey>,
    /// The sources it draws, nested scenes' included, each once, in the order it
    /// reached them.
    sources: Vec<SourceId>,
}

/// What [`WarmCaptures::update`] reads besides the plan: the GPU-byte limit and the
/// sizes its estimate is made from.
struct WarmLimit<'a> {
    /// The limit in bytes, `None` for none.
    bytes: Option<u64>,
    /// The Preview scene, which no limit leaves cold.
    preview: Option<&'a SceneId>,
    /// The scene a show runs to next, which no limit leaves cold either.
    upcoming: Option<&'a SceneId>,
    /// The scenes `scene.warm` warmed, which no limit leaves cold.
    requested: &'a [SceneId],
    /// The frames stored with `set_source_frame`.
    frames: &'a BTreeMap<SourceId, Frame>,
}

/// The revision, the warm scenes, the live sources' installs and the placed keyframes
/// [`WarmCaptures`] planned at.
type WarmKey = (Rev, Vec<SceneId>, u64, BTreeMap<SceneId, SceneId>);

/// The bytes one RGBA8 frame of `size` holds.
fn frame_bytes([width, height]: [u32; 2]) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

/// The bytes a reflection probe source's capture holds in a scene
/// that captures it, or `None` for any other source: its panorama, four faces by two,
/// and its six faces, each a half-float RGBA layer, at the face size its `resolution`
/// sets as `features` caps it.
fn probe_bytes(
    graph: &Graph,
    features: jstream_protocol::RenderFeatures,
    id: &SourceId,
) -> Option<u64> {
    if !features.reflection_probes {
        return None;
    }
    let source = graph.state().source(id)?;
    let jstream_protocol::SourceKind::Builtin { kind } = source.kind() else {
        return None;
    };
    if kind != "reflection_probe" {
        return None;
    }
    let face = source
        .settings()
        .get("resolution")
        .and_then(serde_json::Value::as_str)
        .and_then(|size| size.parse::<u32>().ok())
        .unwrap_or(256);
    let face = u64::from(features.probe_face(face));
    // 8 + 6 faces' worth of texels, 8 bytes each.
    Some(face * face * 14 * 8)
}

/// The captures of the video devices `graph`'s `webcam` sources keep open (`keep_open`,
/// on by default), as the running sources of `live` capture them: each device once, since
/// a device opens once. A device whose sources ask it for different formats is left out,
/// so a capture held in one format never switches the shared device (#1265) away from the
/// format a shown source asked for; it opens as it is shown, as before.
fn held_devices(graph: &Graph, live: &LiveSources) -> BTreeSet<CaptureKey> {
    // Per device: the one capture its sources share, and whether one keeps it open;
    // `None` once two of them differ.
    let mut devices: BTreeMap<Option<String>, Option<(CaptureKey, bool)>> = BTreeMap::new();
    for source in graph.state().sources() {
        let jstream_protocol::SourceKind::Builtin { kind } = source.kind() else {
            continue;
        };
        let Some(keep) = jstream_sources::webcam_keeps_open(kind, source.settings()) else {
            continue;
        };
        let Some(key) = live.capture_key(source.id()) else {
            continue;
        };
        let jstream_sources::CaptureSpec::Device(device, _) = &key.spec else {
            continue;
        };
        let entry = devices
            .entry(device.clone())
            .or_insert_with(|| Some((key.clone(), false)));
        match entry {
            Some((held, kept)) if *held == key => *kept |= keep,
            _ => *entry = None,
        }
    }
    devices
        .into_values()
        .flatten()
        .filter_map(|(key, keep)| keep.then_some(key))
        .collect()
}

impl WarmCaptures {
    /// The captures of `scenes` in `graph`, as the running sources of `live` capture
    /// them, and the sources they draw, planned again when what they depend on changed,
    /// less the scenes `limit` leaves cold. Only the captures are looked up, so the plan
    /// reaches no source and makes none shown or heard; the sources it asks
    /// for are noted.
    fn update(
        &mut self,
        graph: &Graph,
        scenes: Vec<SceneId>,
        live: &LiveSources,
        assets: &crate::filter_assets::FilterAssets,
        limit: &WarmLimit<'_>,
    ) -> &Arc<BTreeSet<CaptureKey>> {
        let fresh = self
            .of
            .as_ref()
            .is_some_and(|(rev, warm, installs, placed)| {
                *rev == graph.rev()
                    && *warm == scenes
                    && *installs == live.installs()
                    && placed == graph.placed_keyframes()
            });
        if !fresh {
            self.plan(graph, scenes, live, assets);
        }
        let kept = self.trim(graph, live, limit);
        if !fresh || kept != self.kept {
            let mut captures = self.held.clone();
            let mut sources = BTreeSet::new();
            for (scene, _) in self.planned.iter().zip(&kept).filter(|(_, kept)| **kept) {
                captures.extend(scene.captures.iter().cloned());
                sources.extend(scene.sources.iter().cloned());
            }
            if *self.captures != captures {
                self.captures = Arc::new(captures);
            }
            self.sources = sources;
            self.kept = kept;
        }
        // A model changes with its source's settings, with no new plan of the warm
        // scenes: looked at on every update, and replaced only when one changed.
        let shown = || {
            self.sources
                .iter()
                .filter_map(|id| Some((id, live.model(id)?)))
        };
        let same = shown().count() == self.models.len()
            && shown().all(|(id, model)| {
                self.models
                    .get(id)
                    .is_some_and(|held| held.version() == model.version())
            });
        if !same {
            self.models = Arc::new(shown().map(|(id, model)| (id.clone(), model)).collect());
        }
        &self.captures
    }

    /// The 3D models the warm scenes' sources show, as the last [`Self::update`] found
    /// them.
    fn models(&self) -> &Arc<crate::runtime::WarmModels> {
        &self.models
    }

    /// Plans what each of `scenes` draws.
    fn plan(
        &mut self,
        graph: &Graph,
        scenes: Vec<SceneId>,
        live: &LiveSources,
        assets: &crate::filter_assets::FilterAssets,
    ) {
        let key = (
            graph.rev(),
            scenes,
            live.installs(),
            graph.placed_keyframes().clone(),
        );
        // A scene that draws nothing asks for the primary display, which only an
        // output without a program scene shows.
        let primary = CaptureKey::primary();
        self.planned = key
            .1
            .iter()
            .filter(|scene_id| graph.state().scene(scene_id).is_some())
            .map(|scene_id| {
                let mut sources = Vec::new();
                let planning = snapshot::plan_scene(
                    graph,
                    scene_id,
                    &mut |id| {
                        if !sources.contains(id) {
                            sources.push(id.clone());
                        }
                        live.capture_key(id).map(Look::Capture)
                    },
                    assets,
                );
                let captures = planning
                    .shot
                    .captures()
                    .iter()
                    .filter(|capture| **capture != primary)
                    .cloned()
                    .collect();
                WarmScene {
                    id: scene_id.clone(),
                    captures,
                    sources,
                }
            })
            .collect();
        self.seen.retain(|id, _| graph.state().source(id).is_some());
        self.held = held_devices(graph, live);
        self.of = Some(key);
    }

    /// Which planned scenes `limit` keeps warm, with the report
    /// of what each is estimated to hold.
    fn trim(&mut self, graph: &Graph, live: &LiveSources, limit: &WarmLimit<'_>) -> Vec<bool> {
        let canvas = graph.state().canvas();
        let mut counted = BTreeSet::new();
        let mut total = 0u64;
        let mut full = false;
        let mut kept = Vec::with_capacity(self.planned.len());
        let mut report = Vec::with_capacity(self.planned.len());
        let features = live.filter_assets().features();
        for scene in &self.planned {
            // Only a scene whose surfaces reflect captures its probes (a keyframe scene
            // goes by its parent).
            let reflective = graph.state().scene(&scene.id).is_some_and(|shown| {
                shown
                    .variant_of()
                    .and_then(|parent| graph.state().scene(parent))
                    .unwrap_or(shown)
                    .options()
                    .reflections
            });
            let mut bytes = 0u64;
            let mut new = Vec::new();
            for id in &scene.sources {
                // A source a mix draws anyway, or a warm scene before it, costs nothing
                // more.
                if live.reached(id) || counted.contains(id) {
                    continue;
                }
                new.push(id);
                let size = limit
                    .frames
                    .get(id)
                    .map(Frame::pixel_size)
                    .or_else(|| live.size(id).map(|size| [size.width(), size.height()]));
                let size = match size {
                    Some(size) => {
                        self.seen.insert(id.clone(), size);
                        size
                    }
                    None => self
                        .seen
                        .get(id)
                        .copied()
                        .unwrap_or([canvas.width, canvas.height]),
                };
                bytes = bytes.saturating_add(frame_bytes(size));
                // A probe also holds its capture.
                if let Some(capture) = probe_bytes(graph, features, id).filter(|_| reflective) {
                    bytes = bytes.saturating_add(capture);
                }
            }
            let preview = limit.preview == Some(&scene.id)
                || limit.upcoming == Some(&scene.id)
                || limit.requested.contains(&scene.id);
            if !preview
                && limit
                    .bytes
                    .is_some_and(|most| total.saturating_add(bytes) > most)
            {
                // The budget evicts from the bottom: this scene and every
                // one after it.
                full = true;
            }
            let cold = full && !preview;
            if !cold {
                total = total.saturating_add(bytes);
                counted.extend(new);
            }
            kept.push(!cold);
            report.push(jstream_protocol::WarmSceneProfile {
                scene_id: scene.id.clone(),
                gpu_bytes: bytes,
                cold,
            });
        }
        if self.report != report {
            self.report = report;
        }
        kept
    }

    /// The sources `scene_id` draws, nested scenes' included, as last planned: empty
    /// for a scene the count didn't pick.
    fn sources_of(&self, scene_id: &SceneId) -> &[SourceId] {
        self.planned
            .iter()
            .find(|scene| scene.id == *scene_id)
            .map_or(&[], |scene| &scene.sources)
    }

    /// Whether the GPU-byte limit left `scene_id` cold at the last update.
    fn cold(&self, scene_id: &SceneId) -> bool {
        self.report
            .iter()
            .any(|scene| scene.scene_id == *scene_id && scene.cold)
    }

    /// The sources the warm scenes draw, as last planned and trimmed.
    fn sources(&self) -> &BTreeSet<SourceId> {
        &self.sources
    }

    /// What each scene the warm count picked is estimated to hold, for `profile.get`.
    fn report(&self) -> &[jstream_protocol::WarmSceneProfile] {
        &self.report
    }
}

/// Everything the engine knows.
#[derive(Default)]
struct State {
    /// The collection and its `rev`. Only `Graph::apply` changes the collection.
    /// Switched keyframes are runtime state on the same graph
    /// ([`Graph::place_keyframe`](jstream_graph::Graph::place_keyframe)):
    /// not a revision, and `apply` keeps them.
    graph: Graph,
    /// The effect-pack kinds quarantined after a GPU device loss (#349), which
    /// `kind.list` marks.
    quarantined: BTreeSet<String>,
    /// The last effect-pack update installed ([`crate::effect_packs::Update::seq`]).
    effects_seq: u64,
    outputs: Outputs,
    /// The result of each batch, undo or redo applied with an idempotency key, per
    /// client: batches and history calls share a client's keys. Kept for the
    /// engine's lifetime: how long to remember keys is protocol open question 6.
    applied: BTreeMap<(ClientId, IdempotencyKey), CallResult>,
    /// Every client's undo and redo stacks.
    history: History,
    /// How many sessions have completed `hello`; numbers the client IDs.
    clients: u64,
    /// Each client's name from its latest `hello`, for the audit log. Kept for the
    /// engine's lifetime, like the client IDs.
    client_names: BTreeMap<ClientId, String>,
    subscribers: Subscribers,
    /// The latest CPU frame of each source, keyed by id. Runtime state: not part of
    /// `rev`. A snapshot draws an item from this when the source is not itself a scene.
    /// An applied `source.delete` removes the deleted source's entry.
    frames: BTreeMap<SourceId, Frame>,
    /// How many frames `set_source_frame` has stored or live sources have produced: the
    /// next one's version. One count for both, so a source that switches between them
    /// is uploaded again.
    frame_versions: u64,
    /// A running `jstream-sources` source for each source whose kind produces frames
    /// (C1b). An item shows its source's stored frame if it has one, else this.
    live: LiveSources,
    /// The audio-only sources the program stage records, one mixer input each (C5).
    audio: AudioSources,
    /// Each `webcam`'s camera controls, set on its device as they change (#1196).
    camera_controls: crate::camera_controls::CameraControls,
    /// The PTZ cameras this machine drives: none until the host starts them.
    ptz: crate::ptz::Ptz,
    /// The program mix the render thread and `video.snapshot` draw, republished after
    /// every change to the graph or a stored frame (it only becomes a new generation when
    /// what it draws changed).
    render: Arc<RenderHub>,
    /// What each scene with an open preview stream draws, planned with the program mix
    /// and replaced only when what it draws changed: read by the preview thread alone.
    scene_shots: Arc<BTreeMap<SceneId, Arc<RenderSnapshot>>>,
    /// What each source with an open preview stream draws alone, planned and replaced
    /// as `scene_shots` are: read by the preview thread alone.
    source_shots: Arc<BTreeMap<SourceId, Arc<RenderSnapshot>>>,
    /// The copy of the collection each previewed source is planned on, kept while the
    /// collection's revision holds (#969 N2).
    source_copies: snapshot::SourceCopies,
    /// The warm scenes' captures, which the render thread keeps running
    /// beside the program's.
    warm: WarmCaptures,
    /// When each item the program mix draws was first drawn: the origin of its motion
    /// modifiers' `shown` clock.
    shown_since: crate::motion::ShownSince,
    /// When each item's `triggered` motion modifiers were last fired, by
    /// `item.trigger_motion` (#1107): the origin of their clock.
    fired: crate::motion::Fired,
    /// The timelines playing: studio state, like the program scene.
    timelines: crate::timelines::Timelines,
    /// The show running: studio state, like the program scene.
    show: Option<shows::Run>,
    /// The faders the show's audio tracks drive.
    show_audio: show_audio::ShowAudio,
    /// Whether the running show is switching scenes, so the switch isn't taken as a
    /// hand switch that sends it off script.
    show_switching: bool,
    /// Whether the engine changed the collection itself outside a batch (the show
    /// scene and its overlay items), so the call or tick that did it saves it.
    save_pending: bool,
    /// Scenes a batch, undo or redo made or gave new items or effects, which the call
    /// primes once this lock is released ([`State::take_primes`]).
    to_prime: BTreeSet<SceneId>,
    /// Whether each warm scene is ready, and the primes it asks for, which
    /// are queued once this lock is released ([`flush_warm`]).
    warm_ready: crate::warm_ready::WarmReady,
    /// When a settings patch last marked each scene for priming
    /// ([`Self::prime_scenes_showing`]): another within [`SETTINGS_PRIME_EVERY`] marks it
    /// no more, so a slider dragged or a control stored every few hundred milliseconds
    /// draws the scene about once a second, not once a patch.
    settings_primed: BTreeMap<SceneId, Instant>,
    /// Scenes a settings patch left unmarked since [`Self::settings_primed`] last marked
    /// them, so a drag's last value is drawn too: each is marked once its second is up
    /// ([`Self::mark_settings_due`], on the stats tick), unless a mark meanwhile drew it.
    settings_due: BTreeSet<SceneId>,
    /// While a timeline's cue runs, its exact time on the animation clock, which a
    /// transition, a fire or a `source.restart` it starts takes as its start.
    cue_at: Option<jstream_media::MediaTime>,
    /// When the last `scene.switch` started its transition, or `None` when it changed
    /// nothing: what a `scene.switch_and_watch` sheet's `at_ms` counts from, so a picture
    /// is judged by the fade's own time however long the sheet took to start.
    switched_at: Option<jstream_media::MediaTime>,
    /// How many `stats.tick` events this engine has emitted. The next one uses this plus one.
    stats_seq: u64,
    /// Every client's open live-value gestures, and the committed values the
    /// render thread has not caught up with yet.
    gestures: Gestures,
    /// The zoom steps `scene.zoom_camera` asked for each scene family's follow camera
    /// since the engine started, which the render thread's follow cameras
    /// take through the parameter channel. Never stored.
    camera_zooms: BTreeMap<SceneId, i64>,
    /// Each scene family's live aim: what `scene.drive_camera` and
    /// `scene.aim_camera` gave its camera since the engine started or the collection
    /// was replaced, which the render thread takes through the parameter channel.
    /// Never stored.
    camera_aims: BTreeMap<SceneId, crate::aim::Aim>,
    /// Each piloted scene family's pilot (`pilot.set_enabled`), which the
    /// `jstream-pilot` thread steps and the render thread takes through the parameter
    /// channel. Never stored.
    pilots: crate::pilot::Pilots,
    /// Whether the `jstream-pilot` thread is running: it steps [`State::pilots`] while
    /// any pilot is on or gliding back.
    pilot_ticking: bool,
    /// The collection with the open gestures' source settings applied, which
    /// the live sources, the audio mix and the render plan follow instead of `graph`
    /// while any is open. The clone carries the graph's switched keyframes. `None`
    /// while no gesture has source settings, even when a keyframe is placed:
    /// the planners then read `graph` itself.
    shown: Option<Graph>,
    /// The last entries of the audit log, with their sentences, for
    /// `activity.list`.
    activity: Activity,
    /// Gestures cancelled or expired by the call running now, with its request, for the
    /// audit log once the lock is released.
    ended: Vec<(Option<RequestId>, Ended)>,
    /// Whether the live ticker thread is running: it sends coalesced `live.changed`
    /// events and releases committed live values ([`live_ticker`]).
    ticking: bool,
    /// Counts the calls that may have moved the live ticker's next due time while it
    /// runs: it waits only while this is the count it planned with ([`live_ticker`]).
    ticker_rev: u64,
    /// The value bindings' smoothing and the setter edits they give now.
    driver: crate::value_bindings::ValueDriver,
    /// How far the action bindings have read each MIDI input.
    action_bindings: crate::action_bindings::ActionBindings,
    /// What each data trigger's field last read, and its held press.
    data_triggers: crate::data_triggers::DataTriggers,
    /// What each audio trigger hears, and its held press.
    audio_triggers: crate::audio_triggers::AudioTriggers,
    /// Whether the `jstream-values` thread is running: it ticks [`State::channels`],
    /// [`State::action_bindings`] and [`State::driver`] while the collection holds a
    /// channel, an action binding or a value binding.
    values_ticking: bool,
    /// The channels' live values: never stored.
    channels: crate::channels::ChannelDriver,
    /// The program scene the channels last saw, so a scene's channels start again when
    /// it goes on program.
    channels_program: Option<SceneId>,
    /// The timelines waiting on a delay, and the triggers' state.
    sequences: crate::sequences::Sequences,
    /// What the collection last named the JTunnel senders' modulation params,
    /// so the receiver hears of a change only.
    jtunnel_names: crate::jtunnel::names::ParamNames,
    /// The engine this state belongs to, for the live ticker.
    shared: Weak<Shared>,
    /// The program mixer's controls while it runs: it follows the collection's audio.
    routing: AudioRouting,
    /// Outputs whose stream key must be removed because an applied change deleted them
    /// or moved them to another server (#343). Marked under this lock in the same
    /// critical section as the change, and unmarked once the store has removed the key,
    /// so `output.start` (which refuses a marked output) never opens the new server with
    /// the old key.
    stale_keys: BTreeSet<OutputId>,
    /// Which scene is on program. Runtime state, like `outputs`: not part of `rev`.
    studio: Studio,
    /// The shared values. Runtime state, like `studio`: never
    /// saved and not part of `rev`.
    values: SharedValues,
    /// Forgets the capture backend's grant for each deleted source, once there are
    /// backends ([`ForgetSources`]).
    forget: Option<ForgetSources>,
    /// Each source's size as `source.sizes` reports it and `source.size_changed` last
    /// announced it: runtime state, not part of `rev`. A source with no
    /// size has no entry. Beside it, the depth of a source with depth (a 3D model), and a
    /// model's named objects (protocol 0.198).
    sizes: BTreeMap<SourceId, Known>,
    /// Each source's length in milliseconds as `source.size_changed` last announced it,
    /// for a source with a known length (a `media` file): runtime state like `sizes`.
    durations: BTreeMap<SourceId, u64>,
    /// Each source's failure or warning as `source.size_changed` last announced it
    /// (protocol 0.202), for a source that has one: runtime state like `sizes`.
    problems: BTreeMap<SourceId, crate::live::Problem>,
    /// Every file a video filter reads and how its load went, as `filter.assets`
    /// reports it and `filter.assets_changed` last announced it (protocol 0.205).
    filter_assets: Vec<jstream_protocol::FilterAsset>,
    /// The size of each capture the program stage runs, as its render thread reports
    /// it: what a `display`, `window` or `webcam` source's size comes from.
    capture_sizes: BTreeMap<CaptureKey, FrameSize>,
    /// What each output's frames are drawn as since its latest `output.start`, the mix
    /// and owner of its session (a virtual camera's are the program's), for
    /// `stats.tick`'s output stage. Read for the running outputs only.
    started_frames: BTreeMap<OutputId, (Option<VideoMixId>, Option<OutputId>)>,
}

impl State {
    /// Executes `call`, and when it is a batch, undo or redo that applied, marks in
    /// `stale_keys` and returns every output whose stream key it made stale: one it
    /// deleted, or whose `OutputKind::key_server` it changed (#343). The caller removes
    /// those keys once this lock is released, since the store is never called under it.
    fn execute_and_unbind_keys(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        call: Call,
        wake: &mut Vec<Waker>,
    ) -> (Result<CallResult, ProtocolError>, Vec<OutputId>) {
        if !matches!(call, Call::Batch(_) | Call::History(_)) {
            return (self.execute(client_id, request_id, call, wake), Vec::new());
        }
        let before: Vec<(OutputId, Option<String>)> = self
            .graph
            .state()
            .outputs()
            .map(|output| (output.id().clone(), output.kind().key_server()))
            .collect();
        let result = self.execute(client_id, request_id, call, wake);
        if result.is_err() {
            return (result, Vec::new());
        }
        let after = self.graph.state();
        let stale: Vec<OutputId> = before
            .into_iter()
            .filter(|(output_id, server)| {
                after
                    .output(output_id)
                    .is_none_or(|output| output.kind().key_server() != *server)
            })
            .map(|(output_id, _)| output_id)
            .collect();
        self.stale_keys.extend(stale.iter().cloned());
        (result, stale)
    }

    fn execute(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        call: Call,
        wake: &mut Vec<Waker>,
    ) -> Result<CallResult, ProtocolError> {
        match call {
            Call::Batch(batch) => self.batch(client_id, request_id, &batch, wake),
            Call::Action { action } => self.action(client_id, request_id, action, wake),
            Call::Query { query } => self.query(&query),
            Call::History(history) => self.history(client_id, request_id, &history, wake),
            _ => Err(not_implemented("this kind of call")),
        }
    }

    /// Applies `batch` atomically through `Graph::apply_with_running`, which checks
    /// `expected_rev` (before rejecting an empty batch), applies every edit or none, and
    /// bumps `rev` by exactly one. The batch becomes one step of the client's undo
    /// history, holding the inverse the graph returned, and clears what it could redo; a
    /// batch that changed nothing, with an empty inverse, is no step. The result reports
    /// the keyframe overrides the batch dropped.
    ///
    /// A batch whose idempotency key this client already used is not applied again: it
    /// gets the result of the first call with that key, and emits nothing. That check
    /// comes first, so a retry succeeds even after `rev` moved on. An `ends_gesture` the
    /// client has no open gesture for is refused next, as the mock does.
    fn batch(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        batch: &Batch,
        wake: &mut Vec<Waker>,
    ) -> Result<CallResult, ProtocolError> {
        let keyed = batch
            .idempotency_key
            .as_ref()
            .map(|key| (client_id.clone(), key.clone()));
        if let Some(result) = keyed.as_ref().and_then(|keyed| self.applied.get(keyed)) {
            return Ok(result.clone());
        }
        if let Some(gesture_id) = &batch.ends_gesture
            && !self.gestures.is_open(client_id, gesture_id)
        {
            return Err(ProtocolError::invalid_argument(
                "ends_gesture",
                format!("the client has no open gesture `{gesture_id}`"),
            ));
        }
        self.refuse_show_scene_delete(&batch.edits)?;
        // A running output can't be deleted.
        let applied = self.graph.apply_with_running(
            &batch.edits,
            batch.expected_rev,
            &self.outputs.running(),
        )?;
        self.history.record_batch(
            client_id,
            applied.rev,
            applied.touched,
            applied.inverse.edits,
        );
        let result = CallResult::Batch {
            rev: applied.rev,
            removed_hotkeys: applied.removed_hotkeys,
            removed_bindings: applied.removed_bindings,
            dropped_overrides: applied.dropped_overrides,
        };
        if let Some(keyed) = keyed {
            self.applied.insert(keyed, result.clone());
        }
        if let Some(gesture_id) = &batch.ends_gesture
            && let Some(event) = self.gestures.flush(client_id, gesture_id)
        {
            self.subscribers.emit(&event, wake);
        }
        self.changed(client_id, request_id, &batch.edits, applied.rev, None, wake);
        if let Some(gesture_id) = &batch.ends_gesture {
            self.commit_gesture(client_id, gesture_id, applied.rev, wake);
        }
        Ok(result)
    }

    /// Undoes or redoes one of the client's own steps: applies the edits its
    /// history holds as one batch, which bumps `rev` by one, and moves the step to the
    /// other stack. No new step is made.
    ///
    /// In order: a used idempotency key gets its first result; a stale `expected_rev`
    /// fails with `rev_conflict`; an empty stack fails with `history_empty`. A step
    /// whose edits, applied now, would touch what another client's later batch touched
    /// (a scene's undone `scene.create` touches the items the scene holds now), or whose
    /// edits no longer apply after one,
    /// fails with `undo_conflict` and is dropped, so the next undo reaches the step
    /// before it. Edits that fail only because an output is running (an output the step
    /// would delete, or move to another bus) fail with the graph's error, and the step
    /// stays: stop the output and retry.
    fn history(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        call: &HistoryCall,
        wake: &mut Vec<Waker>,
    ) -> Result<CallResult, ProtocolError> {
        let keyed = call
            .idempotency_key
            .as_ref()
            .map(|key| (client_id.clone(), key.clone()));
        if let Some(result) = keyed.as_ref().and_then(|keyed| self.applied.get(keyed)) {
            return Ok(result.clone());
        }
        let current = self.graph.rev();
        if let Some(expected) = call.expected_rev
            && expected != current
        {
            return Err(ProtocolError::RevConflict { expected, current });
        }
        let direction = call.op.direction();
        let step = self
            .history
            .take(client_id, direction)
            .ok_or(ProtocolError::HistoryEmpty { direction })?;
        let step_rev = step.step_rev;
        let conflict = move |(client_id, rev)| ProtocolError::UndoConflict {
            step_rev,
            client_id,
            rev,
        };
        // Applied to a copy first: what the edits touch now decides the conflict, and
        // the state changes only once there is none.
        let running = self.outputs.running();
        let mut next = self.graph.clone();
        let applied = match next.apply_with_running(&step.edits, None, &running) {
            Ok(applied) => applied,
            Err(error) => {
                // Only a running output in the way: keep the step for a retry.
                let blocked_by_output = !running.is_empty()
                    && self
                        .graph
                        .clone()
                        .apply_with_running(&step.edits, None, &BTreeSet::new())
                        .is_ok();
                let found = self
                    .history
                    .conflict(client_id, &step, None)
                    .or_else(|| self.history.latest_other(client_id, &step));
                let error = match found {
                    Some(found) if !blocked_by_output => conflict(found),
                    _ => {
                        self.history.put_back(client_id, direction, step);
                        return Err(error);
                    }
                };
                self.history.dropped();
                return Err(error);
            }
        };
        if let Some(found) = self
            .history
            .conflict(client_id, &step, Some(&applied.touched))
        {
            let error = conflict(found);
            self.history.dropped();
            return Err(error);
        }
        self.graph = next;
        let edits = step.edits.clone();
        self.history.moved(
            client_id,
            direction,
            step,
            applied.rev,
            applied.inverse.edits,
            applied.touched,
        );
        let (undo_depth, redo_depth) = self.history.depths(client_id);
        let result = CallResult::History {
            rev: applied.rev,
            step_rev,
            undo_depth,
            redo_depth,
        };
        if let Some(keyed) = keyed {
            self.applied.insert(keyed, result.clone());
        }
        self.changed(
            client_id,
            request_id,
            &edits,
            applied.rev,
            Some(direction),
            wake,
        );
        Ok(result)
    }

    /// What follows every applied batch, undo and redo: the outputs, the live sources and
    /// the program mixer follow the collection, a deleted source's stored frame goes
    /// (unless the same edits made a new source under its id), live values on a deleted
    /// item and live settings of a deleted source go, `state.changed` is emitted, and the
    /// program scene is reconciled.
    /// The sound of every source that has its own, by source: the running sources'
    /// (a page's, LiveSources::audio) and each `remote_camera` source's feed in `state`,
    /// whether or not a device feeds it yet.
    fn own_audio(
        &self,
        state: &jstream_graph::State,
    ) -> BTreeMap<SourceId, Arc<dyn jstream_sources::SourceAudio>> {
        let mut own = self.live.audio();
        if let Some(shared) = self.shared.upgrade() {
            for source in state.sources() {
                if matches!(source.kind(), jstream_protocol::SourceKind::Builtin { kind } if kind == jstream_sources::REMOTE_CAMERA)
                {
                    let sound: Arc<dyn jstream_sources::SourceAudio> =
                        shared.cameras.sound(source.id());
                    own.insert(source.id().clone(), sound);
                }
            }
        }
        own
    }

    /// Marks for priming ([`Self::to_prime`]) the scenes an edit to a source's settings or
    /// a filter chain changes what they draw with: each scene with an item of a source
    /// whose settings or filters changed, the scene that owns a scene, item or keyframe
    /// chain, and none for another owner's (the master's, an output's), which no scene
    /// draws. A settings patch (`source.set_settings`, `filter.set_settings`) marks a
    /// scene at most once every [`SETTINGS_PRIME_EVERY`], and one it skips is marked
    /// once that time is up ([`Self::mark_settings_due`]), so the last value of a drag
    /// is drawn too; a filter added, removed, turned on or off or moved always marks it.
    fn prime_scenes_showing(&mut self, edits: &[Edit]) {
        // Per kind of edit: the sources, items and scenes it touched.
        let mut touched: [(
            BTreeSet<SourceId>,
            BTreeSet<jstream_protocol::ItemId>,
            BTreeSet<SceneId>,
        ); 2] = Default::default();
        for edit in edits {
            let (owner, patch) = match edit {
                Edit::SourceSetSettings { source_id, .. } => {
                    touched[1].0.insert(source_id.clone());
                    continue;
                }
                Edit::FilterSetSettings { owner, .. } => (owner, true),
                Edit::FilterAdd { owner, .. }
                | Edit::FilterRemove { owner, .. }
                | Edit::FilterSetEnabled { owner, .. }
                | Edit::FilterReorder { owner, .. } => (owner, false),
                _ => continue,
            };
            let (sources, items, scenes) = &mut touched[usize::from(patch)];
            match owner {
                jstream_protocol::FilterOwner::Source { source_id } => {
                    sources.insert(source_id.clone());
                }
                jstream_protocol::FilterOwner::Scene { scene_id }
                | jstream_protocol::FilterOwner::Keyframe { scene_id, .. } => {
                    scenes.insert(scene_id.clone());
                }
                jstream_protocol::FilterOwner::Item { item_id } => {
                    items.insert(item_id.clone());
                }
                _ => {}
            }
        }
        let now = Instant::now();
        for (patch, (sources, items, mut scenes)) in touched.into_iter().enumerate() {
            if !sources.is_empty() || !items.is_empty() {
                for scene in self.graph.state().scenes() {
                    if scene
                        .items()
                        .iter()
                        .any(|item| sources.contains(item.source_id()) || items.contains(item.id()))
                    {
                        scenes.insert(scene.id().clone());
                    }
                }
            }
            for scene_id in scenes {
                if patch == 1 {
                    if self
                        .settings_primed
                        .get(&scene_id)
                        .is_some_and(|at| now.duration_since(*at) < SETTINGS_PRIME_EVERY)
                    {
                        self.settings_due.insert(scene_id);
                        continue;
                    }
                    self.settings_primed.insert(scene_id.clone(), now);
                }
                // This prime draws the latest settings: nothing is left to follow.
                self.settings_due.remove(&scene_id);
                self.to_prime.insert(scene_id);
            }
        }
        // Scenes gone, or primed long ago, are forgotten.
        self.settings_primed
            .retain(|_, at| now.duration_since(*at) < SETTINGS_PRIME_EVERY);
    }

    /// Marks for priming the scenes a settings patch skipped ([`Self::settings_due`])
    /// whose [`SETTINGS_PRIME_EVERY`] is up at `now`, as a patch then would have.
    /// Returns whether it marked any.
    fn mark_settings_due(&mut self, now: Instant) -> bool {
        let due: Vec<SceneId> = self
            .settings_due
            .iter()
            .filter(|scene_id| {
                self.settings_primed
                    .get(*scene_id)
                    .is_none_or(|at| now.saturating_duration_since(*at) >= SETTINGS_PRIME_EVERY)
            })
            .cloned()
            .collect();
        for scene_id in &due {
            self.settings_due.remove(scene_id);
            self.settings_primed.insert(scene_id.clone(), now);
            self.to_prime.insert(scene_id.clone());
        }
        !due.is_empty()
    }

    fn changed(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        edits: &[Edit],
        rev: Rev,
        cause: Option<HistoryDirection>,
        wake: &mut Vec<Waker>,
    ) {
        // Before the events below: none names the show scene as the change left it.
        self.subscribers.follow(&self.graph);
        self.outputs.sync(self.graph.state());
        self.reconcile_timelines(wake);
        self.reconcile_show(wake);
        self.reconcile_keyframes(client_id, request_id, wake);
        self.refresh_shown();
        self.name_jtunnel_params();
        {
            let drawn = self.shown.as_ref().unwrap_or(&self.graph);
            self.live.sync(drawn.state());
            self.audio
                .sync(drawn.state(), self.own_audio(drawn.state()));
            self.camera_controls.sync(drawn.state());
        }
        // A phone camera's controls follow its setting while a device feeds it.
        if let Some(shared) = self.shared.upgrade() {
            let state = self.graph.state();
            let events = shared.cameras.sync_controls(|source_id| {
                state
                    .source(source_id)
                    .map(|source| jstream_sources::remote_camera_controls(source.settings()))
            });
            for event in &events {
                self.subscribers.emit(event, wake);
            }
        }
        for edit in edits {
            match edit {
                Edit::SceneCreate { scene_id, .. }
                | Edit::SceneCreateVariant { scene_id, .. }
                | Edit::ItemAdd { scene_id, .. }
                | Edit::ItemSetEffects { scene_id, .. } => {
                    self.to_prime.insert(scene_id.clone());
                }
                _ => {}
            }
        }
        self.prime_scenes_showing(edits);
        for edit in edits {
            if let Edit::SourceDelete { source_id } = edit
                && self.graph.state().source(source_id).is_none()
            {
                self.frames.remove(source_id);
                // The capture backend's grant for it (the portal's restore token) goes
                // too, so a new source given its ID asks again. Its capture, if one
                // runs, stops when the render thread takes the next snapshot.
                if let Some(forget) = &self.forget {
                    forget.forget(source_id.clone());
                }
                // A device feeding it as a camera hears that it's gone.
                if let Some(shared) = self.shared.upgrade()
                    && let Some(event) = shared.cameras.forget(source_id)
                {
                    self.subscribers.emit(&event, wake);
                }
            }
        }
        // Edits that deleted the program scene, or created the first scene, move
        // program before the mix is planned; that event follows their `state.changed`.
        let moved = self.studio.reconcile(self.graph.state());
        // After program is reconciled: a scene edit can change what is shown.
        self.route_audio();
        self.publish_render();
        let state = self.graph.state();
        if self
            .gestures
            .drop_missing(state, |id| is_keyframe(state, id))
        {
            self.publish_live();
            if self.refresh_shown() {
                self.redraw();
            }
        }
        self.subscribers.emit(
            &Event::StateChanged {
                rev,
                client_id: client_id.clone(),
                request_id: Some(request_id.clone()),
                cause,
            },
            wake,
        );
        if moved {
            self.emit_studio(client_id, request_id, None, wake);
        }
        // After `state.changed`, so a deleted source's size goes after its deletion.
        self.sync_sizes(wake);
        self.feed_pages();
    }

    /// Puts `graph`, a collection opened or created in place of this one, in its place.
    /// Its `rev` becomes one past the current one when the file's is not
    /// later, so no `expected_rev` from before matches. Open gestures are cancelled and
    /// playing timelines stop, each with its event; every client's undo history and
    /// idempotency keys go; the first scene goes on program and preview; and sources
    /// restart from the new collection, with `folder` behind `collection` assets. Then
    /// what follows any change runs, with `state.changed`, and `studio.changed` follows.
    fn replace_collection(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        graph: Graph,
        folder: Option<&Path>,
        wake: &mut Vec<Waker>,
    ) {
        let next = self.graph.rev().next().unwrap_or(self.graph.rev());
        let rev = graph.rev().max(next);
        let graph = graph.with_rev(rev);
        for open in self.gestures.list() {
            self.end_gesture(
                &open.client_id,
                &open.gesture_id,
                LiveOutcome::Cancelled,
                None,
                wake,
            );
        }
        self.sequences.restart();
        self.show_stop(jstream_protocol::ShowChange::Stopped, wake);
        for timeline_id in self.timelines.ids() {
            if let Some(playing) = self.timelines.stop(&timeline_id) {
                self.subscribers.emit(
                    &Event::TimelineChanged {
                        timeline_id,
                        scene_id: playing.scene_id,
                        change: jstream_protocol::TimelineChange::Stopped,
                        playing: false,
                        position_ms: 0,
                        pass: playing.pass,
                    },
                    wake,
                );
            }
        }
        let old: Vec<SourceId> = self
            .graph
            .state()
            .sources()
            .map(|s| s.id().clone())
            .collect();
        self.graph = graph;
        for source_id in old {
            if self.graph.state().source(&source_id).is_none() {
                self.frames.remove(&source_id);
                if let Some(forget) = &self.forget {
                    forget.forget(source_id);
                }
            }
        }
        self.history.clear();
        self.applied.clear();
        self.stale_keys.clear();
        self.source_copies.clear();
        self.camera_zooms.clear();
        self.camera_aims.clear();
        self.pilots.clear();
        self.shown_since = crate::motion::ShownSince::default();
        self.fired = crate::motion::Fired::default();
        self.studio = self.studio.fresh();
        self.live
            .set_collection_folder(folder.map(Path::to_path_buf));
        let rev = self.graph.rev();
        self.changed(client_id, request_id, &[], rev, None, wake);
        if self.studio.program().is_none() {
            // `changed` reported no move: the new collection has no scene.
            self.emit_studio(client_id, request_id, None, wake);
        }
    }

    /// Keeps `graph`, the same collection saved as another file, in this one's place,
    /// with `folder` behind `collection` assets. When `rewritten`, its
    /// asset references moved and its `rev` is new: every client's undo history and
    /// idempotency keys go, since an inverse would bring back an old relative path, and
    /// what follows any change runs, with `state.changed`.
    fn rebase_collection(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        graph: Graph,
        rewritten: bool,
        folder: Option<&Path>,
        wake: &mut Vec<Waker>,
    ) {
        self.graph = graph;
        self.live
            .set_collection_folder(folder.map(Path::to_path_buf));
        if rewritten {
            self.history.clear();
            self.applied.clear();
            self.source_copies.clear();
            let rev = self.graph.rev();
            self.changed(client_id, request_id, &[], rev, None, wake);
        }
    }

    /// Fires `item_id`'s `triggered` motion modifiers (#1107): the one `modifier_id`
    /// names, or all of them, from now. The program shot is planned again, so the render
    /// thread draws the fire from its next frame.
    fn trigger_motion(
        &mut self,
        item_id: &jstream_protocol::ItemId,
        modifier_id: Option<&str>,
    ) -> Result<(), ProtocolError> {
        if let Some(id) = modifier_id
            && let Err(reason) = jstream_protocol::check_motion_id(id)
        {
            return Err(ProtocolError::invalid_argument("modifier_id", reason));
        }
        if self.graph.state().item(item_id).is_none() {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Item,
                id: item_id.to_string(),
            });
        }
        let now = self.action_now();
        self.fired.fire(item_id, modifier_id, now);
        self.publish_render();
        Ok(())
    }

    /// The time an action takes as now: while a timeline's cue runs, the cue's own time,
    /// so a transition or a fire it starts is never delayed by a
    /// late tick; else the clock's.
    fn action_now(&self) -> jstream_media::MediaTime {
        self.cue_at.unwrap_or_else(|| self.live.now())
    }

    /// `timeline.play` (`from_ms` `None`) and `timeline.seek`: starts
    /// `timeline_id` from its start or from `from_ms`, replacing any play of it, and
    /// emits `timeline.changed`. A seek first runs, at once, the state cues before
    /// `from_ms` that a play from the start would have left in force
    /// ([`jstream_anim::Timeline::seek`]). Its cues from there on fire from the timeline
    /// tick; a call from a client runs that tick now, so a cue at the start fires before
    /// the call returns, while a cue's own play waits for the tick's next round.
    fn timeline_play(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        timeline_id: &jstream_protocol::TimelineId,
        from_ms: Option<u32>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        let (scene_id, info) = self
            .graph
            .state()
            .timeline(timeline_id)
            .map(|(scene, info)| (scene.id().clone(), info.clone()))
            .ok_or_else(|| ProtocolError::NotFound {
                entity: EntityKind::Timeline,
                id: timeline_id.to_string(),
            })?;
        let schedule = crate::timelines::schedule(&info);
        let start = from_ms.unwrap_or(0);
        if let Some(at_ms) = from_ms {
            let end = match info.looping {
                jstream_protocol::TimelineLoop::Once => info.duration_ms.saturating_add(1),
                jstream_protocol::TimelineLoop::Loop => info.duration_ms,
                jstream_protocol::TimelineLoop::Range { to_ms, .. } => to_ms,
            };
            if at_ms >= end {
                return Err(ProtocolError::invalid_argument(
                    "at_ms",
                    "must be within the timeline: at most its duration_ms, and before \
                     where a loop jumps back",
                ));
            }
        }
        let now = self.action_now();
        let now_ns = crate::timelines::ns(now);
        self.timelines.play(
            timeline_id,
            scene_id.clone(),
            start,
            now_ns,
            client_id.clone(),
            request_id.clone(),
        );
        // A play replaces a wait, its lanes take their channels from where
        // they are, and a trigger on its start fires on the next values tick.
        self.sequences.cancel(timeline_id);
        if !info.lanes.is_empty()
            && let Some(engine) = self.shared.upgrade()
        {
            // A channel the collection has just gained is followed before a lane takes it.
            let midi = self.live.midi();
            self.channels.keep(
                &self.graph,
                midi.as_deref(),
                &engine.data,
                self.live.filter_assets().motion_heard(),
            );
        }
        self.channels
            .lanes_start(timeline_id, &info, start, from_ms.is_some());
        self.sequences
            .timeline_event(timeline_id, jstream_protocol::TimelineEdge::Starts);
        self.wake_values();
        self.subscribers.emit(
            &Event::TimelineChanged {
                timeline_id: timeline_id.clone(),
                scene_id,
                change: if from_ms.is_some() {
                    jstream_protocol::TimelineChange::Sought
                } else {
                    jstream_protocol::TimelineChange::Started
                },
                playing: true,
                position_ms: start,
                pass: 0,
            },
            wake,
        );
        if let Some(at_ms) = from_ms {
            // A cue exactly at `at_ms` fires as the timeline plays on from there.
            let seek: Vec<usize> = schedule
                .seek(0, at_ms)
                .into_iter()
                .filter(|&cue| schedule.cues[cue].at_ms < at_ms)
                .collect();
            let by = (client_id.clone(), request_id.clone());
            for cue in seek {
                let fire = jstream_anim::Fire {
                    cue,
                    pass: 0,
                    at_ns: now_ns,
                };
                let _ = self.run_cue(timeline_id, &schedule, &fire, &by, wake);
            }
        }
        if self.cue_at.is_none() {
            self.timeline_tick(wake);
            self.start_ticker();
        }
        Ok(())
    }

    /// After `clock.hold`, `clock.step` or `clock.release`: wakes the sources'
    /// thread, and runs the timeline tick now, so a cue the clock passed fires before the
    /// call returns and the next snapshot shows it, then sets the ticker for the next cue.
    fn clock_moved(&mut self, wake: &mut Vec<Waker>) {
        self.live.clock_moved();
        if self.cue_at.is_none() {
            // The show first: a sequence it starts is then ticked with the others.
            self.show_tick(wake);
            self.show_audio_tick(wake);
            self.timeline_tick(wake);
            self.start_ticker();
        }
    }

    /// `timeline.stop`: stops `timeline_id` where it is, emitting
    /// `timeline.changed` if it was playing.
    fn timeline_stop(
        &mut self,
        timeline_id: &jstream_protocol::TimelineId,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        let Some((_, info)) = self.graph.state().timeline(timeline_id) else {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Timeline,
                id: timeline_id.to_string(),
            });
        };
        let schedule = crate::timelines::schedule(info);
        self.sequences.cancel(timeline_id);
        if let Some(playing) = self.timelines.stop(timeline_id) {
            let position =
                schedule.position(playing.started_ns, crate::timelines::ns(self.action_now()));
            self.subscribers.emit(
                &Event::TimelineChanged {
                    timeline_id: timeline_id.clone(),
                    scene_id: playing.scene_id,
                    change: jstream_protocol::TimelineChange::Stopped,
                    playing: false,
                    position_ms: crate::timelines::millis(position.ms),
                    pass: position.pass,
                },
                wake,
            );
        }
        Ok(())
    }

    /// Runs the cue `fire` names, of `timeline_id`, at its time on the animation clock,
    /// as its action's call would run, credited to `by`, the client and request that
    /// started the timeline, and emits `timeline.cue_fired` with its error, if any.
    /// Returns whether the action succeeded.
    fn run_cue(
        &mut self,
        timeline_id: &jstream_protocol::TimelineId,
        schedule: &jstream_anim::Timeline<crate::timelines::CueAct>,
        fire: &jstream_anim::Fire,
        by: &(ClientId, RequestId),
        wake: &mut Vec<Waker>,
    ) -> bool {
        let Some(c) = schedule.cues.get(fire.cue) else {
            return false;
        };
        let (cue, pass) = (fire.cue, fire.pass);
        let outer = self
            .cue_at
            .replace(crate::timelines::media_time(fire.at_ns));
        // `timeline.set` stores only actions this version knows, so a stored cue has one.
        let result = match c.action.0.clone() {
            Some(action) => self.action(&by.0, &by.1, action, wake),
            None => Err(ProtocolError::invalid_argument(
                "action",
                "is not an action this version knows",
            )),
        };
        self.cue_at = outer;
        let ok = result.is_ok();
        self.subscribers.emit(
            &Event::TimelineCueFired {
                timeline_id: timeline_id.clone(),
                cue: u32::try_from(cue).unwrap_or(u32::MAX),
                pass,
                at_ms: c.at_ms,
                error: result.err(),
            },
            wake,
        );
        ok
    }

    /// The timeline a cue stops or starts again, when the action is one of those.
    fn cue_retarget(action: &Action) -> Option<&jstream_protocol::TimelineId> {
        match action {
            Action::TimelineStop { timeline_id }
            | Action::TimelinePlay { timeline_id, .. }
            | Action::TimelineSeek { timeline_id, .. } => Some(timeline_id),
            _ => None,
        }
    }

    /// Fires every playing timeline's cues due by now, in the order they fall due
    /// across timelines, and emits each loop and end. A cue that plays a
    /// timeline starts it at the cue's time, so its first cues are due at once: they
    /// run in the next round, up to [`crate::timelines::MAX_ROUNDS`] rounds a tick. A
    /// round collects every timeline's due fires and then runs them, so a fire is
    /// skipped when an earlier cue in the round has stopped its timeline or started it
    /// again (#1172): a timeline that only reached its own end still runs the cues that
    /// were due before that end. A round's loops and ends are sent in time order with its
    /// cues, each after the cues due at or before its pass boundary, and a loop or end is
    /// dropped when such a cue stopped its timeline or started it again (#1253), so no
    /// client hears `looped` for a stopped timeline or an old run's `ended` after the new
    /// run's `started`. Returns when the next cue or pass boundary falls due, if any timeline
    /// plays: no sooner than [`crate::timelines::CAPPED_WAIT_NS`] from now when every
    /// round ran with cues due, so cues that keep starting each other can't spin the
    /// ticker.
    fn timeline_tick(&mut self, wake: &mut Vec<Waker>) -> Option<jstream_media::MediaTime> {
        use crate::timelines::{Step, boundary, schedule};
        let mut capped = true;
        for _ in 0..crate::timelines::MAX_ROUNDS {
            let now_ns = crate::timelines::ns(self.live.now());
            let mut due = Vec::new();
            let mut steps = Vec::new();
            // Timelines this round's advance ended. Their cues were due before the end,
            // so they still run, unless an earlier cue stopped or restarted them.
            let mut ended = BTreeSet::new();
            for id in self.timelines.ids() {
                let Some((scene_id, info)) = self
                    .graph
                    .state()
                    .timeline(&id)
                    .map(|(scene, info)| (scene.id().clone(), info.clone()))
                else {
                    continue;
                };
                let timeline = schedule(&info);
                let Some(playing) = self.timelines.get(&id) else {
                    continue;
                };
                let (by, started_ns, pass_before) = (
                    (playing.client_id.clone(), playing.request_id.clone()),
                    playing.started_ns,
                    playing.pass,
                );
                let Some((fires, step)) = self.timelines.advance(&id, &timeline, now_ns) else {
                    continue;
                };
                for fire in fires {
                    due.push((id.clone(), fire, info.clone(), by.clone(), started_ns));
                }
                // Where the step happened: the end of the pass it was on.
                let at_ns = boundary(&timeline, started_ns, pass_before);
                let (change, playing, position_ms, pass) = match step {
                    Some(Step::Looped { pass, position_ms }) => (
                        jstream_protocol::TimelineChange::Looped,
                        true,
                        position_ms,
                        pass,
                    ),
                    Some(Step::Ended { position_ms }) => {
                        ended.insert(id.clone());
                        (
                            jstream_protocol::TimelineChange::Ended,
                            false,
                            position_ms,
                            pass_before,
                        )
                    }
                    None => continue,
                };
                steps.push((
                    at_ns,
                    started_ns,
                    Event::TimelineChanged {
                        timeline_id: id.clone(),
                        scene_id,
                        change,
                        playing,
                        position_ms,
                        pass,
                    },
                ));
            }
            let idle = due.is_empty();
            // In time order across timelines; a sort that keeps each timeline's order.
            due.sort_by_key(|(_, fire, ..)| fire.at_ns);
            // A cue that stops or restarts a timeline invalidates that generation from
            // the cue's time on, so a fire already collected for it does not run after.
            let mut invalidated: BTreeMap<jstream_protocol::TimelineId, i64> = BTreeMap::new();
            steps.sort_by_key(|(at_ns, ..)| *at_ns);
            let mut steps = steps.into_iter().peekable();
            for (id, fire, info, by, started_ns) in due {
                // A loop or end is sent once every cue due at or before its boundary ran.
                while let Some((_, step_started_ns, step)) =
                    steps.next_if(|(at_ns, ..)| *at_ns < fire.at_ns)
                {
                    self.send_timeline_step(step_started_ns, &step, wake);
                }
                if invalidated.get(&id).is_some_and(|at| fire.at_ns >= *at) {
                    continue;
                }
                match self.timelines.get(&id).map(|playing| playing.started_ns) {
                    Some(current) if current != started_ns => continue,
                    None if !ended.contains(&id) => continue,
                    _ => {}
                }
                let schedule = schedule(&info);
                let retarget = schedule
                    .cues
                    .get(fire.cue)
                    .and_then(|cue| cue.action.0.as_ref())
                    .and_then(Self::cue_retarget)
                    .cloned();
                if self.run_cue(&id, &schedule, &fire, &by, wake)
                    && let Some(target) = retarget
                {
                    invalidated.insert(target, fire.at_ns);
                }
            }
            for (_, step_started_ns, step) in steps {
                self.send_timeline_step(step_started_ns, &step, wake);
            }
            if idle {
                capped = false;
                break;
            }
        }
        let next = self
            .timelines
            .ids()
            .into_iter()
            .filter_map(|id| {
                let (_, info) = self.graph.state().timeline(&id)?;
                self.timelines.next_due(&id, &schedule(info))
            })
            .min()?;
        let next = if capped {
            next.max(crate::timelines::ns(self.live.now()) + crate::timelines::CAPPED_WAIT_NS)
        } else {
            next
        };
        Some(crate::timelines::media_time(next))
    }

    /// Sends a loop or end that a tick round found for the run of a timeline that started
    /// at `started_ns`, unless a cue the round ran first stopped that run or started the
    /// timeline again (#1253). A `looped` needs that run still playing; an `ended` needs
    /// the timeline not playing again, since its new run already sent `started`.
    fn send_timeline_step(&mut self, started_ns: i64, step: &Event, wake: &mut Vec<Waker>) {
        let Event::TimelineChanged {
            timeline_id,
            change,
            ..
        } = step
        else {
            return;
        };
        let current = self
            .timelines
            .get(timeline_id)
            .map(|playing| playing.started_ns);
        let holds = match change {
            jstream_protocol::TimelineChange::Ended => current.is_none(),
            _ => current == Some(started_ns),
        };
        if holds {
            match change {
                jstream_protocol::TimelineChange::Ended => {
                    // Its lanes end on their last values, and hold them.
                    if let Some((_, info)) = self.graph.state().timeline(timeline_id) {
                        let end = f64::from(info.duration_ms);
                        self.channels.lanes_at(timeline_id, end, 0);
                    }
                    self.sequences
                        .timeline_event(timeline_id, jstream_protocol::TimelineEdge::Ends);
                }
                jstream_protocol::TimelineChange::Looped => self
                    .sequences
                    .timeline_event(timeline_id, jstream_protocol::TimelineEdge::Loops),
                _ => {}
            }
            self.subscribers.emit(step, wake);
        }
    }

    /// `timeline.play` with a `delay_ms`: it plays when the wait is over,
    /// from the values thread's tick. Fails with `not_found` for a timeline the
    /// collection doesn't hold.
    fn timeline_wait(
        &mut self,
        timeline_id: &jstream_protocol::TimelineId,
        delay_ms: u32,
    ) -> Result<(), ProtocolError> {
        let Some((scene, _)) = self.graph.state().timeline(timeline_id) else {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Timeline,
                id: timeline_id.to_string(),
            });
        };
        let scene_id = scene.id().clone();
        self.sequences
            .wait(timeline_id, scene_id, delay_ms, Instant::now());
        self.wake_values();
        Ok(())
    }

    /// Whether the `jstream-values` thread has work: a value binding, an action binding,
    /// a channel, a timeline trigger or a wait.
    fn needs_values(&self) -> bool {
        self.graph.value_bindings().len() > 0
            || self.graph.state().bindings().next().is_some()
            || self.graph.channels().len() > 0
            || self.sequences.is_waiting()
            || crate::sequences::Sequences::has_triggers(&self.graph)
    }

    /// Starts the `jstream-values` thread if it has work and isn't running.
    fn wake_values(&mut self) {
        if !self.values_ticking && self.needs_values() {
            self.values_ticking = spawn_values(self.shared.clone());
        }
    }

    /// Starts the live ticker if a timeline plays or a show runs and it isn't running, so
    /// their cues fire when they fall due. If it is running, wakes it, so it plans again
    /// from what this call changed: a timeline started or a show jumped while it waits
    /// for a later cue is not left late.
    fn start_ticker(&mut self) {
        if self.ticking {
            self.ticker_rev = self.ticker_rev.wrapping_add(1);
            if let Some(shared) = self.shared.upgrade() {
                shared.ticker.notify_all();
            }
        } else if !self.timelines.is_empty() || self.show_ticking() || !self.show_audio.is_empty() {
            self.ticking = spawn_live_ticker(self.shared.clone());
        }
    }

    /// Stops the timelines the collection no longer holds, after a batch, undo or redo
    /// deleted them or their scene, with `timeline.changed` `removed`.
    fn reconcile_timelines(&mut self, wake: &mut Vec<Waker>) {
        for id in self.timelines.ids() {
            if self.graph.state().timeline(&id).is_some() {
                continue;
            }
            if let Some(playing) = self.timelines.stop(&id) {
                self.subscribers.emit(
                    &Event::TimelineChanged {
                        timeline_id: id,
                        scene_id: playing.scene_id,
                        change: jstream_protocol::TimelineChange::Removed,
                        playing: false,
                        position_ms: 0,
                        pass: playing.pass,
                    },
                    wake,
                );
            }
        }
    }

    /// Lets go of each placed scene's keyframe the collection no longer holds, after a
    /// batch, undo or redo deleted the scene or the keyframe scene, with
    /// `scene.keyframe_changed` for it.
    fn reconcile_keyframes(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        wake: &mut Vec<Waker>,
    ) {
        let placed: Vec<(SceneId, SceneId)> = self
            .graph
            .placed_keyframes()
            .iter()
            .map(|(scene_id, keyframe_id)| (scene_id.clone(), keyframe_id.clone()))
            .collect();
        let gone: Vec<SceneId> = placed
            .into_iter()
            .filter(|(scene_id, keyframe_id)| {
                self.graph
                    .state()
                    .scene(keyframe_id)
                    .is_none_or(|keyframe| keyframe.variant_of() != Some(scene_id))
            })
            .map(|(scene_id, _)| scene_id)
            .collect();
        for scene_id in gone {
            self.graph.place_keyframe(scene_id.clone(), None);
            self.subscribers.emit(
                &Event::SceneKeyframeChanged {
                    scene_id,
                    keyframe_id: None,
                    client_id: client_id.clone(),
                    request_id: Some(request_id.clone()),
                },
                wake,
            );
        }
    }

    /// `scene.set_keyframe`: draws scene `scene_id` through `keyframe_id`
    /// wherever another scene places it. When program draws it, the change plays as a
    /// Move of preset `preset_id` (the default when `None`) from what is on screen to
    /// program as now drawn, pairing each item with itself, as `item.show` plays an
    /// item's effect; a transition in flight is retargeted from where it is.
    fn set_keyframe(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        scene_id: SceneId,
        keyframe_id: Option<SceneId>,
        preset_id: Option<jstream_protocol::TransitionPresetId>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        let state = self.graph.state();
        let scene = state
            .scene(&scene_id)
            .ok_or_else(|| ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: scene_id.to_string(),
            })?;
        if scene.variant_of().is_some() {
            return Err(ProtocolError::invalid_argument(
                "scene_id",
                "is a keyframe scene: name the scene it is a keyframe of",
            ));
        }
        if let Some(keyframe_id) = &keyframe_id {
            let keyframe = state
                .scene(keyframe_id)
                .ok_or_else(|| ProtocolError::NotFound {
                    entity: EntityKind::Scene,
                    id: keyframe_id.to_string(),
                })?;
            if keyframe.variant_of() != Some(&scene_id) {
                return Err(ProtocolError::invalid_argument(
                    "keyframe_id",
                    "is not a keyframe scene of scene_id",
                ));
            }
        }
        let preset_id = match preset_id {
            Some(preset_id) => preset_id,
            None => state.default_preset().clone(),
        };
        let Some(preset) = state.preset(&preset_id) else {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Transition,
                id: preset_id.to_string(),
            });
        };
        // Only a Move or a Fade animates a switch within the scene; any other kind (a
        // cut, a stinger, a pack's) switches at once.
        let animates = matches!(
            preset.kind(),
            jstream_protocol::FADE | jstream_protocol::MOVE
        );
        let run = animates
            .then(|| preset_run(&self.graph, &preset_id))
            .flatten();
        let unchanged = self.graph.placed_keyframes().get(&scene_id) == keyframe_id.as_ref();
        if unchanged {
            return Ok(());
        }
        let now = self.action_now();
        // A scene program doesn't draw changes nothing on screen, so it starts no run,
        // and a transition in flight keeps its own. Nor does the scene on program itself,
        // or one of its keyframe scenes: there it draws as itself, not through the track.
        let program = self
            .studio
            .program()
            .filter(|program| {
                let state = self.graph.state();
                *state.family_of(program) != scene_id && state.draws(program, &scene_id)
            })
            .cloned();
        let started = match (program, run) {
            (Some(program), Some(run)) => {
                Some((self.screen_now(&program, &run, now), program, run))
            }
            _ => None,
        };
        let carried = self.running_fades(now).unwrap_or_default();
        self.graph
            .place_keyframe(scene_id.clone(), keyframe_id.clone());
        self.refresh_shown();
        if let Some(((from, shared), program, mut run)) = started {
            let from_camera = shared.unwrap_or(None);
            if shared.is_err() {
                run.pairs = false;
            }
            self.studio.switch(
                program.clone(),
                Some(transition::Running {
                    from,
                    to: program,
                    start: now,
                    run,
                    by_item: true,
                    from_camera,
                    via: Vec::new(),
                    in_place: false,
                    carried,
                }),
            );
        }
        self.redraw();
        self.subscribers.emit(
            &Event::SceneKeyframeChanged {
                scene_id,
                keyframe_id,
                client_id: client_id.clone(),
                request_id: Some(request_id.clone()),
            },
            wake,
        );
        Ok(())
    }

    fn action(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        action: Action,
        wake: &mut Vec<Waker>,
    ) -> Result<CallResult, ProtocolError> {
        if let Some(done) = self.ptz.act(client_id, &action) {
            done?;
            return Ok(CallResult::action());
        }
        if let Some((field, reason)) = action.play_problem() {
            return Err(ProtocolError::invalid_argument(field, reason));
        }
        if let Some(done) = self.show_action(client_id, request_id, &action, wake) {
            done?;
            return Ok(CallResult::action());
        }
        if jstream_protocol::camera_aim_scene(&action).is_some() {
            self.aim_camera(client_id, &action)?;
            return Ok(CallResult::action());
        }
        if let Action::PilotSetEnabled {
            scene_id,
            enabled,
            mode,
            vehicle,
        } = &action
        {
            if let Some((field, reason)) = jstream_protocol::pilot_check(&action) {
                return Err(ProtocolError::invalid_argument(field, reason));
            }
            self.pilot_set_enabled(scene_id.as_ref(), *enabled, (*mode, vehicle.as_ref()), wake)?;
            return Ok(CallResult::action());
        }
        if let Action::PilotInput { scene_id, controls } = &action {
            self.pilot_input(client_id, scene_id, controls, wake)?;
            return Ok(CallResult::action());
        }
        let (output_id, start) = match action {
            Action::OutputStart { .. } if self.live.clock().lead().is_some() => {
                let lead = self.live.clock().lead().unwrap_or_default();
                return Err(clock_held("output.start", lead));
            }
            Action::OutputStart { output_id } => (output_id, true),
            Action::OutputStop { output_id } => (output_id, false),
            Action::LiveSet { gesture_id, values } => {
                return self.live_set(client_id, &gesture_id, values, wake);
            }
            Action::LiveCancel { gesture_id } => {
                self.end_gesture(
                    client_id,
                    &gesture_id,
                    LiveOutcome::Cancelled,
                    Some(request_id),
                    wake,
                );
                return Ok(CallResult::action());
            }
            // Restarts the master's integrated loudness, if the mixer runs; there is
            // nothing to restart otherwise, which is no failure.
            Action::AudioResetLoudness {} => {
                self.routing.reset_loudness();
                return Ok(CallResult::action());
            }
            Action::SceneSwitch {
                scene_id,
                preset_id,
                via,
            } => {
                self.switch(
                    client_id,
                    request_id,
                    scene_id,
                    preset_id.as_ref(),
                    via,
                    wake,
                )?;
                return Ok(CallResult::action());
            }
            Action::SceneZoomCamera { scene_id, steps } => {
                self.zoom_camera(&scene_id, steps)?;
                return Ok(CallResult::action());
            }
            Action::StudioSetPreview { scene_id } => {
                if self.studio.set_preview(self.graph.state(), &scene_id)? {
                    self.publish_warm();
                    self.emit_studio(client_id, request_id, None, wake);
                    self.sync_warm(wake);
                    self.feed_pages();
                }
                return Ok(CallResult::action());
            }
            Action::SceneWarm { scene_id } => {
                if self.studio.request(self.graph.state(), &scene_id)? {
                    self.publish_warm();
                } else {
                    // Warm already: drawn ahead again with what it draws now.
                    self.warm_ready.touch(&scene_id);
                }
                self.sync_warm(wake);
                return Ok(CallResult::action());
            }
            Action::SceneCool { scene_id } => {
                if self.studio.cool(self.graph.state(), &scene_id)? {
                    self.publish_warm();
                    self.sync_warm(wake);
                }
                return Ok(CallResult::action());
            }
            Action::ItemShow { item_id, scene_id } => {
                self.set_shown(client_id, request_id, item_id, scene_id, Some(true), wake)?;
                return Ok(CallResult::action());
            }
            Action::ItemHide { item_id, scene_id } => {
                self.set_shown(client_id, request_id, item_id, scene_id, Some(false), wake)?;
                return Ok(CallResult::action());
            }
            Action::ItemToggle { item_id, scene_id } => {
                self.set_shown(client_id, request_id, item_id, scene_id, None, wake)?;
                return Ok(CallResult::action());
            }
            Action::SourceMute { source_id, to } => {
                self.set_muted(client_id, request_id, Muting::Source(source_id), to, wake)?;
                return Ok(CallResult::action());
            }
            Action::BusMute { bus_id, to } => {
                self.set_muted(client_id, request_id, Muting::Bus(bus_id), to, wake)?;
                return Ok(CallResult::action());
            }
            Action::ValuesSet { name, value } => {
                if self.values.set(&name, value.clone())? {
                    self.feed_pages();
                    self.subscribers.emit(
                        &Event::ValuesChanged {
                            name,
                            value,
                            client_id: client_id.clone(),
                            request_id: Some(request_id.clone()),
                        },
                        wake,
                    );
                }
                return Ok(CallResult::action());
            }
            Action::ItemTriggerMotion {
                item_id,
                modifier_id,
            } => {
                self.trigger_motion(&item_id, modifier_id.as_deref())?;
                return Ok(CallResult::action());
            }
            Action::TimelinePlay {
                timeline_id,
                delay_ms,
            } => {
                match delay_ms {
                    Some(delay) if delay > 0 => self.timeline_wait(&timeline_id, delay)?,
                    _ => self.timeline_play(client_id, request_id, &timeline_id, None, wake)?,
                }
                return Ok(CallResult::action());
            }
            Action::TimelineSeek { timeline_id, at_ms } => {
                self.timeline_play(client_id, request_id, &timeline_id, Some(at_ms), wake)?;
                return Ok(CallResult::action());
            }
            Action::TimelineStop { timeline_id } => {
                self.timeline_stop(&timeline_id, wake)?;
                return Ok(CallResult::action());
            }
            Action::ChannelSetValue { .. }
            | Action::ChannelSwitch { .. }
            | Action::ChannelNudge { .. } => {
                self.channel_action(&action)?;
                return Ok(CallResult::action());
            }
            Action::SceneSetKeyframe {
                scene_id,
                keyframe_id,
                preset_id,
            } => {
                self.set_keyframe(
                    client_id,
                    request_id,
                    scene_id,
                    keyframe_id,
                    preset_id,
                    wake,
                )?;
                return Ok(CallResult::action());
            }
            // The media clock: held and stepped to render frame by frame.
            Action::ClockHold => {
                let running = self.outputs.running();
                if let Some(output_id) = running.first() {
                    return Err(ProtocolError::ActionFailed {
                        reason: format!(
                            "output `{output_id}` is running, and an output follows real \
                             time: stop it before holding the clock"
                        ),
                    });
                }
                self.live.clock().hold();
                self.clock_moved(wake);
                return Ok(CallResult::action());
            }
            Action::ClockStep { ms } => {
                if !(1..=MAX_CLOCK_STEP_MS).contains(&ms) {
                    return Err(ProtocolError::invalid_argument(
                        "ms",
                        format!("a step is 1 to {MAX_CLOCK_STEP_MS} ms"),
                    ));
                }
                match self.live.clock().step(ms) {
                    Ok(_) => {}
                    Err(crate::clock::StepError::NotHeld) => {
                        return Err(ProtocolError::ActionFailed {
                            reason: "the clock isn't held: send `clock.hold` first".into(),
                        });
                    }
                    Err(crate::clock::StepError::Overflow) => {
                        return Err(ProtocolError::invalid_argument(
                            "ms",
                            "the held time can't move that far",
                        ));
                    }
                }
                self.clock_moved(wake);
                return Ok(CallResult::action());
            }
            Action::ClockRelease => {
                if self.live.clock().release() {
                    self.clock_moved(wake);
                }
                return Ok(CallResult::action());
            }
            Action::SourceRestart { source_id } => {
                if self.graph.state().source(&source_id).is_none() {
                    return Err(ProtocolError::NotFound {
                        entity: EntityKind::Source,
                        id: source_id.to_string(),
                    });
                }
                self.live.restart(&source_id, self.action_now());
                // Plans again now: a source held still, such as a `model` holding its
                // clip's end, is asked for a frame only when a plan is made, and moves
                // again from this one on.
                self.publish_render();
                return Ok(CallResult::action());
            }
            Action::SourceSeek { source_id, at_ms } => {
                if self.graph.state().source(&source_id).is_none() {
                    return Err(ProtocolError::NotFound {
                        entity: EntityKind::Source,
                        id: source_id.to_string(),
                    });
                }
                let to = jstream_media::MediaTime::new(
                    i64::try_from(at_ms).unwrap_or(i64::MAX),
                    jstream_media::Timebase::MILLIS,
                );
                self.live.seek(&source_id, self.action_now(), to);
                // As for a restart: a source held still moves from the next plan.
                self.publish_render();
                return Ok(CallResult::action());
            }
            other @ (Action::PairingStart
            | Action::PairingAnswer { .. }
            | Action::DeviceRevoke { .. }
            | Action::AgentApprove { .. }
            | Action::AgentForget { .. }
            | Action::UiSettingsSet { .. }) => {
                return Err(served_by_the_server(other.name()));
            }
            // `Engine::execute` answers it before taking the collection lock, so it
            // only gets here from a path that isn't a client's call, which can't set it.
            other @ (Action::StudioSetWarm { .. } | Action::StudioSetRendering { .. }) => {
                return Err(ProtocolError::Unsupported {
                    call: other.name().into(),
                });
            }
            // Built without the `wasm-plugins` feature, the engine can't run a plugin, so
            // none is ever installed. With it, `Engine::execute` answers these before
            // taking the collection lock.
            other @ Action::PluginInstall { .. } => {
                return Err(ProtocolError::Unsupported {
                    call: other.name().into(),
                });
            }
            Action::PluginGrant { plugin_id, .. }
            | Action::PluginEnable { plugin_id }
            | Action::PluginUninstall { plugin_id } => {
                return Err(ProtocolError::NotFound {
                    entity: EntityKind::Plugin,
                    id: plugin_id.to_string(),
                });
            }
            // Deprecated: JStream has no privacy screen.
            Action::PrivacySet { .. } => {
                return Err(ProtocolError::Unsupported {
                    call: "privacy.set".into(),
                });
            }
            other => return Err(not_implemented(other.name())),
        };
        for state in self.outputs.transition(&output_id, start)? {
            self.subscribers.emit(
                &Event::OutputStateChanged {
                    output_id: output_id.clone(),
                    state,
                    recording_file: None,
                    reason: None,
                },
                wake,
            );
        }
        Ok(CallResult::action())
    }

    /// Collection reads go to `Graph::query`; `output.status` reads the outputs,
    /// `live.list` the open gestures and `studio.get` the studio state; the deprecated
    /// `privacy.get` always answers off.
    /// Refuses a `scene.delete` of the show scene, which is the engine's own: a client
    /// can't delete it, so no undo ever brings it back unmarked. Clients never see it, so
    /// it is answered as a scene that isn't there.
    fn refuse_show_scene_delete(&self, edits: &[Edit]) -> Result<(), ProtocolError> {
        if let Some(show) = self.graph.state().show_scene()
            && edits
                .iter()
                .any(|edit| matches!(edit, Edit::SceneDelete { scene_id } if scene_id == show))
        {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: show.to_string(),
            });
        }
        Ok(())
    }

    fn query(&self, query: &Query) -> Result<CallResult, ProtocolError> {
        let result = match self.graph.query(query) {
            Some(Ok(QueryResult::KindList { mut kinds })) => {
                for kind in &mut kinds {
                    kind.quarantined = self.quarantined.contains(&kind.kind_id);
                }
                QueryResult::KindList { kinds }
            }
            // A source's own additions to its kind.
            Some(Ok(QueryResult::KindDescribe {
                mut kind,
                settings_schema,
            })) => {
                if let Query::KindDescribe {
                    kind_id,
                    source_id: Some(source_id),
                } = query
                {
                    let source = self.graph.state().source(source_id).ok_or_else(|| {
                        ProtocolError::NotFound {
                            entity: jstream_protocol::EntityKind::Source,
                            id: source_id.to_string(),
                        }
                    })?;
                    let same = matches!(
                        source.kind(),
                        jstream_protocol::SourceKind::Builtin { kind } if kind == kind_id
                    );
                    if !same {
                        return Err(ProtocolError::invalid_argument(
                            "source_id",
                            format!("source `{source_id}` is not a `{kind_id}`"),
                        ));
                    }
                    self.live.describe(source_id, &mut kind);
                }
                QueryResult::KindDescribe {
                    kind,
                    settings_schema,
                }
            }
            Some(result) => result?,
            None => match query {
                // `key_set` and the encoder session are filled in after the lock is
                // released (`with_key_set`).
                Query::OutputStatus { output_id } => QueryResult::OutputStatus {
                    output_id: output_id.clone(),
                    state: self.outputs.state(output_id)?,
                    key_set: false,
                    key_unencrypted_file: None,
                    encoder: None,
                    encoder_sessions: 0,
                    hardware_sessions: 0,
                    cleartext: self.graph.state().output(output_id).is_some_and(|output| {
                        output.kind().sends_key_in_cleartext()
                            || output.kind().sends_media_in_cleartext()
                    }),
                    recording_file: None,
                    recordings_folder: None,
                    reason: self.outputs.reason(output_id).map(str::to_owned),
                },
                Query::LiveList => QueryResult::LiveList {
                    gestures: self.gestures.list(),
                },
                // As the batch would apply: a running output can't be deleted.
                Query::StatePreview {
                    edits,
                    expected_rev,
                } => {
                    self.refuse_show_scene_delete(edits)?;
                    self.graph
                        .preview(edits, *expected_rev, &self.outputs.running())?
                }
                Query::PtzList => QueryResult::PtzList {
                    cameras: self.ptz.list(),
                },
                Query::ScenePilot { scene_id } => {
                    let family = self.pilot_family(scene_id)?;
                    QueryResult::ScenePilot {
                        pilot: self
                            .pilots
                            .info(&family, self.graph.state().canvas().height),
                    }
                }
                Query::SceneCameraAim { scene_id } => {
                    let family = self.camera_family(scene_id)?;
                    let now = self.live.now();
                    QueryResult::SceneCameraAim {
                        aim: self.camera_aims.get(&family).map_or_else(
                            || crate::aim::Aim::default().info(now),
                            |aim| aim.info(now),
                        ),
                    }
                }
                Query::StudioGet => QueryResult::StudioGet {
                    show: self.show_report(),
                    overlays: self.overlay_report(),
                    program_scene: self.studio.program().cloned(),
                    preview_scene: self.studio.preview().cloned(),
                    warm_scenes: Some(
                        u32::try_from(self.studio.budget())
                            .expect("invariant: the budget is at most MAX_WARM_SCENES"),
                    ),
                    warm_gpu_mib: Some(self.studio.gpu_mib()),
                    warm: self.warm_ready.report().to_vec(),
                    rendering: Some(self.live.filter_assets().features()),
                    timelines: self
                        .timelines
                        .report(crate::timelines::ns(self.live.now()), |id| {
                            let (_, info) = self.graph.state().timeline(id)?;
                            Some(crate::timelines::schedule(info))
                        }),
                    waiting: self.sequences.waiting(Instant::now()),
                    keyframes: self
                        .graph
                        .placed_keyframes()
                        .iter()
                        .map(|(scene_id, keyframe_id)| jstream_protocol::PlacedKeyframe {
                            scene_id: scene_id.clone(),
                            keyframe_id: keyframe_id.clone(),
                        })
                        .collect(),
                },
                Query::DeviceList | Query::AgentApproved | Query::UiSettingsGet { .. } => {
                    return Err(served_by_the_server(query.name()));
                }
                // Built without the `wasm-plugins` feature, no plugin is ever installed.
                // With it, `Engine::execute` answers it before taking the collection lock.
                Query::PluginList => QueryResult::PluginList {
                    plugins: Vec::new(),
                },
                Query::ActivityList { after_seq, limit } => QueryResult::ActivityList {
                    now_ms: activity_log::unix_ms(std::time::SystemTime::now()),
                    entries: self.activity.list(*after_seq, *limit),
                },
                Query::PrivacyGet => QueryResult::PrivacyGet { on: false },
                Query::ValuesList { prefix } => QueryResult::ValuesList {
                    values: self.values.list(prefix.as_deref()),
                },
                Query::FilterAssets => QueryResult::FilterAssets {
                    assets: self.filter_assets.clone(),
                },
                Query::SourceSizes => QueryResult::SourceSizes {
                    sources: self
                        .graph
                        .state()
                        .sources()
                        .map(|source| {
                            let known = self.sizes.get(source.id());
                            let problem = self.problems.get(source.id());
                            SourceSize {
                                source_id: source.id().clone(),
                                size: known.map(|(size, _, _)| pixel_size(*size)),
                                depth: known.and_then(|(_, depth, _)| *depth),
                                duration_ms: self.durations.get(source.id()).copied(),
                                objects: known
                                    .map(|(_, _, objects)| model_objects(objects))
                                    .unwrap_or_default(),
                                textures: known
                                    .map(|(_, _, objects)| model_textures(objects))
                                    .unwrap_or_default(),
                                error: problem.and_then(|p| p.error.clone()),
                                warning: problem.and_then(|p| p.warning.clone()),
                            }
                        })
                        .collect(),
                },
                other => return Err(not_implemented(other.name())),
            },
        };
        Ok(CallResult::Query { result })
    }

    /// `scene.switch`: puts `scene_id` on program with the transition its preset runs.
    /// A switch while a transition runs retargets it: the new one starts from
    /// what is on screen now. Switching to the scene already on program (or already
    /// transitioning onto it) changes nothing and emits nothing.
    fn switch(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        scene_id: SceneId,
        named: Option<&TransitionPresetId>,
        via: Vec<SceneId>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        self.switched_at = None;
        studio::exists(self.graph.state(), &scene_id)?;
        transition::check_via(self.graph.state(), &scene_id, &via)?;
        let from_scene = self.studio.program().cloned();
        let (preset_id, run) =
            transition::resolve(&self.graph, from_scene.as_ref(), &scene_id, named)?;
        if from_scene.as_ref() == Some(&scene_id) {
            return Ok(());
        }
        let now = self.action_now();
        self.switched_at = Some(now);
        // The fades of a Move this one cuts short, which go on.
        let carried = self.running_fades(now).unwrap_or_default();
        let running = match (run, from_scene) {
            (Some(mut run), Some(from_scene)) => {
                let state = self.graph.state();
                let by_item = state.family_of(&from_scene) == state.family_of(&scene_id);
                // A transition that has ended, though no plan has let it go yet, left
                // the program scene at rest: the switch starts from that scene.
                let on_screen = self.studio.running().and_then(|running| {
                    let Self {
                        graph,
                        frames,
                        frame_versions,
                        live,
                        ..
                    } = self;
                    let assets = live.filter_assets();
                    snapshot::still_on_screen(
                        graph,
                        running,
                        now,
                        &mut |id| match frames.get(id) {
                            Some(frame) => Some(Look::frame(frame.clone(), None)),
                            None => live.look(id, now, frame_versions),
                        },
                        &assets,
                    )
                });
                let from = match on_screen {
                    Some(visuals) => transition::From::OnScreen(visuals.into()),
                    None => transition::From::Scene(from_scene.clone()),
                };
                // What it moves from: the one camera of what is on
                // screen, which a Move cut short shares. A screen seen through several
                // (a Fade or stinger between cameras) has none to move, so the switch
                // fades, each visual leaving through its own.
                let shared = match &from {
                    transition::From::OnScreen(visuals) => transition::shared_camera(visuals),
                    transition::From::Scene(scene) => Ok(transition::camera_of(&self.graph, scene)),
                };
                let from_camera = shared.unwrap_or(None);
                if shared.is_err() {
                    run.pairs = false;
                }
                Some(transition::Running {
                    from,
                    to: scene_id.clone(),
                    start: now,
                    run,
                    by_item,
                    from_camera,
                    // Only a Move within the family follows a path.
                    via: if by_item { via } else { Vec::new() },
                    in_place: false,
                    carried,
                })
            }
            // Nothing on program yet: there is nothing to transition from.
            _ => None,
        };
        self.studio.switch(scene_id, running);
        self.show_hand_switch(wake);
        let end_ms = self.publish_render();
        // The new scene's `when_shown` audio follows at the switch, ramping over one
        // mixer block; it doesn't follow the transition's timing yet (D29).
        self.route_audio();
        self.emit_studio(
            client_id,
            request_id,
            Some(transition::started(preset_id, end_ms)),
            wake,
        );
        // The scene now on program can show a source no plan reached before.
        self.sync_sizes(wake);
        self.feed_pages();
        Ok(())
    }

    /// Runs `source.mute` or `bus.mute`: the `source.set_audio` or
    /// `bus.set_fader` edit that sets the mute `to` asks for, applied as `item.show`'s is,
    /// never a step of the sender's undo history. Setting the mute it already has changes
    /// nothing, but what the edit would refuse is refused. The mixer reads the new mute
    /// on its next block and ramps to it over that block, so nothing clicks or reopens.
    fn set_muted(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        target: Muting,
        to: jstream_protocol::MuteTo,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        let state = self.graph.state();
        let (now, edit) = match target {
            Muting::Source(source_id) => {
                let source = state
                    .source(&source_id)
                    .ok_or_else(|| ProtocolError::NotFound {
                        entity: EntityKind::Source,
                        id: source_id.to_string(),
                    })?;
                let now = source.audio().is_some_and(|audio| audio.muted);
                (
                    now,
                    Edit::SourceSetAudio {
                        source_id,
                        enabled: None,
                        follow: None,
                        gain_db: None,
                        muted: Some(to.muted(now)),
                    },
                )
            }
            Muting::Bus(bus_id) => {
                let bus = state.bus(&bus_id).ok_or_else(|| ProtocolError::NotFound {
                    entity: EntityKind::Bus,
                    id: bus_id.to_string(),
                })?;
                let now = bus.muted();
                (
                    now,
                    Edit::BusSetFader {
                        bus_id,
                        gain_db: None,
                        muted: Some(to.muted(now)),
                    },
                )
            }
        };
        let edits = vec![edit];
        let running = self.outputs.running();
        if to.muted(now) == now {
            // Nothing to change, but a source the edit would refuse is refused here too.
            self.graph
                .clone()
                .apply_with_running(&edits, None, &running)
                .map_err(action_field)?;
            return Ok(());
        }
        let applied = self
            .graph
            .apply_with_running(&edits, None, &running)
            .map_err(action_field)?;
        self.history
            .record_batch(client_id, applied.rev, applied.touched, Vec::new());
        self.changed(client_id, request_id, &edits, applied.rev, None, wake);
        Ok(())
    }

    /// `item.show`, `item.hide` and `item.toggle`: sets the placement's
    /// visibility to `visible`, or to the opposite of what it is for `None`, as
    /// `item.set_visible` would. The change moves `rev` on and is logged for undo
    /// conflicts, but makes no undo step: an action is never undone. When
    /// the program scene's tree holds the item, the change plays as a Move from what is
    /// on screen to the program scene, pairing every item with itself, so only this
    /// item moves: it appears or disappears with its own effect, over the default
    /// preset's duration and easing ([`item_run`]). An item of the internal show scene
    /// plays the same effect on its own, over program, apart from any transition program
    /// runs ([`Self::show_scene_shown`]). Showing a shown item, or hiding a hidden one,
    /// changes nothing.
    fn set_shown(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        item_id: jstream_protocol::ItemId,
        scene_id: Option<SceneId>,
        visible: Option<bool>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        let state = self.graph.state();
        let current = state
            .visible_in(&item_id, scene_id.as_ref())
            .ok_or_else(|| ProtocolError::NotFound {
                entity: EntityKind::Item,
                id: item_id.to_string(),
            })?;
        let visible = visible.unwrap_or(!current);
        if scene_id.is_none() && self.in_show_scene(&item_id) {
            return self.show_scene_shown((client_id, request_id), item_id, visible, None, wake);
        }
        let edits = vec![Edit::ItemSetVisible {
            item_id: item_id.clone(),
            scene_id,
            visible,
        }];
        let running = self.outputs.running();
        if visible == current {
            // Nothing to change, but a scene the edit would refuse is refused here too.
            self.graph
                .clone()
                .apply_with_running(&edits, None, &running)
                .map_err(action_field)?;
            return Ok(());
        }
        let now = self.action_now();
        let program = self
            .studio
            .program()
            .filter(|program| {
                let state = self.graph.state();
                state
                    .tree_items(state.family_of(program))
                    .contains(&item_id)
            })
            .cloned();
        // An item that would show or go at once, with no delay, needs no run.
        let settings = self
            .graph
            .state()
            .item(&item_id)
            .map(|(_, item)| *item.transition())
            .unwrap_or_default();
        let effect = if visible {
            settings.appear
        } else {
            settings.disappear
        };
        let run = program.as_ref().and_then(|program| {
            let run = item_run(&self.graph).filter(|run| {
                settings.delay_ms > 0
                    || effect.resolve(run.unmatched) != jstream_protocol::TransitionEffect::None
            })?;
            Some((program.clone(), run))
        });
        // What is on screen before the change, which the item's effect starts from, and
        // whether program showed the item then.
        let from = run.as_ref().map(|(program, run)| {
            let shown = self.graph.state().visible_in(&item_id, Some(program));
            (self.screen_now(program, run, now), shown)
        });
        // From the program scene as it was drawn: at rest, or partway through a Move
        // drawn as the scene with its fades, which go on; never one drawn
        // track by track.
        let carried = self.running_fades(now);
        let in_place = carried.is_some();
        let carried = carried.unwrap_or_default();
        let applied = self
            .graph
            .apply_with_running(&edits, None, &running)
            .map_err(action_field)?;
        self.history
            .record_batch(client_id, applied.rev, applied.touched, Vec::new());
        // A placement program doesn't draw (another keyframe's, or the item's own under
        // a program keyframe that overrides it) changes nothing there, so it starts no
        // run, and a transition in flight keeps its own.
        let from = from.and_then(|(from, shown)| {
            let program = &run.as_ref()?.0;
            (self.graph.state().visible_in(&item_id, Some(program)) != shown).then_some(from)
        });
        if let (Some((program, mut run)), Some((from, shared))) = (run, from) {
            let from_camera = shared.unwrap_or(None);
            if shared.is_err() {
                run.pairs = false;
            }
            self.studio.switch(
                program.clone(),
                Some(transition::Running {
                    from,
                    to: program,
                    start: now,
                    run,
                    by_item: true,
                    from_camera,
                    via: Vec::new(),
                    in_place,
                    carried,
                }),
            );
        }
        self.changed(client_id, request_id, &edits, applied.rev, None, wake);
        Ok(())
    }

    /// The fades still running at `now` of the Move on program, which a cue cutting it
    /// short carries on: none when nothing runs, and `None` when it
    /// is drawn track by track.
    fn running_fades(&mut self, now: MediaTime) -> Option<snapshot::ShowFades> {
        let Some(running) = self.studio.running() else {
            return Some(snapshot::ShowFades::new());
        };
        let Self {
            graph,
            shown,
            frames,
            frame_versions,
            live,
            ..
        } = self;
        let graph: &Graph = shown.as_ref().unwrap_or(graph);
        let assets = live.filter_assets();
        snapshot::glide_fades(
            graph,
            running,
            now,
            &mut |id| match frames.get(id) {
                Some(frame) => Some(Look::frame(frame.clone(), None)),
                None => live.look_quiet(id, now, frame_versions),
            },
            &assets,
        )
    }

    /// Whether `item_id` is an item of the internal show scene's own.
    fn in_show_scene(&self, item_id: &jstream_protocol::ItemId) -> bool {
        let state = self.graph.state();
        state.show_scene().is_some_and(|show| {
            state
                .item(item_id)
                .is_some_and(|(scene, _)| scene.id() == show)
        })
    }

    /// Shows (`visible`) or hides `item_id`, an item of the internal show scene, for the
    /// show runner: as `item.show` or `item.hide` would, by the engine, so it is no
    /// client's undo step. With `fade_ms`, it fades over that many milliseconds (0
    /// cuts) in place of its own effect. Showing a shown item, or hiding a hidden one,
    /// changes nothing.
    ///
    /// # Errors
    /// `not_found` for an item the collection doesn't have, and `invalid_argument` for
    /// one that is not the show scene's.
    pub(crate) fn set_show_scene_item_shown(
        &mut self,
        item_id: &jstream_protocol::ItemId,
        visible: bool,
        fade_ms: Option<u32>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        if self.graph.state().item(item_id).is_none() {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Item,
                id: item_id.to_string(),
            });
        }
        if !self.in_show_scene(item_id) {
            return Err(ProtocolError::invalid_argument(
                "item_id",
                "not an item of the show scene",
            ));
        }
        let client_id = ClientId::new(crate::history::ENGINE_CLIENT);
        self.show_scene_shown(
            (&client_id, &RequestId::new("show")),
            item_id.clone(),
            visible,
            fade_ms,
            wake,
        )
    }

    /// Sets the visibility of `item_id`, an item of the internal show scene, to
    /// `visible`, and fades it in or out over program on its own: by its own effect, over
    /// the default preset's duration and easing as `item.show` runs it on program,
    /// or a
    /// plain fade of `fade_ms` (0 cuts). The fade is studio state beside program's
    /// transition, which it leaves running, so the two overlap. A change made for the
    /// engine itself ([`crate::history::ENGINE_CLIENT`]) is logged for undo conflicts as
    /// the engine's; any other as its client's, as `item.show`'s is.
    fn show_scene_shown(
        &mut self,
        (client_id, request_id): (&ClientId, &RequestId),
        item_id: jstream_protocol::ItemId,
        visible: bool,
        fade_ms: Option<u32>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        let state = self.graph.state();
        let Some((_, item)) = state.item(&item_id) else {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Item,
                id: item_id.to_string(),
            });
        };
        if item.visible() == visible {
            return Ok(());
        }
        let settings = *item.transition();
        let now = self.action_now();
        let fade = transition::ShowFade::of(
            settings,
            visible,
            item_run(&self.graph).as_ref(),
            fade_ms,
            now,
        );
        let edits = vec![Edit::ItemSetVisible {
            item_id: item_id.clone(),
            scene_id: None,
            visible,
        }];
        let running = self.outputs.running();
        let applied = self
            .graph
            .apply_with_running(&edits, None, &running)
            .map_err(action_field)?;
        if client_id.as_str() == crate::history::ENGINE_CLIENT {
            self.history.record_engine(applied.rev, applied.touched);
        } else {
            self.history
                .record_batch(client_id, applied.rev, applied.touched, Vec::new());
        }
        self.studio.fade(item_id, fade, now);
        self.changed(client_id, request_id, &edits, applied.rev, None, wake);
        Ok(())
    }

    /// What is on screen at `now` with `program` on program, as a transition that
    /// starts then would start from it, and the one camera it was all seen through
    /// (`Err` when there are several): the running transition's items while it runs, or
    /// the program scene's, taken as a Move within its family holds them (`run` only
    /// gives the probe its timing).
    fn screen_now(
        &mut self,
        program: &SceneId,
        run: &transition::Run,
        now: jstream_media::MediaTime,
    ) -> (
        transition::From,
        Result<Option<jstream_protocol::SceneCamera>, ()>,
    ) {
        let probe = transition::Running {
            from: transition::From::Scene(program.clone()),
            to: program.clone(),
            start: now,
            run: transition::Run {
                pairs: true,
                ..run.clone()
            },
            by_item: true,
            from_camera: transition::camera_of(&self.graph, program),
            via: Vec::new(),
            in_place: false,
            carried: Default::default(),
        };
        let Self {
            graph,
            shown,
            frames,
            frame_versions,
            live,
            studio,
            ..
        } = self;
        // As it is drawn: with its live settings and its placed keyframes.
        let graph: &Graph = shown.as_ref().unwrap_or(graph);
        let assets = live.filter_assets();
        // Not a plan of the program: what it looks at is not reached, so a source the
        // next plan shows again still restarts.
        let mut look = |id: &jstream_protocol::SourceId| match frames.get(id) {
            Some(frame) => Some(Look::frame(frame.clone(), None)),
            None => live.look_quiet(id, now, frame_versions),
        };
        // One that has ended, though no plan has let it go yet, left the program scene
        // at rest.
        let visuals = studio
            .running()
            .and_then(|running| snapshot::still_on_screen(graph, running, now, &mut look, &assets))
            .unwrap_or_else(|| snapshot::on_screen(graph, &probe, now, &mut look, &assets));
        let shared = transition::shared_camera(&visuals);
        (transition::From::OnScreen(visuals.into()), shared)
    }

    /// Follows the warm scenes' readiness after a plan or a change to them,
    /// and sends `studio.warm_changed` when what `studio.get` reports of them changed.
    /// The primes it asks for wait for [`flush_warm`].
    fn sync_warm(&mut self, wake: &mut Vec<Waker>) {
        let graph: &Graph = self.shown.as_ref().unwrap_or(&self.graph);
        let warm = self.studio.warm_by(graph.state());
        let primes = self
            .shared
            .upgrade()
            .is_some_and(|shared| shared.gpu.lends());
        let Self {
            warm_ready,
            warm: planned,
            live,
            subscribers,
            ..
        } = self;
        let seen = warm.iter().map(|(scene_id, by)| crate::warm_ready::Seen {
            scene_id,
            by: *by,
            cold: planned.cold(scene_id),
            sources: planned.sources_of(scene_id),
        });
        if let Some(warm) = warm_ready.sync(seen, |id| live.build_of(id), primes) {
            subscribers.emit(&Event::StudioWarmChanged { warm }, wake);
        }
    }

    /// The warm scenes' primes [`Self::sync_warm`] asked for, each planned alone now
    /// with the print it draws, and the time they were planned at.
    fn take_warm_primes(&mut self) -> WarmPrimes {
        let pending = self.warm_ready.take_pending();
        let shots = pending
            .into_iter()
            .filter_map(|(scene_id, print)| {
                let shot = self.plan_scene_alone(&scene_id)?;
                Some((scene_id, print, shot))
            })
            .collect();
        (shots, self.live.now())
    }

    /// `studio.changed` with the scenes now on program and preview, caused by
    /// `request_id`, and the transition a switch started.
    fn emit_studio(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        transition: Option<TransitionStarted>,
        wake: &mut Vec<Waker>,
    ) {
        // The heads follow what the studio shows.
        self.ptz.follow(
            self.graph.state(),
            self.studio.program(),
            self.studio.preview(),
            transition.as_ref().map_or(0, |t| t.duration_ms),
        );
        self.subscribers.emit(
            &Event::StudioChanged {
                program_scene: self.studio.program().cloned(),
                preview_scene: self.studio.preview().cloned(),
                transition,
                client_id: client_id.clone(),
                request_id: Some(request_id.clone()),
            },
            wake,
        );
    }

    /// Brings `sizes` in line with each source's size now and sends a
    /// `source.size_changed` for every change: a stored frame's size wins
    /// over the live source's, as its frame does, and a source deleted since loses its
    /// size. Runs after every plan.
    fn sync_sizes(&mut self, wake: &mut Vec<Waker>) {
        // Every plan ends here, and a warm scene's sources and plan change with them.
        self.sync_warm(wake);
        let Self {
            graph,
            frames,
            live,
            sizes,
            durations,
            problems,
            capture_sizes,
            subscribers,
            ..
        } = self;
        let state = graph.state();
        let mut emit = |source_id: &SourceId,
                        known: Option<&Known>,
                        duration_ms: Option<u64>,
                        problem: &crate::live::Problem| {
            subscribers.emit(
                &Event::SourceSizeChanged {
                    source_id: source_id.clone(),
                    size: known.map(|(size, _, _)| pixel_size(*size)),
                    depth: known.and_then(|(_, depth, _)| *depth),
                    duration_ms,
                    objects: known
                        .map(|(_, _, objects)| model_objects(objects))
                        .unwrap_or_default(),
                    textures: known
                        .map(|(_, _, objects)| model_textures(objects))
                        .unwrap_or_default(),
                    error: problem.error.clone(),
                    warning: problem.warning.clone(),
                },
                wake,
            );
        };
        let gone: BTreeSet<SourceId> = sizes
            .keys()
            .chain(durations.keys())
            .chain(problems.keys())
            .filter(|id| state.source(id).is_none())
            .cloned()
            .collect();
        for source_id in &gone {
            sizes.remove(source_id);
            durations.remove(source_id);
            problems.remove(source_id);
            emit(source_id, None, None, &crate::live::Problem::default());
        }
        for source in state.sources() {
            let source_id = source.id();
            let now: Option<Known> = match frames.get(source_id) {
                Some(frame) => frame
                    .extent()
                    .map(|size| (size, frame.depth(), frame.objects())),
                None => match live.reported_size(source_id) {
                    Some(size) => Some((size, live.depth(source_id), live.objects(source_id))),
                    None => live
                        .capture_key(source_id)
                        .and_then(|key| capture_sizes.get(&key))
                        .map(|size| (*size, None, None)),
                },
            };
            let duration_ms = live.duration_ms(source_id);
            let problem = live.problem(source_id);
            if sizes.get(source_id) == now.as_ref()
                && durations.get(source_id).copied() == duration_ms
                && problems.get(source_id).cloned().unwrap_or_default() == problem
            {
                continue;
            }
            emit(source_id, now.as_ref(), duration_ms, &problem);
            if problem == crate::live::Problem::default() {
                problems.remove(source_id);
            } else {
                problems.insert(source_id.clone(), problem);
            }
            match now {
                Some(size) => sizes.insert(source_id.clone(), size),
                None => sizes.remove(source_id),
            };
            match duration_ms {
                Some(ms) => durations.insert(source_id.clone(), ms),
                None => durations.remove(source_id),
            };
        }
        self.sync_filter_assets(wake);
    }

    /// Brings `filter_assets` in line with the video filters' files now and sends a
    /// `filter.assets_changed` when any started or finished loading, failed, or is no
    /// longer read (protocol 0.205).
    fn sync_filter_assets(&mut self, wake: &mut Vec<Waker>) {
        let now = self.live.asset_states();
        if now == self.filter_assets {
            return;
        }
        self.filter_assets = now;
        self.subscribers.emit(
            &Event::FilterAssetsChanged {
                assets: self.filter_assets.clone(),
            },
            wake,
        );
    }

    /// `scene_id`'s scene planned alone now, as its preview stream plans it, with the open
    /// gestures' source settings: what a frame sheet of that scene draws. It reaches no
    /// source, so it never makes one shown or heard. `None` for a scene not
    /// in the collection.
    fn plan_scene_alone(&mut self, scene_id: &SceneId) -> Option<snapshot::Shot> {
        self.plan_scene_alone_with(scene_id, None)
    }

    /// [`Self::plan_scene_alone`] with `features` in place of the rendering switches in
    /// force, when given: what the scene will draw once a change to them applies.
    fn plan_scene_alone_with(
        &mut self,
        scene_id: &SceneId,
        features: Option<jstream_protocol::RenderFeatures>,
    ) -> Option<snapshot::Shot> {
        let Self {
            graph,
            shown,
            frames,
            frame_versions,
            live,
            ..
        } = self;
        let graph: &Graph = shown.as_ref().unwrap_or(graph);
        graph.state().scene(scene_id)?;
        let now = live.now();
        let mut assets = live.filter_assets();
        if let Some(features) = features {
            assets = Arc::new((*assets).clone().with_features(features));
        }
        let planning = snapshot::plan_scene(
            graph,
            scene_id,
            &mut |id| match frames.get(id) {
                Some(frame) => Some(Look::frame(frame.clone(), None)),
                None => live.look_quiet(id, now, frame_versions),
            },
            &assets,
        );
        Some(planning.shot)
    }

    /// The scenes [`Self::to_prime`] holds, each planned alone as
    /// [`Self::plan_every_scene`] plans them, with the scene each is, and the time:
    /// none the program shows, since the stage draws it now anyway, and none that is gone.
    fn take_primes(&mut self) -> (Vec<(SceneId, snapshot::Shot)>, MediaTime) {
        let mut wanted = std::mem::take(&mut self.to_prime);
        // A warm scene waits for its own prime, which says when it is ready:
        // touched, it asks for one at its next sync.
        wanted.retain(|scene_id| {
            let warm = self.warm_ready.tracks(scene_id);
            if warm {
                self.warm_ready.touch(scene_id);
            }
            !warm
        });
        let program = self.studio.program().cloned();
        let shots = wanted
            .into_iter()
            .filter(|scene_id| Some(scene_id) != program.as_ref())
            .filter_map(|scene_id| {
                let shot = self.plan_scene_alone(&scene_id)?;
                Some((scene_id, shot))
            })
            .collect();
        (shots, self.live.now())
    }

    /// Every scene of the collection planned alone now, as [`Self::plan_scene_alone`]
    /// plans it, with the time they were planned at: what [`Engine::prime_scenes`] has
    /// drawn.
    fn plan_every_scene(&mut self) -> (Vec<snapshot::Shot>, MediaTime) {
        let graph: &Graph = self.shown.as_ref().unwrap_or(&self.graph);
        let scenes: Vec<SceneId> = graph
            .state()
            .scenes()
            .iter()
            .map(|scene| scene.id().clone())
            .collect();
        let shots = scenes
            .iter()
            .filter_map(|scene_id| self.plan_scene_alone(scene_id))
            .collect();
        (shots, self.live.now())
    }

    /// Re-plans the program mix and the scene each video mix shows at the current time,
    /// and publishes them if they draw something new. A source's stored frame wins over
    /// its live one. The live sources are told when the plan's next frame change is due,
    /// to re-plan then. The program mix shows the program scene, or the
    /// transition running toward it, whose length in milliseconds it returns;
    /// a transition that has ended is let go. The shot lists the displays and windows the
    /// program and every mix capture. A source the shot shows enlarged is drawn again at
    /// the density that keeps it sharp, when its kind can be.
    ///
    /// A plan that finds the transition over plans again at once, without it: the
    /// ended plan still looked at the scene it moved away from, so without a plan after
    /// it those sources would count as reached until something else asks for a plan. A
    /// still program asks for none, and the switch back would then be the next plan:
    /// no `restart_on_show` reload, and a page that never rests (#1185).
    fn publish_render(&mut self) -> Option<f32> {
        // Every change to the show scene is planned through here, so events follow it.
        self.subscribers.follow(&self.graph);
        let transitioning = self.studio.running().is_some();
        let end_ms = self.publish_render_once();
        if transitioning && self.studio.running().is_none() {
            return self.publish_render_once();
        }
        end_ms
    }

    /// Publishes the warm scenes' captures and sources after the warm scenes changed
    /// with no plan of the program mix, as a new Preview scene does.
    /// Names the scene a show runs to next, or `None` when no show runs (alpha.13
    /// ST6): it is kept warm past the budget and the GPU limit, beside Preview, so a
    /// media file on it is held at its first frame and the cut to it starts nothing.
    /// The warm scenes are published again when it changed. A scene the collection
    /// doesn't hold is `not_found`.
    pub(crate) fn set_upcoming(&mut self, scene_id: Option<&SceneId>) -> Result<(), ProtocolError> {
        if self.studio.set_upcoming(self.graph.state(), scene_id)? {
            self.publish_warm();
        }
        Ok(())
    }

    fn publish_warm(&mut self) {
        let graph: &Graph = self.shown.as_ref().unwrap_or(&self.graph);
        let assets = self.live.filter_assets();
        let limit = WarmLimit {
            bytes: self.studio.gpu_limit(),
            preview: self.studio.preview(),
            upcoming: self.studio.upcoming(),
            requested: self.studio.requested(),
            frames: &self.frames,
        };
        let warm = self.warm.update(
            graph,
            self.studio.warm(graph.state()),
            &self.live,
            &assets,
            &limit,
        );
        self.render.publish_warm(warm);
        self.render.publish_warm_models(self.warm.models());
        self.live.set_warm(self.warm.sources());
        // Their stills too, so a switch to one draws them at once.
        let stills = self
            .live
            .warm_stills(&self.frames, &mut self.frame_versions);
        self.render.publish_warm_stills(stills);
        // A source that left the warm scenes rests now if nothing drew it in the
        // latest plans, as it would after one.
        self.live.rest_undrawn();
    }

    /// One plan of [`Self::publish_render`].
    fn publish_render_once(&mut self) -> Option<f32> {
        let started = Instant::now();
        let Self {
            graph,
            shown,
            frames,
            frame_versions,
            live,
            audio,
            render,
            studio,
            scene_shots,
            source_shots,
            source_copies,
            shown_since,
            fired,
            shared,
            warm,
            ..
        } = self;
        // Drawn with the open gestures' source settings; its revision is the
        // collection's.
        let graph: &Graph = shown.as_ref().unwrap_or(graph);
        let now = live.now();
        // The show scene's fades that have ended: their items are planned at rest.
        studio.end_fades(graph.state(), now);
        live.begin_plan();
        let assets = live.filter_assets();
        let mut planning = snapshot::plan_program(
            graph,
            studio.program(),
            (
                studio.running().map(|running| (running, now)),
                studio.fades(),
            ),
            &mut |id| match frames.get(id) {
                Some(frame) => Some(Look::frame(frame.clone(), None)),
                None => live.look(id, now, frame_versions),
            },
            &assets,
        );
        live.end_plan();
        live.densities(&planning.shot.scales());
        if let Some(sound) = live.take_audio() {
            audio.sync_live(sound);
        }
        if planning.finished {
            studio.finish();
        }
        let shown = shown_since.update(&planning.shot.drawn_items(), now);
        planning.shot.set_shown(shown);
        planning.shot.set_fired(fired.clone());
        render.publish(planning.shot);
        // Each previewed scene, after the program mix's plan has ended, so it reaches
        // no source: a preview never makes a source shown or heard.
        let mut wake = planning.wake;
        let mut shots = BTreeMap::new();
        let previews = shared.upgrade();
        for scene_id in previews.iter().flat_map(|shared| shared.previews.scenes()) {
            if graph.state().scene(&scene_id).is_none() {
                if let Some(shared) = &previews {
                    shared
                        .previews
                        .end_scene(&scene_id, graph.rev(), "the scene was deleted");
                }
                continue;
            }
            let scene = snapshot::plan_scene(
                graph,
                &scene_id,
                &mut |id| match frames.get(id) {
                    Some(frame) => Some(Look::frame(frame.clone(), None)),
                    None => live.look_quiet(id, now, frame_versions),
                },
                &assets,
            );
            wake = snapshot::earliest(wake, scene.wake);
            let shot = RenderSnapshot::following(scene_shots.get(&scene_id), scene.shot);
            shots.insert(scene_id, shot);
        }
        let same = shots.len() == scene_shots.len()
            && shots
                .iter()
                .zip(scene_shots.iter())
                .all(|((a, x), (b, y))| a == b && Arc::ptr_eq(x, y));
        if !same {
            *scene_shots = Arc::new(shots);
        }
        // The program stage draws the scenes it is asked to as extra mixes.
        render.publish_scenes(scene_shots);
        // And keeps the warm scenes' captures running, so showing one starts nothing;
        // their other sources keep producing too.
        let limit = WarmLimit {
            bytes: studio.gpu_limit(),
            preview: studio.preview(),
            upcoming: studio.upcoming(),
            requested: studio.requested(),
            frames,
        };
        render.publish_warm(warm.update(graph, studio.warm(graph.state()), live, &assets, &limit));
        render.publish_warm_models(warm.models());
        live.set_warm(warm.sources());
        render.publish_warm_stills(live.warm_stills(frames, frame_versions));
        // Each previewed source alone, after the program's plan too.
        let mut shots = BTreeMap::new();
        let previewed: BTreeSet<SourceId> = previews
            .iter()
            .flat_map(|shared| shared.previews.sources())
            .collect();
        source_copies.retain(&previewed);
        for source_id in previewed {
            if graph.state().source(&source_id).is_none() {
                if let Some(shared) = &previews {
                    shared
                        .previews
                        .end_source(&source_id, graph.rev(), "the source was deleted");
                }
                continue;
            }
            let Some(source) = snapshot::plan_source(
                source_copies,
                graph,
                &source_id,
                &mut |id| match frames.get(id) {
                    Some(frame) => Some(Look::frame(frame.clone(), None)),
                    None => live.look_quiet(id, now, frame_versions),
                },
                &assets,
            ) else {
                continue;
            };
            wake = snapshot::earliest(wake, source.wake);
            let shot = RenderSnapshot::following(source_shots.get(&source_id), source.shot);
            shots.insert(source_id, shot);
        }
        let same = shots.len() == source_shots.len()
            && shots
                .iter()
                .zip(source_shots.iter())
                .all(|((a, x), (b, y))| a == b && Arc::ptr_eq(x, y));
        if !same {
            *source_shots = Arc::new(shots);
        }
        // Every mix and preview has looked at what it draws: the rest can rest.
        live.rest_undrawn();
        live.wake_at(wake, graph.state().base_fps());
        live.meters().planned(started.elapsed());
        planning.end_ms
    }

    /// Opens or updates `client_id`'s gesture with `values`. They are checked
    /// as a batch's edits are, on a copy of the collection, and an error names the value
    /// as `values.<n>`; nothing is applied unless all of them pass. Then they go on the
    /// render parameter channel, and a `live.changed` goes out now or, within
    /// [`CHANGED_INTERVAL`](crate::gesture::CHANGED_INTERVAL) of the gesture's last
    /// one, from the live ticker.
    fn live_set(
        &mut self,
        client_id: &ClientId,
        gesture_id: &GestureId,
        values: Vec<Edit>,
        wake: &mut Vec<Waker>,
    ) -> Result<CallResult, ProtocolError> {
        self.gestures.check_set(client_id, gesture_id, &values)?;
        check_live_settings(&self.graph, &values)?;
        self.graph
            .clone()
            .apply(&values, None)
            .map_err(values_error)?;
        // A value the collection is drawn with (a setting, an opacity, a gain), rather
        // than one the render parameter channel carries.
        let drawn = values.iter().any(|v| {
            !matches!(
                v,
                Edit::ItemSetTransform { .. }
                    | Edit::ItemSetGeometry { .. }
                    | Edit::ItemSetCrop { .. }
                    | Edit::SceneSetCamera { .. }
            )
        });
        // A value addressed to a keyframe scene is a parameter of that keyframe's: it
        // shows only where the keyframe draws the item (#846).
        let state = self.graph.state();
        self.gestures
            .set(client_id, gesture_id, values, |id| is_keyframe(state, id));
        self.publish_live();
        if drawn && self.refresh_shown() {
            self.redraw();
        }
        self.live_tick(Instant::now(), wake);
        Ok(CallResult::action())
    }

    /// Ends one of `client_id`'s gestures without a commit, if it is open: its values
    /// not sent yet go out, then `live.ended` with `outcome`, and its parameters show
    /// their collection values again. It is queued for the audit log with `request_id`.
    fn end_gesture(
        &mut self,
        client_id: &ClientId,
        gesture_id: &GestureId,
        outcome: LiveOutcome,
        request_id: Option<&RequestId>,
        wake: &mut Vec<Waker>,
    ) {
        if let Some(event) = self.gestures.flush(client_id, gesture_id) {
            self.subscribers.emit(&event, wake);
        }
        let Some(ended) = self.gestures.cancel(client_id, gesture_id, outcome) else {
            return;
        };
        self.publish_live();
        if self.refresh_shown() {
            self.redraw();
        }
        self.subscribers.emit(
            &Event::LiveEnded {
                gesture_id: gesture_id.clone(),
                client_id: client_id.clone(),
                outcome,
                rev: None,
            },
            wake,
        );
        self.ended.push((request_id.cloned(), ended));
    }

    /// Ends a gesture whose committing batch produced `rev`, after its `state.changed`.
    /// Its live values stay on the parameter channel until the render thread holds the
    /// snapshot with the committed ones (ARCH › Threads, "Live-value handover"): at
    /// once if it already does or isn't adopting snapshots, else from the live ticker.
    fn commit_gesture(
        &mut self,
        client_id: &ClientId,
        gesture_id: &GestureId,
        rev: Rev,
        wake: &mut Vec<Waker>,
    ) {
        let generation = self.render.generation();
        self.gestures.commit(client_id, gesture_id, generation);
        // The committed settings are in the collection now: drawn from it again.
        if self.refresh_shown() {
            self.redraw();
        }
        self.subscribers.emit(
            &Event::LiveEnded {
                gesture_id: gesture_id.clone(),
                client_id: client_id.clone(),
                outcome: LiveOutcome::Committed,
                rev: Some(rev),
            },
            wake,
        );
        self.live_tick(Instant::now(), wake);
    }

    /// Names the JTunnel senders' modulation params after what the collection binds to
    /// them, when that changed: the receiver, if one runs, sends the names
    /// from its next keepalive. A receiver started later is given them at its start.
    fn name_jtunnel_params(&mut self) {
        let names = crate::jtunnel::names::param_names(&self.graph);
        if names == self.jtunnel_names {
            return;
        }
        if let Some(receiver) = self.audio.wanted().jtunnel_receiver() {
            receiver.set_names(&names);
        }
        self.jtunnel_names = names;
    }

    /// Rebuilds [`shown`](Self::shown) from the open gestures' drawn values: source and
    /// filter settings, opacities and gains. Returns
    /// whether what is drawn may have changed: it had or has settings applied. A placed
    /// keyframe does not build a copy: it lives on [`graph`](Self::graph), which a
    /// settings copy carries because it clones the graph.
    fn refresh_shown(&mut self) -> bool {
        // The levels a show's audio tracks set first, so a drag of the fader and a value
        // binding on it win while they move it.
        let mut settings = self.show_audio.edits.clone();
        settings.extend(self.gestures.drawn());
        // The value bindings' settings, after the gestures': a moved control wins.
        settings.extend(self.driver.edits().iter().cloned());
        self.wake_values();
        let had = self.shown.is_some();
        self.shown = if settings.is_empty() {
            None
        } else {
            Some(self.graph.with_values(&settings))
        };
        let changed = had || self.shown.is_some();
        if changed {
            // The sources' previews are planned on copies of the collection as drawn.
            self.source_copies.values_changed();
        }
        changed
    }

    /// Has the live sources, the audio mix and the render plan follow the collection as
    /// drawn again, after its live settings changed.
    fn redraw(&mut self) {
        let Self {
            graph,
            shown,
            live,
            audio,
            camera_controls,
            ..
        } = self;
        let drawn = shown.as_ref().unwrap_or(graph);
        live.sync(drawn.state());
        audio.sync(drawn.state(), live.audio());
        camera_controls.sync(drawn.state());
        self.route_audio();
        self.publish_render();
        self.feed_pages();
    }

    /// Sets the `tempo.*` shared values the MIDI clock gave, credited to the
    /// client `engine`, and tells the pages and clients that read them. Returns whether
    /// every change was set: a refused one is tried again at the next look.
    fn publish_tempo(
        &mut self,
        changes: &[(&str, Option<serde_json::Value>)],
        wake: &mut Vec<Waker>,
    ) -> bool {
        let mut any = false;
        let mut all = true;
        for (name, value) in changes {
            match self.values.set(name, value.clone()) {
                Ok(true) => {
                    any = true;
                    self.subscribers.emit(
                        &Event::ValuesChanged {
                            name: (*name).to_owned(),
                            value: value.clone(),
                            client_id: ClientId::new("engine"),
                            request_id: None,
                        },
                        wake,
                    );
                }
                Ok(false) => {}
                // Only a full store refuses one; the next look tries again.
                Err(error) => {
                    all = false;
                    tracing::debug!(name, %error, "a tempo value wasn't set");
                }
            }
        }
        if any {
            self.feed_pages();
        }
        all
    }

    /// Tells each page granted the page API what it may read now: its
    /// visibility in the collection as drawn, the program and preview scenes, and the
    /// shared values. A page is sent only what changed, so this runs after every plan and
    /// after each change of the studio or of a value.
    fn feed_pages(&mut self) {
        let Self {
            graph,
            shown,
            live,
            studio,
            values,
            routing,
            ..
        } = self;
        let drawn = shown.as_ref().unwrap_or(graph);
        live.feed_pages(
            drawn.state(),
            studio.program(),
            studio.preview(),
            values.map(),
            &|| routing.page_levels(),
        );
    }

    /// Publishes the gestures' live values on the render parameter channel.
    fn publish_live(&self) {
        self.render.publish_live(
            self.gestures
                .params()
                .with_zooms(self.camera_zooms.clone())
                .with_aims(self.camera_aims.clone())
                .with_pilots(self.pilots.drawn())
                .with_vehicles(self.pilots.vehicles()),
        );
    }

    /// The scene family whose camera `scene_id` draws through, for the live aim:
    /// `not_found` for a scene that doesn't exist, and `action_failed` for
    /// one that draws through no camera (a 2D scene with no follow camera).
    fn camera_family(&self, scene_id: &SceneId) -> Result<SceneId, ProtocolError> {
        let state = self.graph.state();
        let scene = state
            .scene(scene_id)
            .ok_or_else(|| ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: scene_id.as_str().to_owned(),
            })?;
        let family = scene.variant_of().unwrap_or(scene.id()).clone();
        let parent = state.scene(&family);
        let has_camera = scene.camera().is_some()
            || parent.is_some_and(|parent| {
                parent.camera().is_some() || parent.camera_follow().is_some()
            });
        if !has_camera {
            return Err(ProtocolError::ActionFailed {
                reason: format!("scene `{scene_id}` draws through no camera"),
            });
        }
        Ok(family)
    }

    /// `scene.drive_camera` and `scene.aim_camera`: drives or aims the live
    /// aim of `action`'s scene family's camera from now, which the render thread takes
    /// on its next frame.
    fn aim_camera(&mut self, client_id: &ClientId, action: &Action) -> Result<(), ProtocolError> {
        if let Some((field, reason)) = jstream_protocol::camera_aim_check(action) {
            return Err(ProtocolError::invalid_argument(field, reason));
        }
        let scene_id = jstream_protocol::camera_aim_scene(action)
            .expect("invariant: the caller checked it is a camera aim action");
        let family = self.camera_family(scene_id)?;
        let now = self.live.now();
        let aim = self.camera_aims.entry(family).or_default();
        match action {
            Action::SceneDriveCamera {
                pan, tilt, zoom, ..
            } => {
                aim.drive(now, (*pan, *tilt, *zoom), client_id);
            }
            Action::SceneAimCamera { aim: to, speed, .. } => aim.aim(now, to, *speed),
            _ => unreachable!("invariant: camera_aim_scene names only the camera aim actions"),
        }
        self.publish_live();
        Ok(())
    }

    /// Stops the live aims `client_id`'s drives left moving: its session ended.
    fn forget_aims(&mut self, client_id: &ClientId) {
        let now = self.live.now();
        let mut stopped = false;
        for aim in self.camera_aims.values_mut() {
            stopped |= aim.forget(now, client_id);
        }
        if stopped {
            self.publish_live();
        }
    }

    /// The scene family `scene_id` pilots: `not_found` for a scene that doesn't exist,
    /// and `action_failed` for one that draws through no camera or whose family's camera
    /// follows a pointer, which a pilot can't take over.
    fn pilot_family(&self, scene_id: &SceneId) -> Result<SceneId, ProtocolError> {
        let family = self.camera_family(scene_id)?;
        if self
            .graph
            .state()
            .scene(&family)
            .is_some_and(|scene| scene.camera_follow().is_some())
        {
            return Err(ProtocolError::ActionFailed {
                reason: format!(
                    "scene `{family}`'s camera follows a pointer, so it can't be piloted"
                ),
            });
        }
        Ok(family)
    }

    /// Whether `family` can still be piloted: it exists and it, or one of its keyframe
    /// scenes, draws through a camera that doesn't follow a pointer. A keyframe can carry
    /// a camera of its own in a family whose scene has none.
    fn pilotable(&self, family: &SceneId) -> bool {
        let state = self.graph.state();
        if state.scene(family).is_none() {
            return false;
        }
        std::iter::once(family)
            .chain(state.variants_of(family).map(|scene| scene.id()))
            .any(|id| self.pilot_family(id).is_ok())
    }

    /// The camera `family`'s pilot starts from: the one last drawn for the scene
    /// `named`, the program or preview scene when it is of the family, or the family
    /// itself, the first drawn in the last second; else the camera the first of them
    /// stores.
    fn pilot_start(
        &self,
        family: &SceneId,
        named: &SceneId,
    ) -> Option<jstream_protocol::SceneCamera> {
        let state = self.graph.state();
        let in_family = |id: &&SceneId| {
            state
                .scene(id)
                .is_some_and(|scene| scene.variant_of().unwrap_or(scene.id()) == family)
        };
        let mut candidates: Vec<&SceneId> = vec![named];
        candidates.extend(self.studio.program().filter(in_family));
        candidates.extend(self.studio.preview().filter(in_family));
        candidates.push(family);
        let now = std::time::Instant::now();
        if let Some(shared) = self.shared.upgrade()
            && let Some(camera) = candidates
                .iter()
                .find_map(|id| shared.profile.drawn_camera(id, now))
        {
            return Some(camera);
        }
        candidates.iter().find_map(|id| {
            state
                .scene(id)
                .and_then(|scene| state.effective_camera(scene))
        })
    }

    /// `pilot.set_enabled`: turns pilot mode on or off for the scene family named, or the
    /// program scene's, and tells `pilot.changed` when it changed.
    fn pilot_set_enabled(
        &mut self,
        scene_id: Option<&SceneId>,
        enabled: jstream_protocol::PilotSwitch,
        (mode, vehicle): (
            Option<jstream_protocol::PilotMode>,
            Option<&jstream_protocol::PilotVehicle>,
        ),
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        use jstream_protocol::PilotSwitch;
        let named = match scene_id {
            Some(scene_id) => scene_id.clone(),
            None => self
                .studio
                .program()
                .cloned()
                .ok_or_else(|| ProtocolError::ActionFailed {
                    reason: "no scene is on program".into(),
                })?,
        };
        // A pilot that is on is found by its family alone, so it can be turned off after
        // its scene lost its camera, began following a pointer or was deleted.
        let running = {
            let state = self.graph.state();
            let family = state
                .scene(&named)
                .map_or(&named, |scene| scene.variant_of().unwrap_or(scene.id()))
                .clone();
            self.pilots.enabled(&family).then_some(family)
        };
        let on = match enabled {
            PilotSwitch::On => true,
            PilotSwitch::Off => false,
            PilotSwitch::Toggle => running.is_none(),
        };
        let family = match (&running, on) {
            (Some(family), false) => family.clone(),
            // Off with no pilot on has nothing to turn off, whatever the scene draws.
            (None, false) => {
                if self.graph.state().scene(&named).is_none() {
                    return Err(ProtocolError::NotFound {
                        entity: EntityKind::Scene,
                        id: named.as_str().to_owned(),
                    });
                }
                return Ok(());
            }
            _ => self.pilot_family(&named)?,
        };
        let now = self.live.now();
        let changed = if on {
            let from =
                self.pilot_start(&family, &named)
                    .ok_or_else(|| ProtocolError::ActionFailed {
                        reason: format!("scene `{named}` draws through no camera"),
                    })?;
            let height = self.graph.state().canvas().height;
            match vehicle {
                Some(vehicle) => {
                    let geometry = self.vehicle_geometry(&family, &vehicle.item_id)?;
                    self.pilots.enable_vehicle(
                        &family,
                        (&vehicle.item_id, vehicle, &geometry),
                        &from,
                        height,
                        now,
                    )
                }
                None => self.pilots.enable(&family, mode, &from, height, now),
            }
        } else {
            self.pilots.disable(&family, now)
        };
        // A pilot that stays on may have changed mode or vehicle: what is drawn changes.
        self.publish_live();
        self.wake_pilot();
        if changed {
            self.subscribers.emit(
                &Event::PilotChanged {
                    scene_id: family.clone(),
                    enabled: on,
                    driven: self.pilots.driven(&family),
                },
                wake,
            );
        }
        Ok(())
    }

    /// The geometry the vehicle `item_id` is placed by: `not_found` for an item that
    /// `family` doesn't place (one of its scenes' own, or a child of a 3D group they
    /// place), and `action_failed` for one placed by a legacy transform.
    fn vehicle_geometry(
        &self,
        family: &SceneId,
        item_id: &jstream_protocol::ItemId,
    ) -> Result<jstream_protocol::ItemGeometry, ProtocolError> {
        let state = self.graph.state();
        let not_found = || ProtocolError::NotFound {
            entity: EntityKind::Item,
            id: item_id.as_str().to_owned(),
        };
        if !self.family_places(family, item_id) {
            return Err(not_found());
        }
        let (_, item) = state.item(item_id).ok_or_else(not_found)?;
        match item.placement() {
            jstream_graph::Placement::Geometry(geometry) => Ok(*geometry),
            _ => Err(ProtocolError::ActionFailed {
                reason: format!(
                    "item `{item_id}` is placed by a transform, not a geometry, so it can't be driven"
                ),
            }),
        }
    }

    /// Whether `family` places `item_id`: an item of the family or one of its variants,
    /// or a child, at any depth, of a 3D group that shares their space.
    fn family_places(&self, family: &SceneId, item_id: &jstream_protocol::ItemId) -> bool {
        let state = self.graph.state();
        let mut seen = std::collections::BTreeSet::new();
        let mut todo: Vec<SceneId> = std::iter::once(family.clone())
            .chain(state.variants_of(family).map(|scene| scene.id().clone()))
            .collect();
        while let Some(id) = todo.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(scene) = state.scene(&id) else {
                continue;
            };
            for item in scene.items() {
                if item.id() == item_id {
                    return true;
                }
                let group = state
                    .source(item.source_id())
                    .and_then(|source| match source.kind() {
                        jstream_protocol::SourceKind::Scene { scene_id } => state.scene(scene_id),
                        _ => None,
                    });
                if let Some(group) = group.filter(|group| {
                    group.role() == jstream_protocol::SceneRole::Group
                        && group.options().share_space
                }) {
                    todo.push(group.id().clone());
                }
            }
        }
        false
    }

    /// `pilot.input`: takes the controls `client_id` holds for the scene family's pilot.
    fn pilot_input(
        &mut self,
        client_id: &ClientId,
        scene_id: &SceneId,
        controls: &jstream_protocol::PilotControls,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        if let Some((field, reason)) = controls.problem() {
            return Err(ProtocolError::invalid_argument(field, reason));
        }
        let family = self.pilot_family(scene_id)?;
        let now = self.live.now();
        match self.pilots.input(&family, client_id, controls, now) {
            Ok(took) => {
                if took {
                    self.subscribers.emit(
                        &Event::PilotChanged {
                            scene_id: family,
                            enabled: true,
                            driven: true,
                        },
                        wake,
                    );
                }
                self.wake_pilot();
                Ok(())
            }
            Err(crate::pilot::Refused::Off) => Err(ProtocolError::ActionFailed {
                reason: format!("pilot mode is off for scene `{family}`"),
            }),
            Err(crate::pilot::Refused::Driven) => Err(ProtocolError::ActionFailed {
                reason: format!("another session drives scene `{family}`'s pilot"),
            }),
        }
    }

    /// Lets go of the pilots `client_id` drove: its session ended. They stop where they
    /// are and stay on.
    fn forget_pilots(&mut self, client_id: &ClientId, wake: &mut Vec<Waker>) {
        for change in self.pilots.forget(client_id) {
            self.subscribers.emit(
                &Event::PilotChanged {
                    scene_id: change.family,
                    enabled: change.enabled,
                    driven: change.driven,
                },
                wake,
            );
        }
    }

    /// The scene of `family` shown now: the program scene, else the preview scene, when
    /// it is of the family, else the keyframe placed for it, else the family itself.
    fn pilot_shown(&self, family: &SceneId) -> SceneId {
        let state = self.graph.state();
        let in_family = |id: &&SceneId| {
            state
                .scene(id)
                .is_some_and(|scene| scene.variant_of().unwrap_or(scene.id()) == family)
        };
        self.studio
            .program()
            .filter(in_family)
            .or_else(|| self.studio.preview().filter(in_family))
            .or_else(|| self.graph.placed_keyframes().get(family))
            .unwrap_or(family)
            .clone()
    }

    /// Has each pilot follow a keyframe switch in its family: when the scene shown
    /// changes to one whose camera differs, the pilot glides from where it is to that
    /// camera over the transition running, at once when none is, and carries on from
    /// there. A keyframe that keeps the camera (one that only moves items) leaves the
    /// pilot where it is. Returns whether a pilot started a glide.
    fn pilot_follow_keyframes(&mut self, now: MediaTime) -> bool {
        let families: Vec<SceneId> = self.pilots.families().cloned().collect();
        let mut changed = false;
        for family in families {
            if !self.pilots.enabled(&family) {
                continue;
            }
            let shown = self.pilot_shown(&family);
            let was = self.pilots.shown(&family).cloned();
            if was.as_ref() == Some(&shown) {
                continue;
            }
            let state = self.graph.state();
            let camera_of = |id: &SceneId| {
                state
                    .scene(id)
                    .and_then(|scene| state.effective_camera(scene))
            };
            let to = camera_of(&shown);
            let glide = match &was {
                Some(was) if camera_of(was) != to => to,
                _ => None,
            };
            let over = self
                .studio
                .running()
                .map_or(0.0, |running| f64::from(running.run.duration_ms) / 1000.0);
            changed |= self.pilots.go_to(&family, shown, glide.as_ref(), over, now);
        }
        changed
    }

    /// Starts the `jstream-pilot` thread if a pilot needs stepping and it isn't running.
    fn wake_pilot(&mut self) {
        if !self.pilot_ticking && self.pilots.any() {
            self.pilot_ticking = spawn_pilot(self.shared.clone());
        }
    }

    /// Steps every pilot to now and publishes what changed. A pilot whose family can no
    /// longer be piloted (deleted, its camera gone or following a pointer) is forgotten
    /// at once, with no glide back, and `pilot.changed` says so. Returns whether a pilot
    /// is left to step.
    fn pilot_tick(&mut self, wake: &mut Vec<Waker>) -> bool {
        let gone: Vec<SceneId> = self
            .pilots
            .families()
            .filter(|family| !self.pilotable(family))
            .cloned()
            .collect();
        let mut changed = false;
        for family in gone {
            changed |= self.pilots.forget_family(&family);
            self.subscribers.emit(
                &Event::PilotChanged {
                    scene_id: family,
                    enabled: false,
                    driven: false,
                },
                wake,
            );
        }
        let now = self.live.now();
        changed |= self.pilot_follow_keyframes(now);
        let drawn = self.render.load();
        let live = self.render.load_live();
        changed |= self.pilots.tick(now, |family, near| {
            crate::snapshot::pilot_world(drawn.shot(), (family, near), now, &live)
        });
        if changed {
            self.publish_live();
        }
        self.pilot_interactions(now, wake);
        self.pilots.any()
    }

    /// Fires the `pilot` bindings each pilot met at `now` ([`crate::pilot::Pilots::interact`]):
    /// each bound action run as a MIDI binding's is, credited to the engine.
    fn pilot_interactions(&mut self, now: jstream_media::MediaTime, wake: &mut Vec<Waker>) {
        use jstream_protocol::{PilotOn, Trigger};
        // Each item a binding names, with whether one uses it and whether one walks
        // into or out of it.
        let mut named: BTreeMap<jstream_protocol::ItemId, (bool, bool)> = BTreeMap::new();
        for (trigger, _) in self.graph.state().bindings() {
            if let Trigger::Pilot { item_id, on } = trigger {
                let entry = named.entry(item_id.clone()).or_default();
                match on {
                    PilotOn::Use => entry.0 = true,
                    PilotOn::Enter | PilotOn::Exit => entry.1 = true,
                }
            }
        }
        let items: std::collections::BTreeSet<_> = named.keys().cloned().collect();
        let drawn = self.render.load();
        let live = self.render.load_live();
        let families: Vec<SceneId> = self.pilots.families().cloned().collect();
        let mut fire = Vec::new();
        for family in families {
            let boxes: Vec<_> =
                crate::snapshot::pilot_items(drawn.shot(), &family, now, &live, &items)
                    .into_iter()
                    .filter_map(|(item, solid)| {
                        let (uses, zone) = *named.get(&item)?;
                        Some((item, solid, uses, zone))
                    })
                    .collect();
            for (item_id, on) in self.pilots.interact(&family, &boxes) {
                let trigger = Trigger::Pilot { item_id, on };
                fire.extend(self.graph.state().trigger_actions(&trigger).iter().cloned());
            }
        }
        let by = ClientId::new(crate::history::ENGINE_CLIENT);
        for action in fire {
            let name = action.name();
            if let Err(error) = self.action(&by, &RequestId::new("binding"), action, wake) {
                tracing::debug!(%error, action = name, "a bound pilot action failed");
            }
        }
    }

    /// `scene.zoom_camera`: `steps` zoom steps for the follow camera of
    /// `scene_id`'s family, which the render thread takes on its next frame.
    fn zoom_camera(&mut self, scene_id: &SceneId, steps: i32) -> Result<(), ProtocolError> {
        let state = self.graph.state();
        let scene = state
            .scene(scene_id)
            .ok_or_else(|| ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: scene_id.as_str().to_owned(),
            })?;
        if !(-16..=16).contains(&steps) {
            return Err(ProtocolError::invalid_argument(
                "steps",
                "must be within -16..=16",
            ));
        }
        let family = scene.variant_of().unwrap_or(scene.id()).clone();
        if state
            .scene(&family)
            .and_then(|family| family.camera_follow())
            .is_none()
        {
            return Err(ProtocolError::ActionFailed {
                reason: format!("scene `{scene_id}` has no camera that follows the pointer"),
            });
        }
        *self.camera_zooms.entry(family).or_default() += i64::from(steps);
        self.publish_live();
        Ok(())
    }

    /// Sends the `live.changed` events due at `now` and releases the committed values
    /// the render thread has caught up with. Starts the live ticker if work remains,
    /// and returns when it should run next.
    fn live_tick(&mut self, now: Instant, wake: &mut Vec<Waker>) -> Option<Instant> {
        for event in self.gestures.due(now) {
            self.subscribers.emit(&event, wake);
        }
        // The show first: a sequence it starts is then ticked with the others.
        let cues = [self.show_tick(wake), self.timeline_tick(wake)]
            .into_iter()
            .flatten()
            .min();
        let cues = cues.map(|due| {
            let wait = crate::timelines::ns(due)
                .saturating_sub(crate::timelines::ns(self.live.now()))
                .max(0);
            Instant::now() + Duration::from_nanos(u64::try_from(wait).unwrap_or(0))
        });
        // The show's faders, after the show moved: a fade wants the next frame.
        let fades = if self.show.is_some() || !self.show_audio.is_empty() {
            self.show_audio_tick(wake)
        } else {
            None
        };
        let cues = [cues, fades].into_iter().flatten().min();
        let render = &self.render;
        if self
            .gestures
            .release(|generation| render.caught_up(generation))
        {
            self.publish_live();
        }
        let release = self.gestures.releasing().then(|| now + RELEASE_POLL);
        let next = [self.gestures.next_due(), release, cues]
            .into_iter()
            .flatten()
            .min();
        if next.is_some() && !self.ticking {
            self.ticking = spawn_live_ticker(self.shared.clone());
        }
        next
    }

    /// Runs a channel action: checks it as a binding would, and sets the
    /// channel's live value or switch. The `jstream-values` thread, which it starts if it
    /// isn't running, carries it to what follows the channel on its next tick.
    fn channel_action(&mut self, action: &Action) -> Result<(), ProtocolError> {
        if let Some((field, reason)) = action.channel_problem() {
            return Err(ProtocolError::invalid_argument(field, reason));
        }
        let now = Instant::now();
        // A channel the collection has just gained is followed before it is set.
        if let Some(engine) = self.shared.upgrade() {
            let midi = self.live.midi();
            self.channels.keep(
                &self.graph,
                midi.as_deref(),
                &engine.data,
                self.live.filter_assets().motion_heard(),
            );
        }
        let missing = |channel_id: &str| ProtocolError::NotFound {
            entity: EntityKind::Channel,
            id: channel_id.to_owned(),
        };
        let done = match action {
            Action::ChannelSetValue {
                channel_id,
                value,
                fade_ms,
            } => self
                .channels
                .set_value(channel_id, value.get(), *fade_ms, now)
                .map_err(|_| missing(channel_id)),
            Action::ChannelNudge {
                channel_id,
                by,
                fade_ms,
            } => self
                .channels
                .nudge(channel_id, by.get(), *fade_ms, now)
                .map_err(|_| missing(channel_id)),
            Action::ChannelSwitch { channel_id, to } => self
                .channels
                .switch(channel_id, *to)
                .map_err(|_| missing(channel_id)),
            _ => Ok(()),
        };
        self.wake_values();
        done
    }

    /// Follows the value bindings for one tick and, when the settings they
    /// give changed, draws and hears the collection with them. Returns whether to keep
    /// ticking: while the collection holds a binding or a value it drove is shown.
    fn values_tick(
        &mut self,
        now: Instant,
        data: &jstream_sources::LiveData,
        wake: &mut Vec<Waker>,
    ) -> Option<std::time::Duration> {
        // The timelines whose wait is over play first, then every playing
        // timeline's lanes move to where it is now.
        for id in self.sequences.due(now) {
            let by = ClientId::new(crate::history::ENGINE_CLIENT);
            let _ = self.timeline_play(&by, &RequestId::new("wait"), &id, None, wake);
        }
        let clock_ns = crate::timelines::ns(self.live.now());
        for id in self.timelines.ids() {
            let Some((_, info)) = self.graph.state().timeline(&id) else {
                continue;
            };
            if info.lanes.is_empty() {
                continue;
            }
            let Some(playing) = self.timelines.get(&id) else {
                continue;
            };
            let position = crate::timelines::schedule(info).position(playing.started_ns, clock_ns);
            self.channels.lanes_at(&id, position.ms, position.pass);
        }
        let midi = self.live.midi();
        // The channels first, so a value binding reads this tick's values. A
        // scene's channels start again when it goes on program.
        if self.channels_program.as_ref() != self.studio.program() {
            self.channels_program = self.studio.program().cloned();
            if let Some(program) = &self.channels_program {
                self.channels.scene_live(program);
            }
        }
        // The scopes the collection's audio inputs hear.
        let assets = self.live.filter_assets();
        let heard = assets.motion_heard();
        let settling = self
            .channels
            .tick(&self.graph, midi.as_deref(), data, heard, now);
        // The action bindings a MIDI input fired since the last tick,
        // each run as its call would be, credited to the engine.
        let mut fired = self.action_bindings.tick(&self.graph, midi.as_deref());
        // Then the data triggers, from senders whose state is used.
        fired.extend(self.data_triggers.tick(&self.graph, data, now));
        // Then the audio triggers, over the scopes the collection keeps.
        fired.extend(self.audio_triggers.tick(&self.graph, data, heard, now));
        let binding = ClientId::new(crate::history::ENGINE_CLIENT);
        for action in fired {
            let name = action.name();
            if let Err(error) = self.action(&binding, &RequestId::new("binding"), action, wake) {
                tracing::debug!(%error, action = name, "a bound action failed");
            }
        }
        let changed = self
            .driver
            .tick(&self.graph, midi.as_deref(), data, heard, now);
        if changed && self.refresh_shown() {
            self.redraw();
        }
        // The PTZ axes the bindings drive: aims, never edits.
        self.ptz.follow_axes(self.driver.aims());
        // The triggers last, so a channel trigger sees this tick's value.
        let program = self.studio.program().cloned();
        let orders = self.sequences.check(
            &self.graph,
            program.as_ref(),
            |id| self.channels.level(id),
            now,
        );
        let by = ClientId::new(crate::history::ENGINE_CLIENT);
        for order in orders {
            match order {
                crate::sequences::Order::Play {
                    timeline_id,
                    delay_ms: 0,
                } => {
                    let _ = self.timeline_play(
                        &by,
                        &RequestId::new("trigger"),
                        &timeline_id,
                        None,
                        wake,
                    );
                }
                crate::sequences::Order::Play {
                    timeline_id,
                    delay_ms,
                } => {
                    let _ = self.timeline_wait(&timeline_id, delay_ms);
                }
                crate::sequences::Order::Stop { timeline_id } => {
                    let _ = self.timeline_stop(&timeline_id, wake);
                }
            }
        }
        let busy =
            self.needs_values() || !self.driver.edits().is_empty() || !self.channels.is_empty();
        if !busy {
            return None;
        }
        // About a frame at 60 fps while a lane plays, so a fade has no
        // visible steps; and the same while a channel's value or a binding's
        // setting is still moving (a control turned, its smoothing settling), so smoothed
        // motion has none either.
        let timelines = &self.timelines;
        Some(
            if settling
                || changed
                || self
                    .channels
                    .lanes_playing(|id| timelines.get(id).is_some())
            {
                std::time::Duration::from_micros(16_667)
            } else {
                crate::value_bindings::EVERY
            },
        )
    }

    /// Brings the program mixer in line with the collection's audio as drawn (the open
    /// gestures' settings and the placed scenes' switched keyframes, so a child
    /// a switched keyframe hides is not heard), the audio sources' inputs included.
    fn route_audio(&mut self) {
        let inputs = self.audio.inputs();
        let drawn = self.shown.as_ref().unwrap_or(&self.graph);
        self.routing
            .sync(drawn.state(), self.studio.program(), &inputs);
    }

    /// Emits a `meters.tick` if the program mixer runs, first routing any audio source
    /// input the program stage opened since the last one.
    fn emit_meters(&mut self, wake: &mut Vec<Waker>) {
        if self.audio.take_inputs_changed() {
            self.route_audio();
        }
        let inputs = self.audio.inputs();
        let drawn = self.shown.as_ref().unwrap_or(&self.graph);
        let meters = self.routing.meters(drawn.state(), &inputs);
        drop(inputs);
        if let Some((sources, buses)) = meters {
            self.subscribers
                .emit(&Event::MetersTick { sources, buses }, wake);
        }
    }

    fn emit_stats(
        &mut self,
        drops: DropCounts,
        load: EngineLoad,
        mut outputs: Vec<OutputStatsInfo>,
        wake: &mut Vec<Waker>,
    ) {
        // A live link that is down makes its output poor, whatever it lost.
        for output in &mut outputs {
            if self.outputs.state(&output.output_id) == Ok(OutputState::Reconnecting) {
                output.health = OutputHealth::Poor;
            }
        }
        self.stats_seq = self.stats_seq.saturating_add(1);
        // The output stage runs for the running outputs' frames only, each drawn as
        // its run started.
        let running = self.outputs.running();
        self.started_frames.retain(|id, _| running.contains(id));
        let chains = self.render.load().shot().chain_cost(
            self.started_frames
                .values()
                .map(|(mix, owner)| (mix.as_ref(), owner.as_ref())),
        );
        self.subscribers.emit(
            &Event::StatsTick {
                seq: self.stats_seq,
                drops,
                load: Some(load),
                chains: Some(chains),
                outputs,
            },
            wake,
        );
    }
}

impl PreviewSource for Shared {
    fn current(&self) -> Current {
        let state = lock(&self.state);
        let program = state.render.load();
        self.hear_program(&state, program.shot(), state.live.now());
        Current {
            program,
            scenes: Arc::clone(&state.scene_shots),
            sources: Arc::clone(&state.source_shots),
            live: state.render.load_live(),
            rev: state.graph.rev(),
            at: state.live.now(),
        }
    }

    fn meter(&self) -> DrawMeter {
        // The hub's pictures are guarded against a pack that runs too long on the GPU
        // as the program stage's are (#349).
        let mut meter = self.profile.preview_meter();
        meter.guard_passes();
        meter
    }

    fn slow_pass(&self, slow: crate::runtime::SlowPass) {
        self.effect_slow(slow);
    }
}

impl Shared {
    /// Follows `shot`'s motion controls to `at` for a picture drawn on the control side,
    /// when no render thread follows them (no output runs): without it, a data, MIDI or
    /// audio modifier would draw each control as it reads this instant, unsmoothed.
    /// Called under the collection lock; its own lock is a leaf.
    fn hear_program(
        &self,
        state: &State,
        shot: &crate::snapshot::Shot,
        at: jstream_media::MediaTime,
    ) {
        if !state.render.following() {
            hear_scene(&mut lock(&self.hearing), shot.audio(), at);
        }
    }

    /// Changes the captures' sizes and announces the sources whose size that changes,
    /// waking the subscribers once the collection lock is released.
    fn capture_sizes(&self, change: impl FnOnce(&mut BTreeMap<CaptureKey, FrameSize>)) {
        let mut wake = Vec::new();
        {
            let mut state = lock(&self.state);
            change(&mut state.capture_sizes);
            state.sync_sizes(&mut wake);
            state.feed_pages();
        }
        wake_all(wake);
    }

    /// Takes in a change to the collection: [`Engine::autosave`].
    fn autosave(&self) {
        let mut file = lock(&self.collection_file);
        let Some(file) = file.as_mut() else {
            return;
        };
        let (rev, json) = {
            let state = lock(&self.state);
            if state.graph.rev() <= file.seen() {
                return;
            }
            (state.graph.rev(), state.graph.to_collection_json())
        };
        self.took_in(file, rev, &json);
    }

    /// Takes in the collection even though `rev` hasn't moved: for the show scene
    /// marker, which the file keeps but which is no revision.
    fn save_marker(&self) {
        let mut file = lock(&self.collection_file);
        let Some(file) = file.as_mut() else {
            return;
        };
        let (rev, json) = {
            let state = lock(&self.state);
            (state.graph.rev(), state.graph.to_collection_json())
        };
        self.took_in(file, rev, &json);
    }

    /// [`CollectionFile::changed`] on `file`, whose lock the caller holds, telling every
    /// client when the project's unsaved flag changes.
    fn took_in(&self, file: &mut CollectionFile, rev: Rev, json: &str) {
        let flipped = match file.changed(rev, json) {
            Ok(flipped) => flipped,
            Err(err) => {
                tracing::error!(path = %file.path().display(), error = %err, "the unsaved changes were not kept");
                // Unsaved all the same, which the flag already says.
                false
            }
        };
        if flipped {
            self.unsaved_changed(file.unsaved());
        }
    }

    /// `collection.save`: writes the collection over the open project's file.
    ///
    /// # Errors
    /// `unsupported` without a project file, `action_failed` when it can't be written.
    fn save_project(&self) -> Result<(), ProtocolError> {
        let mut file = lock(&self.collection_file);
        let Some(file) = file.as_mut() else {
            return Err(unsupported("collection.save"));
        };
        let (rev, json) = {
            let state = lock(&self.state);
            (state.graph.rev(), state.graph.to_collection_json())
        };
        let was = file
            .save(rev, &json)
            .map_err(|err| ProtocolError::ActionFailed {
                reason: format!(
                    "cannot write the collection file {}: {err}",
                    file.path().display()
                ),
            })?;
        if was {
            self.unsaved_changed(false);
        }
        Ok(())
    }

    /// Tells every client that the open project's unsaved flag is now `unsaved`.
    fn unsaved_changed(&self, unsaved: bool) {
        let mut wake = Vec::new();
        lock(&self.state)
            .subscribers
            .emit(&Event::CollectionUnsavedChanged { unsaved }, &mut wake);
        wake_all(wake);
    }

    /// Applies a change to the effect packs: their kinds to `kind.list`, their effects
    /// (the quarantined ones left out) to the chains, then re-plans.
    fn install_effects(&self, update: crate::effect_packs::Update) {
        let mut wake = Vec::new();
        let mut save = false;
        {
            let mut state = lock(&self.state);
            // Every caller installs under the packs' lock, so updates come in order; one
            // older than the last would put back what a newer one (a blame) took out.
            if update.seq <= state.effects_seq {
                tracing::warn!(
                    seq = update.seq,
                    installed = state.effects_seq,
                    "an effect-pack update older than the installed one was ignored"
                );
                return;
            }
            state.effects_seq = update.seq;
            let changed = !update.removed.is_empty()
                || !update.described.is_empty()
                || state.quarantined != update.quarantined;
            // The version each changed kind had, for the filters stored by it.
            let before: BTreeMap<String, Option<u32>> = update
                .described
                .iter()
                .map(|kind| {
                    let id = kind.kind_id.clone();
                    let version = state.graph.kind(&id).map(|k| k.version);
                    (id, version)
                })
                .collect();
            state.graph = std::mem::take(&mut state.graph)
                .without_kinds(update.removed.iter().map(String::as_str))
                .with_kinds(update.described);
            // Sources and filters of a changed kind follow its renames (#1353, #1412): one
            // loaded before its pack, or one a reload raised the version of. A new
            // version is logged even when nothing moved, so an undo step still holding a
            // deleted filter's or source's old settings conflicts with it (#1418).
            let migrations = &update.migrations;
            let upgraded = state.graph.upgrade_kinds(&before, &|kind, stored, from| {
                migrations.get(kind)?.migrate(stored, from)
            });
            if let Some(upgraded) = upgraded {
                if !upgraded.set.is_empty() {
                    tracing::info!(
                        rev = %upgraded.rev,
                        changed = upgraded.set.len(),
                        "stored settings moved to their pack kind's current version"
                    );
                }
                // A shader source's new settings (its size among them) reach its live
                // source as after any batch.
                if upgraded
                    .set
                    .iter()
                    .any(|edit| matches!(edit, Edit::SourceSetSettings { .. }))
                {
                    let state = &mut *state;
                    state.refresh_shown();
                    let drawn = state.shown.as_ref().unwrap_or(&state.graph);
                    state.live.sync(drawn.state());
                }
                state.history.record_engine(upgraded.rev, upgraded.touched);
                state.subscribers.emit(
                    &Event::StateChanged {
                        rev: upgraded.rev,
                        client_id: ClientId::new(crate::history::ENGINE_CLIENT),
                        request_id: None,
                        cause: None,
                    },
                    &mut wake,
                );
                save = true;
            }
            state.quarantined = update.quarantined;
            if changed {
                state.subscribers.emit(
                    &Event::KindsChanged {
                        cause: KindsCause::EffectPacks,
                    },
                    &mut wake,
                );
            }
            state.live.set_effects(update.effects, update.sources);
            state.publish_render();
            state.sync_sizes(&mut wake);
            state.feed_pages();
        }
        wake_all(wake);
        if save {
            self.autosave();
        }
    }

    /// A pack kind that ran too long on the GPU, on the program stage or in a preview
    /// (#349): quarantines it as a kind blamed for a device loss is, re-plans without
    /// it, then sends `gpu.effect_slow`.
    fn effect_slow(&self, slow: crate::runtime::SlowPass) {
        let crate::runtime::SlowPass {
            kind_id,
            took,
            limit,
        } = slow;
        tracing::warn!(
            kind = %kind_id,
            ?took,
            ?limit,
            "an effect-pack kind ran too long on the GPU"
        );
        // Under the packs' lock, as for a device loss. A late report of a kind already
        // quarantined is dropped: it is no second blame (`blame_slow`).
        let mut packs = lock(&self.effect_packs);
        let quarantined = match packs.as_mut().map(|packs| packs.blame_slow(&kind_id)) {
            Some(Some(crate::effect_packs::Blame {
                quarantined,
                update,
                ..
            })) => {
                if let Some(update) = update {
                    self.install_effects(update);
                }
                quarantined
            }
            Some(None) => return,
            None => Vec::new(),
        };
        drop(packs);
        let micros =
            |time: std::time::Duration| u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
        let mut wake = Vec::new();
        lock(&self.state).subscribers.emit(
            &Event::GpuEffectSlow {
                kind_id,
                took_us: micros(took),
                limit_us: micros(limit),
                quarantined,
            },
            &mut wake,
        );
        wake_all(wake);
    }

    /// A GPU device loss on the program stage (#349): blames the pack kinds it drew,
    /// quarantines them and re-plans without them, then sends `gpu.device_lost`.
    fn device_lost(&self, loss: crate::runtime::DeviceLoss) {
        let crate::runtime::DeviceLoss {
            cause,
            drawn,
            recovering,
            handled,
        } = loss;
        // Installed under the packs' lock, so a poll's update computed before the blame
        // can't land after it and draw the blamed effect again.
        let mut packs = lock(&self.effect_packs);
        let (blamed, quarantined) = match packs.as_mut().map(|packs| packs.blame(&drawn)) {
            Some(crate::effect_packs::Blame {
                blamed,
                quarantined,
                update,
            }) => {
                if let Some(update) = update {
                    self.install_effects(update);
                }
                (blamed, quarantined)
            }
            None => (Vec::new(), Vec::new()),
        };
        drop(packs);
        // The render snapshot without the quarantined kinds is published: the render
        // thread may draw on its new device.
        drop(handled);
        let mut wake = Vec::new();
        lock(&self.state).subscribers.emit(
            &Event::GpuDeviceLost {
                cause,
                blamed,
                quarantined,
                recovering,
            },
            &mut wake,
        );
        wake_all(wake);
    }

    /// Re-plans now and announces the sizes that changed, waking the subscribers once
    /// the collection lock is released.
    fn replan_and_sync(&self) {
        let mut wake = Vec::new();
        {
            let mut state = lock(&self.state);
            state.publish_render();
            state.sync_sizes(&mut wake);
            state.feed_pages();
        }
        wake_all(wake);
        flush_warm(self);
    }
}

impl LiveHost for Shared {
    fn install(&self, built: Built) {
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let mut wake = Vec::new();
        if state.live.install(built) {
            // A source built with audio of its own is recorded from now on.
            state
                .audio
                .sync(state.graph.state(), state.own_audio(state.graph.state()));
            state.publish_render();
            state.sync_sizes(&mut wake);
            state.feed_pages();
        }
        drop(guard);
        wake_all(wake);
        // A warm scene whose sources have all settled now is drawn ahead.
        flush_warm(self);
    }

    fn install_asset(&self, loaded: LoadedAsset) {
        let mut wake = Vec::new();
        {
            let mut state = lock(&self.state);
            if state.live.install_asset(loaded) {
                // The plan can take a source's new frame, and so a new size.
                state.publish_render();
                state.sync_sizes(&mut wake);
                state.feed_pages();
            } else {
                // A failed load changes no plan, but `filter.assets` reports it.
                state.sync_filter_assets(&mut wake);
            }
        }
        wake_all(wake);
    }

    fn replan(&self) {
        self.replan_and_sync();
    }
}

impl Drop for State {
    /// Ends every subscription when the engine goes away.
    fn drop(&mut self) {
        self.subscribers.close_all();
    }
}

/// How often the live ticker checks whether the render thread has caught up with a
/// committed gesture's snapshot.
const RELEASE_POLL: Duration = Duration::from_millis(4);

/// Sends `jtunnel.senders_changed` for each change the JTunnel receiver reports on
/// `heard`, until that receiver stops (its sender is dropped with it) or the engine goes.
/// The receiver's thread never takes the engine's lock: this one does.
fn spawn_jtunnel_events(shared: Weak<Shared>, heard: std::sync::mpsc::Receiver<()>) {
    let started = thread::Builder::new()
        .name("jstream-jtunnel-events".into())
        .spawn(move || {
            while heard.recv().is_ok() {
                let Some(engine) = shared.upgrade() else {
                    return;
                };
                let mut wake = Vec::new();
                lock(&engine.state)
                    .subscribers
                    .emit(&Event::JtunnelSendersChanged {}, &mut wake);
                drop(engine);
                wake_all(wake);
            }
        });
    if let Err(error) = started {
        tracing::warn!(%error, "the JTunnel senders' events could not start; `jtunnel.senders` still answers");
    }
}

/// Starts the `jstream-tempo` thread: it publishes the every-input MIDI tempo as the
/// `tempo.*` shared values until the engine is gone. Returns whether it
/// started.
fn spawn_tempo(shared: Weak<Shared>, midi: Arc<jstream_sources::MidiInputs>) -> bool {
    let started = thread::Builder::new()
        .name("jstream-tempo".into())
        .spawn(move || {
            let mut published = crate::tempo::Published::default();
            loop {
                thread::sleep(crate::tempo::EVERY);
                let Some(engine) = shared.upgrade() else {
                    return;
                };
                let Some((reading, now_ms)) = crate::tempo::read(&midi) else {
                    continue;
                };
                let next = published.next(reading.as_ref(), now_ms);
                if next == published {
                    continue;
                }
                let mut wake = Vec::new();
                let all = lock(&engine.state).publish_tempo(&next.changes(&published), &mut wake);
                drop(engine);
                wake_all(wake);
                // A refused value stays unpublished, so the next look tries it again; the
                // ones set this time are then unchanged and send nothing.
                if all {
                    published = next;
                }
            }
        });
    if let Err(error) = &started {
        tracing::warn!(%error, "the tempo values could not start");
    }
    started.is_ok()
}

/// Starts the `jstream-values` thread: it ticks the value bindings every
/// [`crate::value_bindings::EVERY`] until the collection holds none and nothing they
/// drove is still shown, or the engine is gone. Returns whether it started; if it
/// didn't, the next change of the collection tries again.
fn spawn_values(shared: Weak<Shared>) -> bool {
    let started = thread::Builder::new()
        .name("jstream-values".into())
        .spawn(move || {
            let mut every = crate::value_bindings::EVERY;
            loop {
                thread::sleep(every);
                let Some(engine) = shared.upgrade() else {
                    return;
                };
                let mut wake = Vec::new();
                {
                    let mut state = lock(&engine.state);
                    match state.values_tick(Instant::now(), &engine.data, &mut wake) {
                        Some(next) => every = next,
                        None => {
                            state.values_ticking = false;
                            drop(state);
                            wake.into_iter().for_each(Waker::wake);
                            return;
                        }
                    }
                }
                wake.into_iter().for_each(Waker::wake);
            }
        });
    if let Err(error) = &started {
        tracing::warn!(%error, "the value bindings could not start");
    }
    started.is_ok()
}

/// Starts the `jstream-pilot` thread: it steps the pilots every
/// [`crate::pilot::EVERY`] until none is left or the engine is gone. Returns whether it
/// started; if it didn't, the next pilot call tries again.
fn spawn_pilot(shared: Weak<Shared>) -> bool {
    let started = thread::Builder::new()
        .name("jstream-pilot".into())
        .spawn(move || {
            loop {
                thread::sleep(crate::pilot::EVERY);
                let Some(engine) = shared.upgrade() else {
                    return;
                };
                let mut wake = Vec::new();
                let mut state = lock(&engine.state);
                let more = state.pilot_tick(&mut wake);
                if !more {
                    state.pilot_ticking = false;
                }
                drop(state);
                drop(engine);
                wake_all(wake);
                if !more {
                    return;
                }
            }
        });
    if let Err(error) = &started {
        tracing::warn!(%error, "the pilot could not start");
    }
    started.is_ok()
}

/// Starts `jstream-live`, which runs [`State::live_tick`] when it is next due, until
/// nothing is left to send or release or the engine is gone. Returns whether it
/// started; if it didn't, the work waits for the next live call or commit.
fn spawn_live_ticker(shared: Weak<Shared>) -> bool {
    let started = thread::Builder::new()
        .name("jstream-live".into())
        .spawn(move || live_ticker(&shared));
    if let Err(error) = &started {
        tracing::warn!(%error, "the live ticker could not start");
    }
    started.is_ok()
}

fn live_ticker(shared: &Weak<Shared>) {
    loop {
        let Some(engine) = shared.upgrade() else {
            return;
        };
        let mut wake = Vec::new();
        let (next, save, rev) = {
            let mut state = lock(&engine.state);
            let next = state.live_tick(Instant::now(), &mut wake);
            if next.is_none() {
                state.ticking = false;
            }
            (
                next,
                std::mem::take(&mut state.save_pending),
                state.ticker_rev,
            )
        };
        if save {
            engine.autosave();
        }
        drop(engine);
        wake_all(wake);
        let Some(at) = next else {
            return;
        };
        if !wait_for_tick(shared, at, rev) {
            return;
        }
    }
}

/// The longest the live ticker waits holding the engine alive: past it, it lets go and
/// takes it again, so an engine being dropped is not kept for a far cue.
const TICKER_HOLD: Duration = Duration::from_millis(250);

/// Waits until `at`, or until a call moves the ticker's plan ([`State::start_ticker`]
/// counts it in `ticker_rev`, which was `rev` when the plan was made). False once the
/// engine is gone.
fn wait_for_tick(shared: &Weak<Shared>, at: Instant, rev: u64) -> bool {
    loop {
        let Some(engine) = shared.upgrade() else {
            return false;
        };
        let now = Instant::now();
        let state = lock(&engine.state);
        if state.ticker_rev != rev || now >= at {
            return true;
        }
        let wait = at.saturating_duration_since(now).min(TICKER_HOLD);
        let (state, _) = engine
            .ticker
            .wait_timeout(state, wait)
            .unwrap_or_else(PoisonError::into_inner);
        if state.ticker_rev != rev {
            return true;
        }
    }
}

/// Why a live `send.set` to a send that doesn't exist is refused.
const NO_SEND: &str = "names no send from this source to this bus; a live value only \
                       changes an existing send's gain, so add the send in a batch";

/// Refuses a `source.set_settings` or `filter.set_settings` value that names a setting
/// its kind doesn't mark `live`, as `values.<n>.patch.<param>`, and
/// a `send.set` to a send that doesn't exist, as `values.<n>.bus_id`, since a live value
/// would otherwise route the source into a new bus with no undo step. A source, filter
/// or setting that doesn't exist is left to the collection's own check.
fn check_live_settings(graph: &Graph, values: &[Edit]) -> Result<(), ProtocolError> {
    for (at, value) in values.iter().enumerate() {
        let (kind, patch) = match value {
            Edit::SourceSetSettings { source_id, patch } => {
                let Some(source) = graph.state().source(source_id) else {
                    continue;
                };
                let jstream_protocol::SourceKind::Builtin { kind } = source.kind() else {
                    continue;
                };
                (kind.as_str(), patch)
            }
            Edit::FilterSetSettings {
                owner,
                filter_id,
                patch,
            } => {
                let Some(filter) = graph.state().filter(owner, filter_id) else {
                    continue;
                };
                (filter.kind(), patch)
            }
            Edit::SendSet {
                source_id, bus_id, ..
            } => {
                // A live value changes a send's gain; it never adds a send.
                if graph.state().send(source_id, bus_id).is_none() {
                    return Err(ProtocolError::invalid_argument(
                        format!("values.{at}.bus_id"),
                        NO_SEND,
                    ));
                }
                continue;
            }
            _ => continue,
        };
        let Some(descriptor) = graph.kind(kind) else {
            continue;
        };
        for (id, _) in patch.iter() {
            if descriptor.param(id).is_some_and(|p| !p.live) {
                return Err(ProtocolError::invalid_argument(
                    format!("values.{at}.patch.{id}"),
                    "is not a live setting of its kind; send it in a batch",
                ));
            }
        }
    }
    Ok(())
}

/// A `live.set` value's error, named as the value: the graph names a batch's edits
/// `edits.<n>`, and `live.set` carries them as `values.<n>`.
fn values_error(error: ProtocolError) -> ProtocolError {
    match error {
        ProtocolError::InvalidArgument {
            field,
            reason,
            blockers,
        } => ProtocolError::InvalidArgument {
            field: match field.strip_prefix("edits.") {
                Some(rest) => format!("values.{rest}"),
                None => field,
            },
            reason,
            blockers,
        },
        other => other,
    }
}

/// The longest stream key `output.set_key` accepts, in bytes.
const MAX_KEY_LEN: usize = 1024;

/// Checks a stream key's shape. The reasons are fixed text: they never repeat the key.
fn check_key(key: &SecretString) -> Result<(), ProtocolError> {
    let key = key.expose();
    let reason = if key.is_empty() {
        "must not be empty"
    } else if key.len() > MAX_KEY_LEN {
        "must be at most 1024 bytes"
    } else if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        "must not contain whitespace or control characters"
    } else if !key.is_ascii() {
        // No streaming service issues one; a leading U+FEFF is the usual case (#441).
        "must contain only ASCII characters"
    } else {
        return Ok(());
    };
    Err(ProtocolError::invalid_argument("key", reason))
}

fn no_key_store() -> ProtocolError {
    ProtocolError::ActionFailed {
        reason: "this engine has no credential store for stream keys".into(),
    }
}

/// A platform capture target as `capture.targets` reports it, or `None` for a kind of
/// target no source kind captures.
fn capture_target_info(info: CaptureTargetInfo) -> Option<jstream_protocol::CaptureTargetInfo> {
    let (kind, target) = match info.target {
        CaptureTarget::Display(id) => (CaptureTargetKind::Display, id),
        CaptureTarget::Window(id) => (CaptureTargetKind::Window, id),
        CaptureTarget::Spout(id) => (CaptureTargetKind::Spout, id),
        _ => return None,
    };
    Some(jstream_protocol::CaptureTargetInfo {
        kind,
        target: target.as_str().to_owned(),
        name: info.name,
        size: info.size.map(|size| PixelSize {
            width: size.width(),
            height: size.height(),
        }),
        primary: info.primary,
        formats: Vec::new(),
        controls: Vec::new(),
    })
}

/// The audio devices as `capture.targets` reports them: the inputs, then the outputs,
/// each in the order the platform lists them, with `primary` marking the system's
/// default of each direction.
fn audio_target_infos(
    devices: Vec<jstream_platform::AudioDeviceInfo>,
) -> impl Iterator<Item = jstream_protocol::CaptureTargetInfo> {
    let (inputs, outputs): (Vec<_>, Vec<_>) = devices
        .into_iter()
        .partition(|d| d.direction == jstream_platform::AudioDirection::Input);
    let info = |kind| {
        move |device: jstream_platform::AudioDeviceInfo| jstream_protocol::CaptureTargetInfo {
            kind,
            target: device.id.as_str().to_owned(),
            name: device.name,
            size: None,
            primary: device.is_default,
            formats: Vec::new(),
            controls: Vec::new(),
        }
    };
    let inputs = inputs.into_iter().map(info(CaptureTargetKind::AudioInput));
    let outputs = outputs
        .into_iter()
        .map(info(CaptureTargetKind::AudioOutput));
    inputs.chain(outputs)
}

/// A video device as `capture.targets` reports it, with the formats the engine reads
/// of it (MJPEG among them, as every platform's codecs decode it) and its camera
/// controls. A device whose formats or controls can't be read is listed without them.
fn device_target_info(
    devices: &dyn VideoDevices,
    device: VideoDeviceInfo,
) -> jstream_protocol::CaptureTargetInfo {
    let formats = match devices.formats(&device.id) {
        Ok(formats) => formats
            .iter()
            .filter(|format| crate::runtime::readable_format(format, true))
            .filter_map(|format| {
                Some(CaptureFormatInfo {
                    width: format.size.width(),
                    height: format.size.height(),
                    fps: (crate::runtime::format_fps(format) * 100.0).round() / 100.0,
                    pixel_format: crate::runtime::pixel_format_name(format.encoding)?.to_owned(),
                })
            })
            .collect(),
        Err(err) => {
            tracing::warn!(device = %device.id, error = %err, "listing the video device's formats");
            Vec::new()
        }
    };
    let controls = match devices.controls(&device.id) {
        Ok(controls) => controls
            .into_iter()
            .map(|c| jstream_protocol::CameraControlInfo {
                name: c.id.name().to_owned(),
                min: c.min,
                max: c.max,
                step: c.step,
                default: c.default,
                value: c.value,
                auto: c.auto,
            })
            .collect(),
        Err(err) => {
            tracing::warn!(device = %device.id, error = %err, "listing the video device's camera controls");
            Vec::new()
        }
    };
    jstream_protocol::CaptureTargetInfo {
        kind: CaptureTargetKind::Device,
        target: device.id.as_str().to_owned(),
        name: device.name,
        size: None,
        primary: false,
        formats,
        controls,
    }
}

/// The run an item shown or hidden by `item.show`, `item.hide` or `item.toggle` moves
/// with: a Move over the default preset's duration and easing, in which
/// `inherit` takes the preset's `unmatched`, or no animation when its kind has none (a
/// `cut`, a `stinger`, a pack's). `None` when the preset lasts no time.
fn item_run(graph: &Graph) -> Option<transition::Run> {
    preset_run(graph, graph.state().default_preset())
}

/// [`item_run`] with preset `preset_id`: `None` for one with no length, or none.
fn preset_run(
    graph: &Graph,
    preset_id: &jstream_protocol::TransitionPresetId,
) -> Option<transition::Run> {
    let state = graph.state();
    let preset_id = preset_id.clone();
    let preset = state.preset(&preset_id)?;
    if preset.duration_ms() == 0 {
        return None;
    }
    let unmatched = match preset.kind() {
        jstream_protocol::FADE | jstream_protocol::MOVE => {
            jstream_protocol::TransitionEffect::from_setting(preset.settings().get("unmatched"))
        }
        _ => jstream_protocol::TransitionEffect::None,
    };
    Some(transition::Run {
        preset_id,
        pairs: true,
        duration_ms: preset.duration_ms(),
        easing: preset.easing(),
        unmatched,
        stagger_ms: 0,
        stinger: None,
        orbit: false,
    })
}

/// An error from the `item.set_visible` an item action applies, with its field named
/// as the action's (`scene_id`, not `edits.0.scene_id`).
/// What `source.mute` or `bus.mute` mutes.
enum Muting {
    Source(jstream_protocol::SourceId),
    Bus(jstream_protocol::BusId),
}

fn action_field(error: ProtocolError) -> ProtocolError {
    match error {
        ProtocolError::InvalidArgument {
            field,
            reason,
            blockers,
        } => ProtocolError::InvalidArgument {
            field: field
                .strip_prefix("edits.0.")
                .map(str::to_owned)
                .unwrap_or(field),
            reason,
            blockers,
        },
        other => other,
    }
}

/// Why `call` fails while the media clock is held or, released, still `lead` ahead of
/// real time: an output follows real time.
fn clock_held(call: &str, lead: std::time::Duration) -> ProtocolError {
    ProtocolError::ActionFailed {
        reason: format!(
            "the clock is held or still ahead of real time after a frame-by-frame render \
             ({} ms ahead), and an output follows real time: send `clock.release` and \
             wait for real time to catch up before `{call}`",
            lead.as_millis()
        ),
    }
}

/// The longest `clock.step`, in milliseconds.
const MAX_CLOCK_STEP_MS: u32 = 10_000;

/// A protocol variant added after this engine was written.
/// `unsupported`, for the calls that concern the listener's credentials (`pairing.start`,
/// `device.list`, `device.revoke`) and the UI settings it keeps (`ui_settings.get`,
/// `ui_settings.set`): the server in front of the engine answers them,
/// so one that reaches the engine came from a client with no server between.
fn served_by_the_server(call: &str) -> ProtocolError {
    ProtocolError::Unsupported { call: call.into() }
}

/// `unsupported` for `call`: the host named no collection file.
fn unsupported(call: &str) -> ProtocolError {
    ProtocolError::Unsupported { call: call.into() }
}

/// Whether anything is at `path`, a dangling link included.
fn fs_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// `already_exists` for the file at `path`: a project is only ever made as a new file.
/// Which project call [`Engine::collection_switch`] answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    /// `collection.open`.
    Open,
    /// `collection.new`.
    New,
    /// `collection.revert`: the open file again, without its unsaved changes.
    Revert,
}

fn file_exists(path: &str) -> ProtocolError {
    ProtocolError::AlreadyExists {
        entity: EntityKind::File,
        id: path.to_owned(),
    }
}

/// The error for a project file at `target` that could not be written: `already_exists`
/// when another file took the path first.
fn written_error(err: &std::io::Error, path: &str, target: &Path) -> ProtocolError {
    if err.kind() == std::io::ErrorKind::AlreadyExists {
        return file_exists(path);
    }
    ProtocolError::ActionFailed {
        reason: format!(
            "cannot write the collection file {}: {err}",
            target.display()
        ),
    }
}

fn not_implemented(what: &str) -> ProtocolError {
    ProtocolError::Internal {
        reason: format!("the engine does not implement {what} yet"),
    }
}

/// Whether `scene_id` names a keyframe scene of `state`.
fn is_keyframe(state: &jstream_graph::State, scene_id: &SceneId) -> bool {
    state
        .scene(scene_id)
        .is_some_and(|scene| scene.variant_of().is_some())
}
