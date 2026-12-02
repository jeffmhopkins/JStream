<!-- @doc
id = "CRATE-jstream-core"
title = "jstream-core"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-core

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-core/src/lib.rs"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-core"]
-->

The engine ([ADR-0001](../../docs/adr/0001-library-first-engine.md)): `Engine` owns the
collection's scene graph and executes every protocol call against it, and
`InProcessControl` serves it through the `Control` trait in the same process. Layer 5,
the top library layer ([ARCH › Crate map](../../docs/ARCHITECTURE.md#crate-map)): only
the host apps may depend on it, and the clients (`jstream-server`, `jstream-mcp`,
`jstream-cli`, `jstream-ui`) never do ([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)); a
host hands them an `InProcessControl` as a `dyn Control`.

The control plane is the scene graph, the sessions, `video.snapshot` and the frame
sheets (`video.frames`, `scene.switch_and_watch`).
`output.start` runs the media pipeline when the host calls
`with_backends` and gives it a publish target (`with_publish` or
`with_publish_opener`); a recording output needs no publish target, nor does a
virtual camera, which publishes to the backends' `VcamSink`, nor a cast, which finds
its device on the network itself. Without backends, an output action stays the placeholder
state machine.

Its modules are listed by area, each area a section of its own that covers its files, so
a change to one module stales only its area: [the engine, sessions and
history](#contents-engine), [sign-in, logs and the collection file](#contents-records),
[audio filters and plugins](#contents-plugins), [live sources and
snapshots](#contents-sources), [motion, scenes and timelines](#contents-motion), [the
pipeline, outputs and stats](#contents-media) and [tests](#contents-tests).

Not here yet: live audio values (faders), the audio and outputs snapshots, and the
platform's Windows devices. See
[Not yet](#not-yet).

Why a crate: it is the crate map's layer-5 engine, the one crate allowed to depend on
every subsystem, and it must sit above `jstream-server` and `jstream-mcp` so that none
of the clients can reach it.

<a id="contents-engine"></a>
## Contents: the engine, sessions and history
<!-- @section
covers = ["crates/jstream-core/src/engine.rs", "crates/jstream-core/src/events.rs", "crates/jstream-core/src/gesture.rs", "crates/jstream-core/src/history.rs", "crates/jstream-core/src/kinds.rs", "crates/jstream-core/src/session.rs"]
-->

- **Engine** (`engine.rs`): `Engine`, a cloneable handle to one engine, built with
  `Engine::new()`, `with_output(id)`, `with_backends`, `with_publish`,
  `with_publish_opener`, `with_key_store`, `with_youtube`, `with_audit`,
  `with_history_limit`, `with_browser` (the browser engine `browser` sources and their
  `youtube_chat` preset open pages in), `with_recordings_folder` and
  `with_last_recording_file` (folder recordings' own folder and the last recording's
  encoding, `recordings.rs`, ADR-0262; see *Outputs*) and `with_collection_file`;
  `move_collection_file` (a host's default project moving, ADR-0163); `set_process_cpu`,
  `set_process_gpu` and `start_stats_heartbeat` (`stats.tick`'s load, below); `start_jtunnel`,
  `stop_jtunnel` and `jtunnel_stats` (the JTunnel receiver, off until a host starts
  it, and started again or stopped whenever the host's setting changes; see *Contents:
  live sources*); `live_data` (the JTunnel senders' state, ADR-0171); `set_thread_cpu`
  (`profile.get`'s threads, below); `set_thread_priority` (the OS scheduling class the
  program stage's render and mixer threads take as they start, on Windows their MMCSS
  tasks, [ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §8); `open_plugin_dir`
  (where installed WASM plugins are saved, ADR-0076), called once the engine is built;
  `scan_clap_plugins` adds the CLAP filter kinds, and `set_clap_unavailable` says why
  there are none; `watch_effect_packs` loads and
  hot-reloads the WGSL effect packs (video filter kinds and shader source kinds, below), and
  `HANDLED_PANIC_THREADS` names the pack load thread, whose panics the engine catches,
  for the apps' crash hook to leave out (#999);
  `connect()` opens a session, and `handles()` counts the handles and sessions that keep
  the engine alive; `rev()`; `set_source_frame` stores the latest RGBA8
  frame of a source; `set_show_scene` marks (or clears) the internal show scene drawn
  over program (*Snapshots*, The show scene) and takes the change in at once (unsaved
  until a save), since the file keeps the marker though it is no revision (*Collection
  file*, #1748);
  `with_recovery_folder` names where unsaved changes are kept, `collection_unsaved`,
  `save_collection_file` and `discard_unsaved` let a host ask about them before it quits
  (*Collection file*, ADR-0299),
  and whose items `State::set_show_scene_item_shown`
  shows and hides for the show runner, fading over program on their own (*Calls*);
  `output_stats` reads a running output's pipeline counters
  (`output_stats_of` names the output); `output_kind` reads a
  collection output's target. `output.set_key` and `output.clear_key` go to the
  injected `StreamKeyStore`, never under the collection lock, and so does the removal
  of a key whose output a batch, undo or redo deleted or moved to another server
  (*Stream keys* below). It holds the
  `jstream-graph` `Graph`, the outputs, those frames, the idempotency keys, the undo
  history, the open gestures and the subscribers behind one lock, and the drop ledger behind another, and executes
  batches, history calls, actions and queries. The real-time pipeline threads (render,
  mixer) do not take the collection lock.
- **Kinds** (`kinds.rs`): the built-in kinds the graph validates settings
  against and `kind.list` reports ([ADR-0025](../../docs/adr/0025-typed-settings-kind-descriptors.md)):
  the source kinds of `jstream-sources`' built-in registry, the audio filter kinds,
  `jstream-render`'s video filter kinds, its depth-aware ones (`depth_fog`, ADR-0143, and
  `ambient_occlusion`, `volumetric_fog`, `floor_reflection` and `depth_bloom`, ADR-0151)
  included, since the chains draw the view depth they read, and `follow_pointer`, the
  follow camera, which drives its scene's camera and draws nothing
  ([ADR-0120](../../docs/adr/0120-follow-pointer-is-a-filter.md)). Its test snapshots them all (`schema/kinds.snap`, an `insta` snapshot, as
  `jstream-sources` and `jstream-render` do for theirs), so a change to an audio
  filter's settings is reviewed like an API diff (ADR-0025, #635). The CLAP kinds a scan
  adds aren't in it. `INSTA_UPDATE=always cargo test -p jstream-core --lib kinds`
  rewrites it.
- **History** (`history.rs`): per-client undo and redo
  ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)): each client's undo and redo
  stacks, built from the inverse batches `Graph::apply` returns, and the log of what
  each recent change touched, which `undo_conflict` is checked against. A batch with an
  empty inverse changed nothing (only `item.clear_override`s of absent fields), so it
  is logged but is no step, and the redo stack is kept. A change the engine makes
  itself (an effect pack's renames moving filters' settings, #1353) is logged under
  the client `engine` (`record_engine`, `ENGINE_CLIENT`), never a step.
- **Gestures** (`gesture.rs`): live values
  ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)): every client's open
  gestures, which one holds each parameter, the `live.changed` events each owes, and
  the values of committed gestures the render thread has not caught up with (see *Live
  values* in [Design](#design)).
- **Session** (`session.rs`): `InProcessControl`, one client session. Its undo history
  ends with it, its open gestures expire, and the cameras it feeds detach
  ([Device cameras](#device-cameras)). Its `send_binary` takes a device's camera
  frames, after `hello`.
- **Events** (`events.rs`): the per-subscription queues behind `Control::events`.

<a id="contents-records"></a>
## Contents: sign-in, logs and the collection file
<!-- @section
covers = ["crates/jstream-core/src/activity_log.rs", "crates/jstream-core/src/audit.rs", "crates/jstream-core/src/collection.rs", "crates/jstream-core/src/youtube.rs"]
-->

- **YouTube** (`youtube.rs`, [ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md)):
  `with_youtube(YoutubeSetup)` gives the engine a Google OAuth client, the HTTPS
  transport and the `OAuthTokenStore`. `YoutubeSetup::built_in` uses JStream's built-in
  client (`jstream_youtube::BUILT_IN_CLIENT_ID`, ADR-0058), and is `None` while that is
  empty, as it is until the maintainer fills it in; `YoutubeSetup::new` takes another
  client, for a developer override. `YoutubeSetup::with_secret_hook` hands the
  account's client a `jstream_youtube::SecretHook`, which it calls with each token and
  stream key it gets and its `SecretKind`, a `youtube` output's key included, so the
  host can redact them from crash reports (#353). A sign-in's two tokens go to the hook as soon as the code
  is exchanged, so even a grant that is abandoned or that the store refuses is redacted.
  Its access token goes as `SignInAccessToken`, which supersedes nothing, since a
  refused grant leaves the current client using its own (#844). It holds one `jstream-youtube` `LiveClient`
  (one account, its refresh token stored under the fixed opaque ID `TOKEN_ACCOUNT`, so
  no email or other personal detail names the credential) and runs the `youtube.*`
  actions and queries with no engine lock held. `youtube.sign_in` asks for the full
  `youtube` scope alone, returns the consent URL, and finishes on its own thread when
  the loopback redirect arrives (or after `SIGN_IN_TIMEOUT`). Starting an output with
  a `youtube` target reads the broadcast's bound stream and connects to its `rtmps://`
  ingest with its key, which goes only to the connection; while it runs, a thread reads
  the stream's health every `HEALTH_INTERVAL` and emits `youtube.health_changed` when
  it changes, and the broadcast's audience every `STATS_INTERVAL` and emits
  `youtube.stats` when it changes. Every Live API call is charged to an estimate of
  the day's quota (`DAILY_QUOTA` by default), which `youtube.stats` reports and which
  slows and then stops the audience reads as it runs low. A refresh token Google
  refuses signs the engine out.
- **Audit log** (`audit.rs`): one `AuditEntry` per executed batch, undo, redo and action
  (but `live.set`, `live.cancel`, `values.set`, `preview.report`, `preview.request_keyframe`
  and `preview.set_view`),
  and one per gesture that ends without a commit, sent to
  the `AuditSink` the host injects with `with_audit` (none by default). `AuditMemory`
  keeps entries in memory; `AuditFile` writes them as JSON lines to a size-capped
  `audit.jsonl` from its own writer thread (see *Audit log* in [Design](#design)).
- **Activity log** (`activity_log.rs`): the last 100 audit entries with a sentence for
  each ("Warmed X" and "Stopped warming X" for `scene.warm` and `scene.cool`), kept whether or not the host gave a sink, for `activity.list`
  ([ADR-0083](../../docs/adr/0083-activity-log-over-the-protocol.md); see *Audit log*
  in [Design](#design)).
- **Collection file** (`collection.rs`): loads the collection from the file the host
  names with `with_collection_file` (or creates it, with the four sample labels,
  `Graph::with_sample_labels`, the default recording output and the default microphone
  and desktop audio sources, `Graph::with_default_audio`, at the same `rev`), keeps each unsaved change in a recovery file, and writes the file
  atomically only on a save (see *Collection file* in [Design](#design)).

<a id="contents-plugins"></a>
## Contents: audio filters and plugins
<!-- @section
covers = ["crates/jstream-core/src/filters.rs", "crates/jstream-core/src/plugins/**"]
-->

Each module's rustdoc has its behaviour in full (`cargo doc -p jstream-core
--document-private-items --open`).

- **Audio filters** (`filters.rs`,
  [ADR-0026](../../docs/adr/0026-source-filter-chains.md)): the `audio_filter` kinds,
  their mapping onto `jstream-audio`'s kernels, and `Chain`, which keeps a chain's
  filters in line with its owner's, sidechain keys included.
- **CLAP plugins** (`plugins/`,
  [ADR-0035](../../docs/adr/0035-clap-plugins-out-of-process.md)): the scan that adds
  `clap/<plugin id>` filter kinds (`Engine::scan_clap_plugins`), `HostSupervisor`, which
  keeps each filter's host process running, and `ClapFilter`, the filter on its host.
  The engine keeps the hosts and the last scan (`plugins/scan.rs`, `ClapScans`) for
  `plugin.clap_scan` and `plugin.clap_rescan` (protocol 0.106), which scans again on a
  `jstream-clap-scan` thread, one scan at a time. A scan that finds a new effect, or one
  described differently, sends every client `kinds.changed` (`clap_scan`, 0.107).
- **WASM automation plugins** (`plugins/automation.rs`, the `wasm-plugins` feature, on
  by default; [ADR-0069](../../docs/adr/0069-wasm-plugin-limits-and-capabilities.md),
  [ADR-0075](../../docs/adr/0075-wasm-plugin-host-in-the-engine.md),
  [ADR-0076](../../docs/adr/0076-saved-wasm-plugins-and-manifest-requests.md)):
  `plugin.install` loads a package's module on `jstream-plugin-wasm`'s host,
  `plugin.grant` replaces what it may do, never past what its manifest asks for, and
  `plugin.enable` loads it again after the engine disabled it, `plugin.uninstall`
  removes one, and `plugin.list` lists them. With a plugin folder
  (`open_plugin_dir`), the installed plugins and their grants are saved in its
  `plugins.json` and loaded again at the next start. See *WASM plugins* under Design.

<a id="contents-sources"></a>
## Contents: live sources and snapshots
<!-- @section
covers = ["crates/jstream-core/src/activity.rs", "crates/jstream-core/src/audio_sources.rs", "crates/jstream-core/src/jtunnel/**", "crates/jstream-core/src/frames.rs", "crates/jstream-core/src/live.rs", "crates/jstream-core/src/clock.rs", "crates/jstream-core/src/snapshot.rs", "crates/jstream-core/src/snapshot/groups.rs", "crates/jstream-core/src/snapshot/probes.rs", "crates/jstream-core/src/transition.rs"]
-->

- **The media clock** (`clock.rs`): `HeldClock` wraps the injected media clock so that
  `clock.hold`, `clock.step` and `clock.release` can hold it and step it by hand
  (ADR-0172). The sources, the engine's state and MIDI read it. See *Live sources*.
- **Live sources** (`live.rs`): a running `jstream-sources` source for every source
  in the collection, built when it is created, rebuilt when its settings change and
  dropped when it is deleted, on the engine's `jstream-sources` thread. A build that
  fails keeps its error's text on the source (`Problem`), with a `warn` log, and a
  running one hands up `Source::failure` (a page that didn't load, a video that stopped
  decoding) as its error and otherwise `Source::warning`: `source.sizes` and
  `source.size_changed` report them as `error` and `warning` (protocol 0.202), so a file
  or page that fails to load is never only a log line. The stats tick, once a second,
  brings `source.sizes` up to date, so one that fails or recovers while it runs is
  reported without a settings change. A settings change clears it as it queues the rebuild, so a
  fix in progress doesn't read as failed; a kind described with no builder here
  (`NotBuilt`, `UnknownKind`) isn't a failure. `build_of`
  names a source's latest build and whether it has settled, for warm readiness. Sources are
  built with the program's base rate (`Context.frame_rate`), and a `browser` page with
  an `fps` of 0, which follows it, is built again when `canvas.set_frame_rate` changes
  it (#1405), as is a `webcam` whose `fps` is 0, whose device opens at a rate chosen for
  the base rate (see [Runtime](#runtime)). A `model` source is built under the 3D model
  limits the rendering settings set, with whether its textures are compressed
  (`Context.limits.model`, ADR-0269), and again when they change
  (`LiveSources::set_features`). The program
  mix shows their frames and advances animations and videos on the media clock, and
  tells a source when it shows it again, unless `source.seek` played it on from a point
  since (`LiveSources::seek`, see *Timelines*); a `timer` countdown or stopwatch
  starts its count again then (ADR-0214, see *Snapshots*). `media` sources play through the injected
  backends' media files, and report their length when it is known
  (`LiveSources::duration_ms`, `source.sizes`' `duration_ms`). A frame stored
  with `set_source_frame` wins over the live one, and a kind that is only described
  draws nothing. `kind.describe` with a `source_id` adds what that source's running
  instance knows of its own settings to its kind's descriptor (`LiveSources::describe`,
  a `model`'s animation names, ADR-0151 decision 7); one that isn't running adds
  nothing. A `display`, `window` or `spout` source shows what the output pipeline
  captures for its `target` on the render thread (a `spout` source's empty `target`
  receives the active Spout sender, else the first listed, and its frame is imported
  with the alpha its `alpha` setting names, where every other capture's is opaque,
  ADR-0317), and a `webcam` source what it
  captures from its `device` (see *Live sources* and *Snapshots* in
  [Design](#design)).
  Audio-only kinds make no frames and have no live source. The `waveform` and
  `spectrum` sources draw the program mix's audio, a bus's, or another source's, from
  the engine's `AudioScopes`. A `browser` source granted the page API is told what it
  shows its page: its visibility, the scenes, the shared values, a bus's levels and a
  MIDI input's state (see *Page API* in
  [Design](#design)).
- **Audio sources** (`audio_sources.rs`): while the program stage runs, one mixer
  input for each `audio_input`, `desktop_audio` and `app_audio` source whose audio is
  on, added when the source is created or turned on and removed when it is deleted or
  turned off; one for each running source with audio of its own whose audio is on, a
  `browser` page's; one for each `webcam` source with audio settings whose audio is on
  and that has at least one send, recording its device's paired audio input (#716); and
  one for each live source with
  sound of its own whose audio is on, a `media` file's, fed while the program shows it.
  Each runs the source's enabled
  audio filters and is listed for the audio routing, which sets its fader, mute and
  sends. Nothing else is recorded: the default microphone and desktop audio are sources
  of their own, which a new collection starts with (see *Audio sources* in
  [Design](#design)). A `network_audio` source records a JTunnel sender through the
  JTunnel receiver, below, rather than the platform's audio I/O: its input opens once
  the sender has been heard, at the stream's rate, and is unavailable while the
  receiver is off, the sender isn't accepted or nothing has arrived from it.
- **JTunnel receiver** (`jtunnel/`, [ADR-0122](../../docs/adr/0122-controller-input-midi-and-one-binding-system.md),
  [ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)): off unless the host
  calls `Engine::start_jtunnel` with a `JtunnelSetup` (again to replace the receiver
  with another setup, and `Engine::stop_jtunnel` to turn it off, each emitting
  `jtunnel.senders_changed`, so a host applies a changed setting with no restart), the
  senders this machine accepts
  (`AcceptedSender`: a tunnel name of at most 31 bytes, with no white space at either
  end, and the IPv4 LAN address and port it sends from, an address mapped into IPv6
  taken as itself; at most `MAX_SENDERS`, 32, no two at one address and port). It binds one UDP socket, with a
  receive buffer of 4 MiB asked of the system so a heavy sender's bursts wait in it
  rather than being dropped, and runs a
  `jstream-jtunnel` thread, raised to the platform's audio priority as a device's
  capture thread is (ADR-0276), that subscribes to each sender by name every half second and
  says bye when it stops (once a datagram comes, it reads up to 64 more that are waiting
  before playing out what is due); it never announces itself or sends audio or MIDI. A
  `network_audio` source with an empty `sender` records the first accepted sender, the
  desktop app's one live sender (ADR-0221); a reader that names no input already reads
  it. Beside each
  keepalive it may send a names packet
  ([ADR-0181](../../docs/adr/0181-jstream-names-a-jtunnel-senders-params.md),
  `jtunnel/names.rs`): what the collection calls the sender's 32 modulation params, each
  the name of what reads its `params` key's `values.<n>` (an enabled `data` modifier on an
  item, named by its source and property, or on a scene's camera, by the scene and
  property, a value binding, by its target (a PTZ axis as the camera and axis, `Wide
  Zoom`, ADR-0209; a mute or visibility switch as `Mic Mute` or `Logo Visible`,
  ADR-0207, a filter's on/off as its owner and kind, `Cam Blur On`), or a channel's input
  ([ADR-0183](../../docs/adr/0183-virtual-control-channels.md)), by the channel's name or
  else its ID), a reader naming the sender winning a
  slot over one naming any, a slot read twice taking `+N`, cut to 40 bytes. The engine
  works them out after every applied batch, undo, redo and load (`State::changed`) and
  when the receiver starts, and hands a change to `Receiver::set_names`. Only a sender
  whose state is on is named; the list goes while any slot is named, then as an empty
  list four more times, and a sender never named gets none. Every 10 s
  it asks the LAN for senders from that socket (an mDNS PTR query for
  `_jtunnel._udp.local` to 224.0.0.251:5353; `JtunnelSetup::discover` names where, `None`
  for nobody). JTunnel answers and announces to the group, so for a multicast `discover`
  the receiver also opens the mDNS listener (`mdns_listener`,
  [ADR-0221](../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)):
  a read-only socket on the group's port, shared with the system's responder by address
  reuse and joined to the group, drained non-blocking (at most 16 datagrams per turn)
  and run without when it can't be opened. From either socket it lists the senders
  that answer from a LAN address's port 5353 in `jstream-jtunnel`'s `Directory` (at most
  `MAX_LISTED`, 64, and `MAX_LISTED_PER_HOST`, 8, from one IP address, each forgotten
  35 s after it last answered or at its goodbye; an answer is read whole up to mDNS's
  9000 bytes, while a JTunnel datagram over a packet's length is malformed), and
  reports each change on the channel the host passes; the engine's
  `jstream-jtunnel-events` thread turns that into `jtunnel.senders_changed`, so the
  receiver's thread never takes the engine's lock. `jtunnel.senders` (protocol 0.114,
  `Receiver::heard`) lists them with whether each is accepted. It drops and
  counts every datagram from outside loopback, 10/8, 172.16/12, 192.168/16 and
  169.254/16 (`is_lan`), from an address it didn't subscribe to (an IPv4 address mapped
  into IPv6 counts as itself), longer than a packet may be, or that isn't an audio or
  state packet `jstream-jtunnel` accepts.
  A state packet ([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)
  decisions 1 and 2) is counted as `state_off` and dropped unless the sender's
  `AcceptedSender::with_state` is on ("Use this sender's state", on by default for an
  accepted sender). A sender's MIDI runs action bindings and moves value bindings,
  channels and `midi` modifiers (it is drawn either way) only while its
  `AcceptedSender::with_midi` is on ("Use this sender's MIDI", off by default, ADR-0123
  §3): `Engine::start_jtunnel` names those senders to `MidiInputs::set_bindable`, and
  `stop_jtunnel` names none ([Action bindings](#contents-motion)). On,
  each sender's `StateAssembler` joins its pieces per key and the whole message goes to
  the engine's `LiveData` (`jstream-sources`, one per engine, `Engine::live_data`) under
  the sender's name, counted as `state`, or as `state_dropped` when it isn't one JSON
  value or is over a bound, as is a message forgotten part-way; a resend of a finished
  message keeps its key current, and is taken again whole when its key expired or its
  message was refused for room (`StateAssembler::forget`), a new stream ID forgets the sender's keys, every
  second keys not kept current for 3 s go, and a receiver that stops forgets its
  senders' state. A whole `clock` message (the sender's host transport) is also
  published as that sender's tempo through its `MidiFeed::publish_tempo`, its beat moved
  back by the playout's lead while it plays, so a DAW with no MIDI clock is the engine's
  tempo ([ADR-0304](../../docs/adr/0304-shaders-read-the-song-and-a-daws-data.md)
  decision 1, `daw_clock`). `data.list` and `data.get` (protocol 0.140) answer from `LiveData` on
  its own lock, outside the collection lock; `profile.get`'s `network` carries the three
  counters. The live sources hold the same `LiveData` in their build `Context`
  (`LiveSources::set_data`), so a `grid` source draws from it, and the same call hands
  it to every plan in their `FilterAssets` for the `data` motion modifiers.
  Each sender's frames go through a `Playout` (jitter buffer, sequence tracking, clock
  estimate) held for the source's `latency_ms`, and each one due is handed to the
  source's mixer input as a device packet: the stream position as the device position,
  the frame's media-clock time, a concealed frame flagged silent, a restart flagged as a
  discontinuity. Opens and closes reach the thread over a bounded channel; a stream that
  changes rate fails its input, which reopens at the new rate. One source records a
  sender at a time: a second one's open is refused, so it shows as unavailable, until
  the first closes. Every input fails when the receiver stops or is replaced, so no
  source keeps recording silence without saying why. 24-bit PCM, Opus and MIDI-only
  streams are taken (a MIDI-only stream feeds no input). Opus frames decode through
  `jstream-jtunnel`'s `OpusFrames`, once each and in order, redundant copies skipped
  ([ADR-0253](../../docs/adr/0253-jtunnel-opus-streams-decode-through-rusty-opus.md)); a
  frame the decoder refuses is held as silence with its events and counted as
  `unsupported`. A frame's MIDI events, due with it, are pushed
  through the sender's `MidiFeed` to the engine's `MidiInputs` under the sender's name
  and to its every-input state
  ([ADR-0142](../../docs/adr/0142-feeding-the-midi-sources-and-their-beat.md) §2), stamped on the
  media clock at their sample offset, whether or not a source records the sender; its
  clock and transport messages also run the sender's tempo there (§3). Each frame the
  sender really sent, MIDI or not (not one concealed for a gap), marks its input alive
  (`MidiFeed::alive`), so a press it holds is let go once it falls silent
  ([Action bindings](#contents-motion)).
  A `jstream-tempo` thread (`tempo.rs`, [ADR-0147](../../docs/adr/0147-midi-tempo-and-state-for-pages.md)
  §1) starts with the receiver and, every 20 ms, reads the every-input state's tempo
  and publishes it as the shared values `tempo.bpm` (to a tenth, moved only by a tenth
  or more, removed while no clock runs), `tempo.playing`, `tempo.beat` and `tempo.bar`
  (whole beats and four-beat bars), each change a `values.changed` from the client
  `engine` with no request ID, and the pages fed with it. It starts once per engine,
  however often the receiver starts again, holds the engine weakly and stops when the
  engine goes.
  `Engine::jtunnel_stats` reads its counters (`JtunnelStats`, `midi` and `state`,
  `state_off` and `state_dropped` among them), and
  `profile.get`'s `network` (protocol 0.113, `Receiver::profile`) adds each sender's
  playout as the thread last published it (`Seen`: whether it records, the held and
  lead time, the drift, and the playout's counts), read without a lock. Tests run a
  fake sender on loopback: the subscribe and its
  keepalive, the frames in order with their positions and times, the bye, an
  unaccepted sender, a datagram that isn't JTunnel, one too long and a receiver's packet
  dropped and counted, a rate change failing the input, a second source for a sender
  refused until the first closes, a stopped receiver's input told why, an Opus stream playing and feeding each MIDI message once, the profile's playout readings, the
  accepted-sender and setup checks, and through the engine a
  `network_audio` source recording once its sender is heard, unavailable for a sender
  not accepted and with the receiver off, and a MIDI-only sender's notes and controllers
  reaching its MIDI input with no source recording it, its frames marking that input
  alive after its last message, and its clock giving that input
  a tempo and publishing the `tempo.*` values. A fake mDNS responder on loopback tests
  discovery: the query sent from the receive socket, the senders that answer listed
  with whether they are accepted, a goodbye, an unreadable answer counted, a long
  answer read whole, the per-host bound and (on Linux, from several loopback addresses)
  the list's bound, and through the engine `jtunnel.senders` off by default, then the sender
  listed and `jtunnel.senders_changed` sent. State tests send pieces on loopback: a
  sender's state counted and dropped while its switch is off; with it on, as it is by
  default, whole
  messages, one in two pieces sent out of order, reaching the live data and a watch,
  one that isn't JSON counted, a new stream ID forgetting the old keys and a stopped
  receiver forgetting them all; a `clock` message read as a tempo reading and one that
  isn't a usable clock refused; and through the engine `data.list` empty before the
  receiver starts, then the sender's key listed and `data.get` reading it.
- **Snapshot** (`snapshot.rs`, its reflection probes' capture and lookup in
  `snapshot/probes.rs`, see *Snapshots*): the program mix and the video mixes as the render
  thread draws them, and the program mix as the preview thread and `video.snapshot`
  draw it (`plan`, `compose`, each with the live values), and `video.snapshot`, the program mix
  read back as a PNG on the engine's own snapshot thread, which owns the snapshot
  compositor, draws the frame sheets too (`frames.rs`, see *Frame sheets*) and draws each scene of a collection once when it opens, and a scene a batch made, gave new items or changed a source or filter of, to compile what it draws with (*Snapshots*, Priming), and a warm scene ahead of its switch (`prime_scene_then`, whose answer marks it ready, ADR-0288).
- **Warm readiness** (`warm_ready.rs`, ADR-0288): `WarmReady`, whether each warm scene
  is ready (its sources settled and, on a shared GPU context, drawn ahead with what it
  draws now), for `studio.get`'s `warm` and `studio.warm_changed` (see
  [Program scene](#program-scene)). A keyframe scene draws its parent's items at their effective values
  (`State::shown_items`), effects included where it overrides them
  ([ADR-0088](../../docs/adr/0088-keyframe-scenes-override-item-effects.md)), so it
  follows every edit to the parent; so does what the
  scene reaches for audio (`activity.rs`). A group in its tree whose children it
  overrides (#846) is planned as a view of the group through the keyframe, with its
  own layer, chains and boxes, under an internal scene ID (`view_id`, a control
  character, the group's length and both IDs; a collection scene with that ID wins)
  and drawn at `State::items_through`; a group it doesn't override is drawn as itself,
  so the layer stays shared. A placed scene switched to a keyframe of its own
  (`scene.set_keyframe`, [Keyframe tracks](#keyframe-tracks)) is drawn through the same
  kind of view, unless the placing keyframe overrides its tree. A Move within the family flattens a group over the whole
  canvas into its children, which pair by item and move between the two sides'
  values. A group that doesn't flatten (placed elsewhere, or with a blend, chain,
  effects or motion) moves as one item. Its children move inside its layer (ADR-0049 §3), unless
  it is shown through its `scene` source's own video chain, which moves it as one
  picture with nothing inside it moving:
  `transition.rs` plans them by item between the group's two sides (a view through
  each keyframe, or the group itself) with the group item's timing, as the
  `transition::Inside` of its visual, at any depth. The shot draws the group from a
  scene of its own (`inner_id`, a control character and the track's index; a
  collection scene with that ID draws the group as it is) whose layers carry their
  track and the transition's start, sampled when the pass is drawn, through the
  group's chain and its item's effects. The layers either side planned for the group,
  with their chains and boxes, are then left out of the shot unless another track
  reads them (`Shot::keep_read`), so they don't run each frame. A `scene` video mix
  that shows one of those scenes plans it again in full, chain and boxes, since the
  mixes are planned after the transition (#961). A switch mid-Move
  holds the children where they are on screen and moves them on from there.
  A scene with a camera ([ADR-0094](../../docs/adr/0094-scene-cameras.md)) is planned
  with it on its pass (`Pass.camera`, the variant's override or its parent's, a live
  value winning), and every item it draws carries it to the compositor; a Move between
  two 3D scenes moves the camera too (*Transitions* in [Design](#design)). A group
  that shares a 3D scene's space
  ([ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md),
  `snapshot/groups.rs`) has no layer there: `Planner::collect` plans each of its
  children (nested sharing groups in turn, while fewer than `MAX_NESTING` groups hold
  it) into the scene's own pass, in the group item's place in stacking order, with its
  boxes and lights keyed by that scene and the chain of group items (`GroupLink`s) it is
  placed through. A group shares a scene's space once: a second item of the scene
  placing the same group draws it flat. As each frame is drawn, every link is resolved
  as any item is (live values, then motion) and the child's own resolved geometry is
  placed through them with `jstream_protocol::GroupPose`, its opacity multiplied by
  theirs, so the scene's sort, lights, models and focus take it as an item of the
  scene. A child with a legacy transform is placed as the box its transform draws for
  its image (`groups::legacy_box`), as a transition's ends take it. A transition splits
  the same groups as the pass (`Planner::visuals_into`, once per scene, the same nesting
  count) and each child is a track of its own: its ends keep its place in its group's
  space (`TrackGroups`), and each frame `sample_track` places them through the links as
  they are then, with the child's own motion in its group's space
  (`groups::resolved_track`), so the group's live values and motion move it while the
  transition runs (`a_3d_groups_motion_moves_its_children_during_a_transition`). A
  scene whose family anchors its camera to such a group item (`PassCamera.anchor`) has
  its camera, after camera motion and the live aim, placed through that item the same
  way; `placed_camera` is that camera as committed, where a transition from the scene
  starts. A family with a follow camera ignores its anchor. Each colour pass a frame
  draws through a camera (a nested scene's, the root's, the show scene's and a chain
  phase's) notes that camera in the frame's meter by the pass's scene
  (`DrawMeter::drew_camera`), which `scene.drawn_camera` reads, unless it draws through
  an editor's view (`LiveParams::with_view`, ADR-0267): `moved_camera` then gives the
  view itself, for the pass of the scene the view names (`PassCamera::scene`), with no
  glide, motion, aim, group or autofocus applied.
  `Shot::chain_cost` is what its
  scene chains, item effects and, for the running outputs, output stage add to each
  frame, for `stats.tick`'s `chains`.

<a id="contents-motion"></a>
## Contents: motion, scenes and timelines
<!-- @section
covers = ["crates/jstream-core/src/action_bindings.rs", "crates/jstream-core/src/action_bindings/tests.rs", "crates/jstream-core/src/aim.rs", "crates/jstream-core/src/channels.rs", "crates/jstream-core/src/driven.rs", "crates/jstream-core/src/engine.rs", "crates/jstream-core/src/follow.rs", "crates/jstream-core/src/motion.rs", "crates/jstream-core/src/reactive.rs", "crates/jstream-core/src/sourced.rs", "crates/jstream-core/src/studio.rs", "crates/jstream-core/src/timelines.rs", "crates/jstream-core/src/transition.rs", "crates/jstream-core/src/value_bindings.rs"]
-->

Each module's rustdoc has its behaviour in full (`cargo doc -p jstream-core
--document-private-items --open`).

- **Motion** (`motion.rs`,
  [ADR-0099](../../docs/adr/0099-native-motion-modifiers-and-timelines.md)): an item's
  motion modifiers, turned into `jstream-anim`'s when the shot is planned. A `width` or
  `height` modifier stretches the item's box on one axis about its centre
  ([ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md) decision 7). A
  reader modifier whose `mode` is `replace`
  ([ADR-0203](../../docs/adr/0203-mappings-add-or-replace.md)) sets its property in
  `jstream_anim::Offsets::set` instead of adding to it; `motion::apply` takes each
  property's own value through `Offsets::on` and `Offsets::base`, so the last replace
  sets it and the adds go on top.
- **Audio-reactive motion** (`reactive.rs`,
  [ADR-0100](../../docs/adr/0100-audio-reactive-motion-modifiers.md)): an `audio`
  modifier hearing the program mix, a bus or a source.
- **MIDI-driven motion** (`reactive.rs`,
  [ADR-0168](../../docs/adr/0168-midi-controllers-drive-motion.md)): a `midi` modifier
  following a control change, pitch bend or channel pressure on its input's state, read
  from atomics and smoothed by the same follower; a scene or source preview reads it
  unsmoothed. `Control::read`, which this, value bindings and channels all read MIDI
  through, reads a state that isn't `MidiState::bindable` as a control at rest, and a
  modifier, binding or channel input naming no input reads `MidiInputs::bound`, never the
  every-input state the sources draw: a JTunnel sender with "Use this sender's MIDI" off
  moves none of them ([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)
  §3, [ADR-0220](../../docs/adr/0220-every-midi-reader-goes-through-the-senders-switch.md)),
  and one switched off mid-hold leaves nothing held. Switched on, an input is read from
  where its controls are.
  A scene camera's `midi` and `data` modifiers are recorded and smoothed the
  same way, by scene family and modifier ID instead of item
  ([ADR-0176](../../docs/adr/0176-controllers-and-live-data-drive-scene-cameras.md)).
  While no render thread runs (no output), `video.snapshot` and the preview
  hub follow the program's controls themselves before each picture, with one follower
  on the engine's shared state stepped to the clock's time
  ([ADR-0173](../../docs/adr/0173-pictures-with-no-output-follow-motion-controls.md)),
  so a held clock's render smooths them as a stream would.
- **Data-driven motion** (`reactive.rs`,
  [ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md) decision 3): a
  `data` modifier following one field of a sender's live data, a number through its
  `range` or a text through its `states`, read from the engine's `LiveData` (which
  reaches the planner with the loaded assets) by a shared watch, and smoothed by the
  same follower; it reads 0 while the field is absent. A shot planned after the
  follower's tick (an edit mid-tick, or between a held clock's steps) takes the levels
  followed so far, so an edit never shows an audio, MIDI or data modifier unsmoothed. One
  with `color_from` paints instead (decision 5): the binding holds the field's `#rrggbb`
  text or its palette pick as a colour, smoothed per channel, and `Bindings::tint` hands
  it to the colour settings below, which take it in place of their own colour before the
  other modifiers add, and never add it as a number.
- **Driven effect settings** (`driven.rs`,
  [ADR-0138](../../docs/adr/0138-motion-drives-effect-settings.md)): an `effect`
  modifier adding to a number or colour setting of one of its item's effects each
  frame, within the setting's range, by the path a Move's blend uses, with the layer padded for the
  most and the least it reaches. A `replace` modifier (ADR-0203) sets a number setting
  before the others add to it (`Shot::source_value` gives what a modifier makes of the
  setting's own value), and the padding reaches from the own value to its range.
- **Driven source settings** (`sourced.rs`,
  [ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md) decision 4): a
  `source` modifier adding to a live setting of its item's own source as that item draws
  it, each frame: a light's colour, intensity, range, cone and softness as it lights the
  scene, an environment light's intensity and its sky (colours, stars, nebula, galaxy
  band and warp, `sourced::environment`) as it lights and draws it, and a model's
  colour, metallic, roughness and glow strength, or by material its glow, as it draws
  it. Nothing is stored. A `replace` modifier (ADR-0203) sets a light's or a sky's
  number the same way; a model's materials take none, since their own values are the
  model's, except the glow strength, whose own value is 1
  (`MaterialDrive::set_emissive_strength`,
  [ADR-0260](../../docs/adr/0260-a-replace-sets-a-models-glow-strength.md)). A painting `data` modifier sets a light's colour, a
  model's colour or a material's glow colour instead (`MaterialDrive::set_color` and
  `set_emissive`), and an effect's colour setting the same way (`driven.rs`).
- **Value bindings** (`value_bindings.rs`,
  [ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md)): `ValueDriver`
  follows each value binding's control or data field with the modifiers' readers and
  smoothing, and once its reading first differs from where it started, turns its mapped
  value into its target's setter edit (`jstream_graph::value_edit`). A `jstream-values`
  thread ticks it about 30 times a second while the collection holds a binding (60 while
  a value is still moving, [ADR-0190](../../docs/adr/0190-moving-values-tick-at-frame-pace.md)), and when
  those edits change the engine redraws and re-routes audio through the shown graph, on
  top of the open gestures' values ([Live values](#live-values)). A binding whose input
  or range is unchanged across a batch keeps its follower, as does one (or a channel's
  input) whose input changed only its `smoothing_ms` (`same_but_smoothing`), which takes
  the new time and goes on driving; a missing target drives
  nothing. Each target takes its last moved `replace` binding's value, or its stored
  value (`Graph::stored_value`), plus every moved `add` binding's, and a binding that
  isn't `enabled` drives nothing
  ([ADR-0203](../../docs/adr/0203-mappings-add-or-replace.md)). A binding's `amount` scales its value toward `from` by a channel's level.
  An `audio` input (ADR-0206) hears the scope the engine keeps for it in the live
  sources' heard map (`FilterAssets::motion_heard`): on each tick its own `AudioMeter`
  measures the scope's latest window (the FFT only for a band) and its envelope follows
  the measure with its attack and release (`ReaderOf::sample`), the envelope standing in
  for the input's smoothing. One whose scope isn't held yet reads silence and is looked
  up again each tick, and one whose scope was replaced is followed afresh.
  A binding on a PTZ head's axis (`ptz_axis`,
  [ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md)) makes no edit: the
  tick rounds its value to a whole count (`PtzAim`) and the engine hands those to the
  heads (`Ptz::follow_axes`, [PTZ cameras](#contents-media)).
- **Action bindings** (`action_bindings.rs`,
  [ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)): `ActionBindings`
  runs each MIDI action binding (`binding.set`). On each `jstream-values` tick, while
  the collection holds a binding, it reads each input's note log and its control and
  program-change log since its last look, in the order heard, and runs a binding's action
  on a note-on, a control rising past 64 or a program change, and the action's release
  (`Action::on_release`) on that note's note-off or the control falling back below 64.
  It reads only the inputs `MidiInputs::bindable` names (a JTunnel sender with "Use
  this sender's MIDI" on, ADR-0123 §3), each for a binding naming it or naming none.
  The first look at an input runs nothing. A press whose action has a release is held
  until its release is heard, and let go sooner (its release runs on the next tick) once
  its input is no longer bindable, its trigger no longer runs that action (ADR-0208: a
  trigger may run several, each held and let go on its own), the
  MIDI inputs go, or its input was marked alive (a JTunnel sender) and has not been for
  `SILENT_MS`, 500 ms, on the media clock. A MIDI port is never marked alive, so its
  held key stays held. So a push-to-talk never stays open because its note-off was
  lost. The actions run as their calls would, credited
  to the engine with no audit entry, and a failure is logged at debug. Tests cover a
  note pressed and let go between ticks, a control crossing 64 both ways, a program
  change, a toggle ignoring its note-off, an input not let run bindings, and a held
  press let go by each of those four, one of a trigger's two actions let go when it alone
  is unbound, and a held key kept held for a port.
- **Data triggers** (`data_triggers.rs`,
  [ADR-0202](../../docs/adr/0202-live-data-triggers-and-note-learn.md)): `DataTriggers`
  runs each binding whose trigger is `data`, right after the MIDI bindings on each
  `jstream-values` tick. It reads the trigger's field from `LiveData`, which holds only
  the state of senders whose state is used (ADR-0171 decision 1), across every key a `*`
  segment matches. `equals`, `rises` and `falls` run the action when the condition
  starts to hold for any key and its release when it stops; `changes` runs it on each
  new value. A trigger's first read and a key's first arrival fire nothing, a key that
  goes counts as not holding, a trigger fires at most once every `MIN_GAP` (50 ms) (a press
  that limit holds back fires once it is over if its condition still holds), and a held press is let go when its binding changes or goes. `ActionBindings` skips data
  triggers. `midi.last_notes` answers from `MidiInputs::last_notes`.
- **Channels** (`channels.rs`,
  [ADR-0183](../../docs/adr/0183-virtual-control-channels.md)): `ChannelDriver` follows
  each channel's inputs with the same readers and smoothing (an `audio` input's
  envelope, as above), in an order where a
  channel's `channel` inputs come first, combines, switches, averages, fades and curves
  them, and stores each level in its `ChannelCell` in `LiveData::channels`, which the
  `channel` kind and `amount` read on any thread. The `jstream-values` thread ticks it
  before the value bindings while the collection holds a channel (from the moment
  `with_collection_file` loads one, not only from the first action or edit; a channel
  not followed yet reads 0 to what follows it), and puts a scene's
  channels back to their defaults when that scene goes on program. `channel.set_value`,
  `channel.nudge` and `channel.switch` take over until an input moves; `channel.values`
  reads the levels. A scene's reset is immediate, with no fade. A timeline's lane is one
  more input (ADR-0184): it starts from the channel's value (a seek keeps that start, unless under `latest` a control or action took the channel since), the last timeline started
  wins the channel, and it holds its last value at the end (see [Timelines](#timelines)). `channel.switch`'s `hold_on` and `hold_off` switch it as `on` and `off` do; their release, from a held key or note, is the opposite ([ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)). A held note reads 1 (`reactive.rs`'s `Control::Note`), and a
  modifier's or camera modifier's `amount` scales its value as it applies
  (`jstream_anim::evaluate_scaled`).
- **Camera moves** (`follow.rs`,
  [ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md)): a 3D scene's
  camera motion and follow camera, planned with the shot; camera motion reads its
  `midi` and `data` levels from the shot's bindings, and its `pan` and `tilt` turn the
  view about the camera as the live aim does
  ([ADR-0176](../../docs/adr/0176-controllers-and-live-data-drive-scene-cameras.md)).
  A `replace` camera modifier sets its property, pulled toward the camera's own value by
  its amount, before the adds (ADR-0203); a replaced pan or tilt is the turn itself. A follow camera holds its
  zoom by default and only pans at the box's edges
  ([ADR-0161](../../docs/adr/0161-follow-camera-holds-its-zoom.md)).
- **Live aim** (`aim.rs`,
  [ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md)): each
  scene family's runtime pan, tilt and zoom, which `scene.drive_camera` and
  `scene.aim_camera` set and `scene.camera_aim` reads. Each axis is a value at a time
  and how it moves from there (still, a drive up to its limit, or an eased glide), so
  the engine, the render thread and the snapshot thread compute the same aim for any
  time. The engine keeps them beside the follow cameras' zoom steps
  (`State::camera_aims`) and publishes them on the parameter channel; a pass's camera,
  and each end of a transition, is turned by its family's aim after its motion and
  follow camera. A drive belongs to the session that last set an axis moving, and
  `forget_client` stops it. The camera a colour pass ends up drawn through, after its
  motion, follow camera, aim, group anchor and autofocus, is what `scene.drawn_camera`
  reports (see *Profile* under [Contents: media](#contents-media)).
- **Studio** (`studio.rs`): which scene is on program and which on preview, and the
  transition running onto program, runtime state under the collection lock that
  `scene.switch` and `studio.set_preview` set and `studio.get` reads
  ([ADR-0030](../../docs/adr/0030-studio-state-and-scene-switching.md)), the warm
  scenes beside the program (ADR-0117 §7, see [Program scene](#program-scene)), the
  scene a show runs to next (`Studio::upcoming`, set through `State::set_upcoming`),
  warm right after Preview, the scenes `scene.warm` warmed (`Studio::request`,
  `Studio::cool`, ADR-0288), and the show scene's items fading in or out over program on
  their own, apart from the transition onto program (`Studio::fades`).
- **Timelines** (`timelines.rs`,
  [ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)): the timelines playing,
  studio state beside the program scene, whose cues the live ticker fires on the
  animation clock as their actions' calls ([Timelines](#timelines)). `source.restart`
  restarts a live source at the action's time (`LiveSources::restart`), and
  `source.seek` plays it on from a point (`LiveSources::seek`); neither is a cue.
- **Shows** (`engine/shows.rs`, ADR-0210): the show running, studio state beside the
  program scene, whose program clips, keyframe markers, sequence clips and cues the
  live ticker runs on the animation clock as those actions' calls ([Shows](#shows)).
  `engine/show_audio.rs` brings its audio clips' sources up and moves their faders.
- **Keyframe tracks** (`engine.rs`,
  [ADR-0116](../../docs/adr/0116-keyframe-tracks.md),
  [ADR-0118](../../docs/adr/0118-placed-keyframes-on-the-graph.md)): the keyframe each
  placed scene is switched to, runtime state on the engine's graph that a batch keeps,
  which `scene.set_keyframe` sets ([Keyframe tracks](#keyframe-tracks)).
- **Transitions** (`transition.rs`, [ADR-0029](../../docs/adr/0029-transitions.md)):
  which preset a switch runs (`resolve`), and the plan that pairs what is on screen
  with the new scene's items, one `jstream-render` `Track` per item (`plan`), and for
  a group that moves as one item within a family its children's tracks inside its
  layer (`Inside`, ADR-0049 §3). A 3D group's children are tracks of their own, each
  end placed through its groups as they are each frame (`Visual::groups`, paired as
  `Visual::motion` is), and an end's camera is placed through its anchor
  (`camera_of`, ADR-0164); `check_via` checks a switch's path through keyframes
  (ADR-0166 decision 2), and `Run::orbit` is a `move` preset's `camera_path` of
  `orbit` (decision 3). `ShowFade` is a show scene item's own appear or disappear,
  sampled over its pose as an unpaired track is (`ShowFade::sample`), and also an item
  that only appears or goes in a Move that draws a 3D scene as it is (ADR-0237).
  Within a family, an item whose effects cover the canvas (`Visual::covers_canvas`)
  goes and comes back as two halves that swap at once rather than crossfade (ADR-0240).

<a id="contents-media"></a>
## Contents: the pipeline, outputs and stats
<!-- @section
covers = ["crates/jstream-core/src/activity.rs", "crates/jstream-core/src/audio.rs", "crates/jstream-core/src/cast.rs", "crates/jstream-core/src/camera_controls.rs", "crates/jstream-core/src/codec_downloads.rs", "crates/jstream-core/src/drops.rs", "crates/jstream-core/src/lan.rs", "crates/jstream-core/src/load.rs", "crates/jstream-core/src/output_stats.rs", "crates/jstream-core/src/outputs.rs", "crates/jstream-core/src/preview/**", "crates/jstream-core/src/profile/**", "crates/jstream-core/src/ptz/controller.rs", "crates/jstream-core/src/ptz/mod.rs", "crates/jstream-core/src/quality.rs", "crates/jstream-core/src/runtime/**"]
-->

- **Preview** (`preview/`): `preview.subscribe`, `preview.unsubscribe`, `preview.show`
  (another scene on an open stream), `preview.set_view` (a 3D scene's stream through an
  editor's view, ADR-0267) and `preview.request_keyframe`, the program
  mix, one scene, one of the collection's sources alone (`snapshot::plan_source`) or a
  draft source the collection doesn't hold as small pictures sent to the session that asked as binary frames
  (`Control::binary`), in H.264 on a `jstream-encode` session (software, or for up to four pictures the program stage draws the hardware encoder, fed the stage's encode targets on the GPU where it takes them, #1831) when the
  platform has an encoder and in JPEG otherwise (`preview/jpeg.rs`, a baseline
  encoder of its own), or in PNG for a client that asks for it to take a screenshot
  (`video.snapshot`'s encoder, [ADR-0096](../../docs/adr/0096-item-lock-and-png-preview-frames.md)), drawn on the engine's `jstream-preview` thread with its own
  compositor and its own captures of what the mix shows (an H.264 stream of the program
  or of a scene, in any codec, is drawn by the program stage instead), a webcam's one open shared
  with the program stage (`runtime/devices.rs`; see
  *Preview streams* in [Design](#design)).
- **Runtime** (`runtime/`): the `output.start` pipeline. Every running output shares
  one program stage: the render thread reads the platform capture mailbox of each
  display, window, Spout sender, webcam and phone camera the program mix, a video mix or a warm scene
  shows, and of each webcam a source keeps open (`keep_open`) (`runtime/captures.rs`, which starts and stops them on a `jstream-capture`
  thread),
  composites each video
  mix the running outputs show, on its own ticks, then each monitored scene a preview
  stream shows, from the render snapshot the control
  side publishes (`runtime/render.rs`) and reads the frames back, and the mixer thread
  polls the media clock. The render thread composites on the platform's GPU context
  when the interop opens one, and samples the captured textures there with no CPU copy
  when the capture backend can deliver them; otherwise it uses CPU frames, and its own
  device without a context. If compositing keeps failing on the context mid-run, it
  moves to CPU frames on its own device (see *Runtime*). Encode threads live in the encoder
  sessions: one video session per video mix and encoder profile in use, shared by the
  outputs on that pair, one audio session of the master bus per such pair, shared by
  its outputs with no audio chain that carry the master bus, and one per output with an
  audio chain or carrying another bus. Each
  output's own thread muxes FLV and publishes it, muxes MP4 and records it, or cuts
  fMP4 segments into a cast's live HLS window (see *Outputs*)
  ([ARCH › Threads](../../docs/ARCHITECTURE.md#threading)). A virtual camera's
  thread converts and publishes the frames the render thread sends it through a tap
  (`runtime/vcam.rs`). The render thread's GPU-time guard quarantines an effect-pack
  kind whose pass runs too long (`runtime/pass_guard.rs`, #349; see *Runtime*), and
  holds the 3D extras at their cheapest when one of theirs does (ADR-0247).
- **Cast** (`cast.rs`, ADR-0282): `cast.devices`' scan and the opener a cast's start
  calls, which finds the device, starts the media server and opens the control channel
  (see *Outputs*).
- **Camera controls** (`camera_controls.rs`, #1196): each `webcam` source's
  `camera_controls` setting set on its device. After each change the control side
  compares what the drawn collection asks, live values included, with what it last
  sent, and hands the difference to the `jstream-camera-controls` thread, which calls
  `VideoDevices::set_control` with the latest value of each control and drops the ones
  a newer change replaced, so a slow set never runs under the engine lock. An empty
  `device` is the first device listed; when two sources of one device set a control
  differently, the one listed later wins when both name the device the same way (an
  empty `device` and the first device's ID are told apart: then the last changed wins). `capture.targets` lists each device's
  `controls` from `VideoDevices::controls`.
- **PTZ cameras** (`ptz/`, [ADR-0146](../../docs/adr/0146-ptz-cameras-shots-and-actions.md)):
  the physical heads this machine drives over VISCA, off until the host calls
  `Engine::start_ptz` with its camera list (ADR-0123 §1). Each camera, checked against
  ADR-0123's LAN ranges (`lan.rs`'s `is_lan`, the one predicate JTunnel's senders pass
  too) and with its address, port and VISCA address unique, gets
  a `jstream-ptz` thread and its own socket: Sony-style VISCA over IP on UDP (with a
  sequence reset at start), raw VISCA over UDP, or raw VISCA over TCP, reconnecting
  after a second. The thread sends what the control side queues, waits up to 300 ms
  for each command's ACK, completion or error (with no reply it sends it once more,
  since every command it sends lands the head in the same place however often it
  arrives, ADR-0153 §4; on "buffer full" it waits up to two seconds for a completion
  and sends once more), and while idle asks the head's
  pan-tilt, zoom and focus positions every 500 ms. Its queue holds at most 16 unsent
  commands: a drive replaces an unsent drive and an aim an unsent aim, and a stop drops
  the unsent drives and goes first. On raw VISCA, which has no sequence numbers, it
  drops any waiting replies before each message, and a TCP reconnect starts with an
  empty buffer; on VISCA over IP a sequence error resets the head's numbering too. When
  it stops (the host replaced or emptied the list, or the engine shut down) it sends a
  pan-tilt, zoom and focus stop. It reads only replies from the camera's address and
  port and VISCA address, and drops and counts the rest. `ptz.list` reports each head's last pose, last error,
  counters, and whether it answered in the last three seconds; `profile.get`'s
  `ptz_cameras` reports the same link, with the commands resent, left unanswered,
  refused and met by full buffers
  ([ADR-0155](../../docs/adr/0155-ptz-cameras-counters-in-profile-get.md)). The control side (`Ptz`)
  sits under the engine lock and only sends on channels: the `ptz.*` actions (it keeps
  the client whose drive set each camera moving, and `forget_client` stops the camera
  when that session ends), and the
  shots of the scenes the studio shows, fired from `emit_studio` when the program or
  preview scene changes (the program's paced to the switch's duration by
  `matched_speed`; the preview's only for cameras the program's shots don't name), and
  the value bindings on the heads' axes after each value tick (`follow_axes`,
  ADR-0209): per camera an aim at the fastest speed, sent only when the bound pose
  changed, a lone pan or tilt taking the other from the pose the bindings last aimed,
  else the head's last answer (none until it answers), and a camera not listed
  skipped.
- **PTZ controllers** (`ptz/controller.rs`,
  [ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md)): the other
  direction, a controller driving scene cameras, off until the host calls
  `Engine::start_ptz_controllers` with its endpoints and allowlist (ADR-0123 §5). Each
  endpoint binds one LAN address (never every interface) over VISCA over IP, raw UDP or
  raw TCP (up to four connections), and gets a `jstream-ptz-in` thread and its own
  session on the engine, named `PTZ controller <address>`. It drops and counts what
  comes from an address not allowed, or isn't VISCA, and turns each message into
  `scene.drive_camera` or `scene.aim_camera` for its target (a scene, or what
  `studio.get` says is on program or preview), answering inquiries from
  `scene.camera_aim` in its own units (16 counts a degree; zoom 0 to 16384). Its
  presets are aims it holds in memory. It notes which axes its own drives left moving,
  on every scene's camera it drove (a cut on a program or preview target leaves the
  earlier scene's on the list), and stops them once no allowed controller has been heard for `IDLE_STOP` (5 s), or
  when a TCP endpoint's last connection closes
  ([ADR-0153](../../docs/adr/0153-ptz-controller-idle-stop-counters-and-setting.md)
  §1). It counts what it answered, what it dropped (an address not allowed, not VISCA,
  a connection past the four) and those stops; the engine holds each endpoint weakly
  and reports them in `profile.get`'s `ptz_controllers` while they run (§2). The host
  keeps the returned `PtzControllers`; dropping it stops the threads and ends their
  sessions, so their drives stop.
- **Audio** (`audio.rs`, [ADR-0028](../../docs/adr/0028-audio-model-v2.md)): the
  program mixer follows the collection's audio. While the program stage runs, every bus
  of the collection has a mixer bus with its fader and mute, and every source with a
  mixer input has its fader and its sends (silenced while it is `muted`), scaled by
  its activity gain (`activity.rs`): a `when_shown` source is heard only while the
  Program mix shows it. The master stage's audio chain runs on the mixer's master
  chain, and an output with an audio chain, or on a bus other than the master, has an
  output tap on its bus running it
  ([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md));
  `meters.tick` carries their levels about ten times a second, with the master's true
  peak and BS.1770 loudness, which the mixer thread measures on each block, and
  `audio.reset_loudness` restarts its integrated loudness. Every bus a source's
  settings draw (#362) has a scope the mixer thread feeds from that mixer bus, and
  every source a scope source's `audio_source` draws (#459) one it feeds from that
  source's mixer input. Every bus with a monitor (ADR-0028's D22, protocol 0.42) plays
  on its output device: the program stage's audio sources thread opens the device and
  the mixer thread feeds it each block the bus makes, before or after its filters as
  its tap says (see *Bus monitors* in [Design](#design)).
- **Outputs** (`outputs.rs`): the outputs' runtime state, following the collection's
  outputs after each batch and keeping the ones the host declared. The placeholder path steps
  `starting` to `active` at once. The pipeline path emits `starting`, then `active`
  or `failed`. Stop emits `stopping` then `stopped`. A stop during `starting` cancels
  that start and settles `stopped` only after its threads are gone. A lost RTMP
  connection moves `active` to `reconnecting`, and back once it is re-established, or
  once the new session has been up for 30 s when the previous one dropped again soon
  after reconnecting. A
  publish, encoder, render or mixer failure after `active`, or giving up
  reconnecting, settles `failed`, and `Outputs` keeps why for `output.status` until the
  output leaves `failed` (`Outputs::fail`, protocol 0.217).
- **Drop counts** (`drops.rs`): the sources a `stats.tick` sums. `output.start`
  registers the capture cell, both encode sessions, each mixer input, the mix
  bus, and the packets the output thread drops (muxer rejects and what a stop's
  drain abandons), or the stop drops for it when it leaves that thread behind, and
  the publish link's, and a sampler thread
  emits a tick about once a second until the last output stops. The same thread emits
  `meters.tick` about ten times a second.
- **Output stats** (`output_stats.rs`): each running output's meter for `stats.tick`'s
  `outputs` (protocol 0.57). `output.start` registers one per output once it runs (not
  for a virtual camera yet), and the stop removes it (*Output stats* below).
- **Engine load** (`load.rs`): what a `stats.tick`'s `load` reads besides the render
  hub's frame count: when the engine started, the process CPU time from the host's
  `ProcessCpu` (`Engine::set_process_cpu`), its GPU use from the host's `ProcessGpu`
  (`Engine::set_process_gpu`), and the idle heartbeat
  (`Engine::start_stats_heartbeat`), which ticks while no output runs (*Engine load*
  below).
- **Profile** (`profile/`, [ADR-0103](../../docs/adr/0103-per-item-performance-profile.md)):
  `profile.get`, answered outside the collection lock, which it takes only at the end
  to copy the warm scenes' estimates (`warm`, ADR-0150). The render thread and the
  preview hub's thread each time their frames with a `DrawMeter` that
  `snapshot::compose_metered` fills: each source's upload, each capture, each video
  chain (an item's with its box), each nested scene's pass and the composite, and the
  phases they make up, with the readback's wait (`Compositor::readback_wait`) in the
  finish phase. The GPU times of one timed frame's units, added up, are also the
  frame's GPU time (`DrawMeter::take_gpu_frame`), which the program's draw hands to
  `resolution::Governor` (ADR-0197, see [Runtime](#runtime)); the size it chooses comes
  back to the meter (`DrawMeter::model_percent`) and is the drawer's `model_resolution`
  and, counted over the frames below 100, its `model_frames_reduced`. A meter keeps its units in maps from frame to frame, so a steady frame
  allocates nothing, and publishes running totals once a second through `arc-swap`
  (`DrawerSlot`); the render thread's collector frees the totals it replaces. The
  render thread also times one frame in four (`GPU_EVERY`) on the GPU, where the device
  has timestamp queries: `DrawMeter::begin_gpu` opens it on the compositor
  (`Compositor::begin_gpu_frame`), `compose_metered` names each unit as its work starts
  (`Compositor::gpu_unit`, by an id the meter gives the unit on its first timed frame),
  and the times that come back a frame or two later go into the unit's `gpu_frames` and
  `gpu_nanos`, so each unit's `gpu_ms` is its average over the timed frames it ran in and
  `gpu_timing` is on once any unit carries one. Inside a unit, the draw names the part of
  it that runs (`profile::gpu_part`, `Compositor::gpu_part`): a model's draw (`draw_model`,
  or the shared scene pass), with a private layer's view depth read from the depth its
  pass tested, a scene's shadow maps (around `draw_shadows`), its view depth and
  its surface buffer (the scene pass), and each filter of a chain by its place
  (`Chains::run_one`, the first `GPU_PART_FILTERS`; a model source's filters, counted
  with its item's effects, are no part). A part's spans come back under the
  unit's id with the part in its top bits; the meter adds them to the unit, counting a
  timed frame once however many parts it had, and to the part's own totals
  (`UnitTotals::gpu_parts`), which `profile.get` reports as the unit's `gpu_parts`. The composite's `gpu_ms` includes the
  frame's way out, which the draw names it around: the conversion to NV12 into the
  encoders' target and the copy of a readback, each a submit of its own after the
  composite's. Its `ms` doesn't: on the CPU those stay in the finish phase. The preview hub's thread times none. Each
  drawer also counts the GPU submits its thread made (`DrawMeter::submitted`, from
  `jstream_render::submits_on_this_thread` at the end of a frame), which `profile.get`
  reports per frame as `submits`. A drawer's meter also carries the cameras its
  frame drew each scene's colour pass through, after camera motion, follow, live aim,
  a group anchor and autofocus moved them (`DrawMeter::drew_camera`, `drawn_camera.rs`),
  and publishes them into its `DrawerSlot` as one `DrawnCameras` when they change (at
  most every 50 ms, and every 250 ms while they don't); the collector frees the set it
  replaces (`profile::Retired`). `scene.drawn_camera` reads both drawers' slots outside
  the collection lock, which it takes only to check that the scene exists, and answers
  the most recent camera published within the last second. The
  `jstream-sources` thread counts each source's paints and builds, and the planner each
  source's look and each plan, and each new GPU frame a browser page painted that a plan
  took as a paint of it (#1556), in the live sources' `SourceMeters`. The `Profiler`
  reads all of them, the threads from the host's `ThreadCpu`
  (`Engine::set_thread_cpu`) and the process CPU into a sample on each `stats.tick`
  and each `profile.get`, keeps a minute of samples, and answers a window as the
  difference between the newest and the one from that long ago. Past the drawers
  (protocol 0.92, `profile/streams.rs`): each running output, and each H.264 preview
  session, registers a `StreamMeter` while it runs, whose reader loads its video
  session's counters (`jstream-encode`'s `received`, `encoded`, `late`, `encode_nanos`)
  through a `StatsHandle` that keeps no session alive, then what it sent and lost after
  it (the output's `SentCounters` and drops, the preview stream's queued and refused
  pictures); a session reopened, or an output's next run, is a new meter that counts
  from zero. The mixer thread sleeps until its next block is due
  (`Mixer::next_due`, in its sample rate, rescaled to the clock's time base; at most
  4 ms at a time, so a stop or a clock that jumps is seen
  soon), not in 1 ms polls (ADR-0117 §9). It counts each block and how long its mix took (the poll
  that makes it and everything done with it after) into a `MixerMeter` of relaxed
  atomics, and the program stage registers it with its master bus's skips; the audio
  inputs' underruns and drops are the drop ledger's `AudioInputDrops`, summed with the
  ones removed.
  The clients' views (protocol 0.103, `profile/views.rs`,
  [ADR-0132](../../docs/adr/0132-bench-gates-views-and-quality-probe.md)):
  `preview.report` is answered outside the collection lock, which it takes only to read
  the session's client name, and keeps each (session, view)'s latest counts in
  `ViewMeters`, behind a lock of its own, at most 16 open views a session; counts that
  fall below the last start the view's next run, which a window counts from zero. A
  session's end marks its views ended, and they are forgotten once no window reaches
  their last report. Each sample copies them, and a window lists the views reported
  since its base, with their growth.
  The JTunnel receiver's `network` (protocol 0.113) isn't sampled: the engine adds it
  to the window's result as the receiver reads it then, counts since it started (see
  *JTunnel receiver* in [Contents](#contents-sources)).
  The quality probe (protocol 0.110, `quality.rs`,
  [ADR-0145](../../docs/adr/0145-the-quality-probe-reads-back-the-compositor.md),
  [ADR-0320](../../docs/adr/0320-the-quality-probe-keeps-its-oldest-references.md)):
  every output's `Encoders` holds a `ProbeTap`, which its render-thread tap shares.
  `quality.probe` checks the call and finds the running output's session under the
  locks, subscribes to the session's packets (from the keyframe the subscription asks
  for, with no second request) and arms the tap, then answers `Pending`
  from a `jstream-quality-probe` thread. While the tap is armed the render thread
  copies each frame it pushes to that session, with its `pts`, against credit the
  probe grants (four between two of its reads), under a lock it only tries, so it never
  waits or frees a copy; a session on the GPU path is read back for it only then. The
  probe thread decodes the packets with the platform's decoder (NV12, software
  preferred), meets each picture with its reference by `pts` in microseconds, whichever
  arrives first (16 of each wait at most: the oldest references, since Media
  Foundation's H.264 decoder holds about 38 pictures back, and the newest pictures; a
  reference older than a picture already decoded goes, #2046), and measures PSNR and
  SSIM as NV12; it disarms the tap before it drops the channel. It answers within ten
  seconds, or fails with what it got (packets, decoded pictures, references, and the
  times still unmatched).

<a id="contents-tests"></a>
## Contents: tests
<!-- @section
covers = ["crates/jstream-core/src/aim/tests.rs", "crates/jstream-core/src/ptz/controller/tests.rs", "crates/jstream-core/src/ptz/tests.rs", "crates/jstream-core/src/tests.rs", "crates/jstream-core/src/tests/**", "crates/jstream-core/tests/**"]
-->

- **Tests** (`tests.rs`, `src/tests/history.rs`, `src/tests/live_values.rs`,
  `src/tests/audio.rs`, `src/tests/audio_routing.rs`, `src/tests/sources.rs`,
  `src/tests/transitions.rs`, `src/tests/fonts.rs`, `src/tests/cameras.rs`,
  `src/tests/timelines.rs`, `src/tests/shows.rs`, `src/tests/ptz.rs`,
  `src/tests/remote_camera.rs`, `src/tests/warm_scenes.rs`,
  `src/tests/rendering.rs`, `src/tests/groups3d.rs`, `src/tests/ground.rs`,
  `src/tests/nested_3d.rs`, `src/tests/clock.rs`,
  `src/tests/value_bindings.rs`, `src/tests/channels.rs`, `src/tests/mute.rs`,
  `src/tests/show_scene.rs`, `src/tests/cpu_pipeline/cast.rs`, `tests/mcp.rs`,
  `tests/scenarios.rs`):
  the protocol rules through `InProcessControl`, undo and redo across two clients
  (conflicts, `expected_rev`, idempotency, the limit, a running output, a session's
  end, folders and labels), live values (no `rev` or collection change, a commit as one `rev` and one undo
  step with its events in order, values held until a render reader adopts the
  commit, a failed commit, cancel and expiry with their audit entries, validation and
  limits, takeover, a deleted item, coalesced `live.changed`, a source's live setting
  drawn until committed or cancelled, and dropped with its source; a filter's live
  setting, an opacity, a source's and the master's fader and a send drawn and heard until
  committed or cancelled, one undo step, a non-live filter setting and a fader value
  carrying more than its gain refused, a live send to a send that doesn't exist refused,
  and values dropped with their filter or send,
  ADR-0213) and a live value drawn
  over the shot in `snapshot.rs`, the internal show scene drawn over program and over a
  fade, gone when its item is hidden, its items counted as drawn and redrawn as they move, scaled into an output of another size, left out of
  `scene.list` and `state.get`, and refused as program, preview, a `scene` source or a
  mix's scene, an overlay fading out and in by its own effect while a program fade runs
  under it, and the show runner's fade of a given length, cut at 0 and reversed partway
  without a jump (`src/tests/show_scene.rs`), events naming the show scene reaching no
  subscriber (`events.rs`), the shared parity fixture, a differential run against
  `jstream-control`'s mock, many sessions on many threads, a headless
  `video.snapshot` on whatever adapter opens (the software one in CI), frame sheets
  (a `scene.switch_and_watch` showing a fade as it plays, judged so either blending
  space passes, and counting its times from the switch when the sheet starts late, overdue pictures kept an interval apart, a scene drawn alone, a scene
  sheet that hears a loud mix, the
  limits and the cap on sheets at once, in `tests/frames.rs`; the layout, tiling and
  downscale in `frames.rs`), nested-scene scheduling (order, depth
  bound, cycles) and its pixels through two levels in `snapshot.rs`, 3D groups drawn
  through `video.snapshot` (a sharing group's child sorting in front of a scene item a
  flat group sits under, moving and fading with the group item, a camera anchored to
  the group riding with it, its children staying in its space through a Move, also one
  started after a Fade onto the scene ended but before a plan let it go, and an
  item shown and hidden with a Fade on a filtered 3D keyframe drawn through its camera
  in the keyframe's pass with the chain still running, two items hidden one after the
  other while another moves keeping it too, as do two shown one after the other beside
  an item that can't glide, a second show or hide carrying a half-done fade on with no
  jump, no sequence of overlapping shows, hides and view switches showing through an
  item that covers the canvas or, between views that move only the camera, dropping
  the chain (ADR-0240), and an
  effect setting changed after the first frame reaching a 3D card, a legacy-transform
  child placed through its group; and, from the planned shot, a group's motion and a
  child's own moving it in the group's space during a Move, and a Move splitting the
  groups the pass splits, once per scene and as deep, and a Move that changes only the
  camera of a 3D keyframe with a scene filter keeping the scene's chain while the camera
  glides, an item that can't glide going and coming back the same, in
  `src/tests/groups3d.rs`), a ground drawn below the horizon and under a scene's items,
  none for an environment light without one, a studio floor mirroring a card standing on
  it, and a depth fog fogging the far ground (`src/tests/ground.rs`, whose ignored
  `ground_shots` writes each surface in a lit scene to `target/ground-shots/`), a nested
  3D scene with a size showing only its box, with its ground and a model's own layer
  where the box has them (`src/tests/nested_3d.rs`), the render
  thread's output size (the primary display's capture filling the canvas with no
  scene, the program fitted from the canvas, a `display` source showing its capture,
  the same for a GPU capture of another size), a mix of another aspect ratio
  letterboxed and a `scene` mix drawing its own scene, the scene each mix plans and the
  captures only a mix shows, the program stage's output size following the canvas,
  captures uploaded at
  their own size (NV12 converted on the GPU with its matrix and range), and nested-scene layers reused
  frame after frame then freed after the fence, render-snapshot generations, the
  reader slot and the collector in `runtime/render.rs`, the render thread adopting a
  published snapshot (CPU stand-in), an output starting a capture for each display,
  window and Spout sender on program (an empty `spout` target receiving the active
  sender), one per source even when two show the same target, asking for the
  pointer as each source's `show_cursor` says, stopping it when its source leaves
  and starting it again after a failed start or a lost target, and opening each webcam
  on program from the fake video devices, shared between sources, kept open after it
  leaves while its source keeps it open (`keep_open`) and closed once none does or the
  output stops, closed when unplugged with the output staying up, and shared
  with a preview stream that showed it first, and a webcam's `camera_controls` set on
  its device as they change, a number and `"auto"` alike (`src/tests/cpu_pipeline/captures.rs`;
  `camera_controls.rs`'s own tests cover the diff, which sends only new or changed
  controls the platform knows, and the thread setting each control's latest value, on
  the first device listed for an empty `device`),
  one open of a device shared by two readers, each taking each frame once, closed
  with its last reader, a reader that joins counting frames from then on, a frame
  another reader took and a newer one replaced counted as skipped for the reader that
  missed it, a lost
  device failing every reader and not shared again, a device the GPU view opened moved
  to the CPU path in place when a CPU reader joins, its counters carried on, and
  `DeviceLost` for every reader when it doesn't open again there, one open on the
  CPU path refused by the GPU view, a device switched in place to the format a later
  open asks for every reader, on the CPU path when it is there even when the GPU view
  asks, and kept in its format when it doesn't list the new one, MJPEG included
  (#1265) (`runtime/devices.rs`), the format a webcam opens in, with and
  without an MJPEG decoder, and with the resolution, frame rate and pixel format its
  settings ask for, falling back to the engine's choice when the device offers none
  that matches, the engine's choice of rate following the canvas rate and NV12 winning
  over YUY2 at the same size and rate, its frames, decoded or not, read as RGBA, a webcam
  opening on the video-device backend's GPU path in an uncompressed format, MJPEG and a
  refused format on the CPU path, a webcam on the CPU path left running, and not opened
  twice, when the GPU path is left, and one on the GPU path, running or still starting,
  moved to the CPU path, closed before it opens again, and which replaced frames count
  as drops: none from a capture faster than the canvas, one beside each repeat, and a
  device's once across its captures (#1555) (`runtime/captures.rs`), which
  capture path an output takes and each
  fallback, the video-device backend asked onto the platform's device and
  `SharedVideoDevices` passing that through, an output compositing GPU capture frames (opaque, whatever alpha the
  texture holds), a browser page painting on
  the engine's context, composited as premultiplied red by the stage and drawn by
  `video.snapshot` with no output running, the page keeping the context when the stage
  stops, `video.snapshot` capturing a display itself with no output running, waiting for
  its first frame and keeping it across snapshots, an output leaving the GPU path mid-run when every GPU frame
  fails to import or the context breaks (the pages staying on the engine's context, and
  failing when that fallback fails, or at its deadline when it hangs, still repeating
  the last frame meanwhile), a recording started after that fallback, whose encoder
  could take GPU frames, encoding the readback with every output staying up, an output
  surviving a lost device (its own, reopened on a new one; the context's, left at once) and failing at the third loss in a minute, and
  an output whose encoder takes GPU frames getting NV12 encode targets with no
  readback, getting no more of them while the GPU has not finished two earlier ticks'
  and those ticks counted as dropped, riding out 20 composite errors in a row with no
  fallback, and failing at
  once when the context's device is lost, and a staged H.264 preview whose hardware
  encoder takes GPU frames encoding from the stage's encode targets, named in
  `profile.get` (#1831), on a software device that stands in for the
  platform's (`src/tests/gpu_capture.rs`; the last five skip without
  `TEXTURE_FORMAT_NV12`), the same output getting two-plane encode targets
  (`GpuFrame::planar`, an `R8Unorm` and an `Rg8Unorm` texture as on Metal) whose planes
  then hold the program's colour (the same file), an effect-pack filter that runs too long on the GPU being
  quarantined with no device loss (the same file; it skips on a GPU without timestamp
  queries, and draws 64 times the pixels on a hardware GPU, #1723), a page's
  GPU frame drawing only on its own context in
  `snapshot.rs`, the same capture output on WGC and
  the DX12 device of a real Windows machine, with `capture.targets` there naming a
  display and a window that each start a WGC capture (`src/tests/windows_gpu.rs`,
  behind `hw-tests` and ignored), the
  pipeline against the platform fakes
  (on whatever adapter opens, the software one in CI, and again on a CPU stand-in for the compositor so the
  stage-failure, late-tick, teardown, final-tick, link-loss, stalled-stop and
  blocked-send stop tests, and the final tick's count of what a blocked send leaves
  queued, run without one),
  `connect_rtmp` against a slow fake RTMP server on loopback, one that hangs up
  and is reconnected to, one that stops reading while a stop's deadline runs out, and
  one that reads only a trickle of one large tag, and `connect_rtmp` with a plain
  `rtmp://` URL to another machine logging one warning that names the host and
  nothing from the path, and none for `rtmps://` or loopback,
  a publish opener connecting that fake server on every start (start, media, stop,
  twice) and one that cannot connect, a recording output writing MP4 to a temp dir
  (renamed into place on stop, refused when the file exists or the path is not
  absolute on this machine, no `.part` file left by a failed start), a folder recording
  output (ADR-0262) making its folder and recording each start to a new
  `JStream_…mp4`, an empty folder recording into the engine's own folder or failing
  without one, and a recording with no profile taking the last recording's encoding
  (so no longer sharing the stream's session) and saving it to its file, a cast output
  with a fake device (segments into its live window, the load once two are there, the
  output failing when the device ends the cast, a start that can't open, a codec other
  than H.264 refused, the one-second keyframe default, and `cast.devices` scanning once
  and saying when it is done), recording while
  streaming on one shared encoder session (and separate sessions on separate
  profiles, and on a half-rate video mix held to its rate without being starved), a
  quality probe's checks (an unknown output, too many frames, a stopped output) and,
  on a running recording, its copied frames meeting the fake decoder's pictures by
  `pts` (which then fail it for their 16 × 16 size), a
  second hardware session refused as `hardware_session_limit` naming the holder, under
  `prefer` or `require`, with `avoid` opening software beside it and `prefer` still
  falling back when no hardware session is open, and an HEVC start the machine lists no
  hardware encoder for kept at `prefer` and failing as `action_failed`, and a start
  beside a stopping holder whose session is still closing refused as
  `hardware_session_limit` naming it, and the warning naming the output when `prefer`
  opens in software, hardware refused or absent, and none for hardware or `avoid`, and
  one warning per output naming it when a hardware encoder falls back at its first
  frame (`src/tests/cpu_pipeline/hardware_sessions.rs`), a
  virtual camera publishing the program as BGRA at the canvas size (fitted into a canvas of another size, started again after a stop, running beside
  a stream, refused without a camera in the backends or while another output uses
  it, a refused start keeping the sink, a failed publish failing only that output), a render panic failing both outputs, overload drops from a
  fake encoder and the mixer reported in `stats.tick`, a running output listed in each
  `stats.tick` with what it sent and left out once stopped, a lost link making it
  `poor` and its bytes stop counting, render and mixer panics
  reported as `failed` on the CPU stand-in (`tests/scenarios.rs` reaches it through
  the hidden `Engine::with_cpu_compositor`), audio sources becoming mixer inputs on the CPU
  stand-in (`src/tests/audio.rs`: the defaults while there is none, sources added and
  deleted while an output runs, an unavailable device or application that leaves the
  output running, a failed stream reopened, an application found again under a new
  process ID, a settings change reopening its input, a `desktop_audio` with a `device`
  recording that output's loopback (`desktop_audio_with_a_device_records_that_output`),
  a `browser` page recorded beside
  the defaults and its presets opening once the backend arrives, a `webcam` recording
  its device's paired input beside the defaults (the first device, or by ID), a device
  with no paired input and one not connected unavailable with their reasons, the
  output staying active, and its input closed while its audio is off, closed when its
  last send is removed and opened again by a send, and closed when it is deleted
  (`a_webcam_records_its_paired_audio_input`), a `network_audio` source recording a
  loopback JTunnel sender once its first frame arrives, one naming a sender not accepted
  and one with the receiver off unavailable with their reasons, `jtunnel.senders` off
  by default and then listing a sender that answered a fake mDNS responder, with
  `jtunnel.senders_changed`, a receiver started again with another sender accepted
  (which subscribes to it at once), stopped and started again
  (`a_jtunnel_setting_applies_live_with_no_restart`), a sender's state read with
  `data.list` and `data.get`
  (ADR-0171), a sender's `clock` key setting the `tempo.*` values with its time
  signature's bars (`a_jtunnel_senders_daw_clock_is_the_tempo`, ADR-0304), a sender's params named after an item's, a camera's and two value
  bindings' readers of its `params` key, a disabled one and another sender's naming
  nothing, sent again beside the next keepalive, cleared with an empty list once
  unbound, and none sent to a sender whose state is off
  (`what_reads_a_senders_params_names_them_on_the_sender`, ADR-0181), a CLAP filter on the master chain run on its
  own fake host by the program stage's thread, put on the host's block, and its host
  stopped when the filter is removed (`a_master_clap_filter_runs_on_a_host`), a media file's sound reaching
  its own input beside the defaults, silent while hidden, routed and metered, quieted
  by a `gain` filter on its source and loud again once it is removed, closed while its
  audio is off and removed with the source, the program mix reaching the
  engine's audio scope while an output runs, and a bus a `waveform` draws reaching its
  own scope while the program mix, with no send from that source, stays silent
  (`a_bus_a_source_draws_feeds_its_scope_while_an_output_runs`), and a source a
  `waveform` draws reaching its own scope after its fader while the program mix carries
  another source, then silence once it is muted
  (`a_source_a_source_draws_feeds_its_scope_after_its_fader`), and a bus's monitor
  playing that bus on its device while the master's hears nothing of it, unavailable on
  a device that isn't there, and closed once taken away or when the output stops
  (`a_bus_monitor_plays_its_bus_on_its_device_while_an_output_runs`)), the audio filter kinds
  and their kernels (`filters.rs`: defaults, range edges, and a chain updated in place
  or rebuilt on a real mixer, a keyed compressor rebuilt when its key is set, resolved
  or cleared, and new settings a full command queue refuses kept off
  the record and tried again; a CLAP filter bypassed until its fake host is ready, kept
  on the same host when the chain is rebuilt, kept on a crashed host's block until the
  restart, a missing plugin reported once, a running host told to stop when its filter
  is dropped, a disabled filter taken off its block and not restarted, and the master
  chain running one on the block of a host run elsewhere (`ClapHosts`), its settings
  reaching the plugin, and its host stopped when it is dropped; `plugins/filter.rs`: settings sent to a ready host's
  parameter ring once each, and only CLAP ids with finite values), item opacity in linear light through a nested scene
  (`snapshot.rs`), the output edits and the
  stream-key actions against `jstream-platform`'s `MemoryKeyStore` (with `secrets_are_redacted`,
  which captures the engine's traces and audit entries), the audit entries of a run of
  batches and actions (`batches_and_actions_are_audited`) and `AuditFile`'s lines and
  rotation (`audit.rs`), the user-only files (`private_file.rs`: a new file never
  replaces one, appending to an existing one, a directory refused, mode `0600` on Unix,
  and on Windows a DACL that passes `check_private_file`), replacing the stale temporary
  file a crashed save left (`collection.rs`), and the audit entries of undo and redo
  (`undo_and_redo_are_audited`), the
  preview streams (`src/tests/preview.rs`: no subscription without a binary channel,
  JPEG without an encoder following the mix's changes and the canvas size, H.264 from
  the platform fakes starting at a keyframe and JPEG beside it for a client that asks,
  a full-size PNG for a client that asks for it alone,
  the subscription checks and limit, unsubscribe and the session's end, and a reader
  that stops reading holding a bounded queue and resuming in order, a live value
  sent at once with the same `rev`, a display and a webcam the program shows captured
  by the preview itself, the webcam opened once, and a scene's stream: a scene
  off program shown and followed, then no longer planned once closed or once its
  session ends, a scene the collection doesn't have refused, a deleted scene's stream
  ended, its display drawn from the preview's own capture, and nothing captured for it
  by the program stage; a draft source's stream: a webcam not in the collection drawn
  from the preview's capture and closed with the stream, the collection untouched, a
  draft of the program's webcam sharing its one open beside a draft display, and a
  kind that captures nothing, an unknown kind, a refused setting and a scene with a
  source refused; an H.264 stream of the program and one of a scene off program, and a
  JPEG scene stream beside a PNG program stream, drawn by the program stage, which
  opens for them with no output and stops once they close, with the preview thread's
  own drawing failing; `preview.show` moving a staged H.264 stream to another scene and
  back on the same encoder session, then into the session of another stream showing that
  scene, and a hub stream to another scene, each going on with a keyframe and its times,
  and refusing a channel not open, a source's stream and a missing scene;
  `preview.request_keyframe` making the next picture a keyframe, and succeeding on a channel not
  open; `preview.set_view` moving a staged scene stream to the preview thread, which draws
  it with the view, the view going with `preview.show` and the stream back to the stage,
  and refusing a channel not open, the program's or a source's stream and a camera
  `scene.set_camera` would refuse), the
  collection file (`src/tests/collection.rs`: created when missing with the sample
  labels at `rev` 0, batches, an undo
  and a redo each saved by `collection.save`, a saved collection loaded by a new engine with its `rev` and
  outputs, a `waveform` drawing another source saved and loaded with the source it
  draws made first, and loaded from a file from before `audio_source` existed
  (`a_source_drawing_a_source_round_trips`), refused files left
  as they were, a failed save that leaves the changes unsaved for the next one, concurrent sessions
  leaving the latest collection and no temporary file, and the show scene marker a
  change to save, loaded by a new engine), projects
  (`src/tests/projects.rs`, ADR-0121: open, new and save as with their keys, assets,
  undo and recent list; ADR-0299: edits that wait for a save, the unsaved flag and its
  event, an open or new refused over unsaved changes unless told, changes kept across a
  crash and restored until a revert or a quit that drops them, and a save as that takes
  them along; and ADR-0163's move of a default project, which takes its keys,
  assets and place in the recent list and keeps the old file renamed), `scene.switch` and the program
  scene's rules (in `tests.rs`, the differential script and `studio.rs`), a snapshot
  that follows program, transitions and preview (`src/tests/transitions.rs`: preset
  resolution, a fade that ends on the clock, a cut (including one that still stores a
  duration) showing the new scene on the next frame, an item's effects planned with the
  scene once a transition onto it ends, a switch mid-transition, and a GPU
  snapshot mid-fade), keyframe scenes (`src/tests/keyframes.rs`: a variant drawing its
  parent's items with its overrides and following the parent, a `move` between a parent
  and its variant pairing by item where pairing by source would cross, and pairing an
  item only where its overridden effects look the same on both sides, a `move` that
  blends a glow's radius from 80 to 4 padding the item's layer for 80, an undo of a
  keyframe effects step refused once another client changed those effects, and the
  overrides a batch drops reported and restored by undo, with a no-op clear that is no
  undo step, and a live value on a keyframe scene shown only where the keyframe draws the
  item, the parent's own showing there through fields it doesn't override, committed as
  its override and dropped with the keyframe, a variant drawing a group's child through
  a view of the group, live values included, and a `move` moving that child between the
  two sides, flattened or, for a group placed in a box, inside the group's layer from
  one side's override to the other's or to the group's own value, and on from where it
  is when a switch retargets the Move, a group nested in that group moving inside its
  own layer, a group under a scene chain and item effects, whose layers no track shows
  are left out of the shot while a `scene` video mix showing the group or the new side
  still plans that scene in full, chain and boxes, and a child appearing or
  disappearing with the group item's timing, and a `data` motion modifier moving an
  item while a sender's transport plays and back once it stops, ADR-0171, a preview
  with no output running smoothing a `midi` modifier over a held clock's steps,
  ADR-0173, and the `shown` clock starting for an item in a scene with a chain and for
  an item with effects; `snapshot.rs` draws such a child where its
  track is at the frame's time; `activity.rs` silences what a keyframe hides in a group; `transition.rs` pairs a source placed twice by item), YouTube on `jstream-youtube`'s `FakeTransport` and fixtures
  (`src/tests/youtube.rs`: sign-in through a real loopback redirect, sign-out, the
  broadcast actions and lists, quota and refused tokens, a `youtube` output
  publishing to its broadcast's ingest on the CPU stand-in, with the key and tokens in
  no event or response, its audience in `youtube.stats`, and the quota estimate slowing
  and stopping the audience reads and starting again on a new day), and an MCP agent (`jstream-mcp`, a dev-dependency) driving the
  engine in-process. The audio routing (`audio.rs` and
  `src/tests/audio_routing.rs`): a mixer's buses, faders, mutes and sends following
  batches and undo, `meters.tick` while a mixer is attached and none after,
  `audio.reset_loudness`, the master's true peak and loudness, and a `when_shown`
  source's activity gain following scene switches, shown and hidden items and undo
  (`activity.rs` checks reachability itself), and a drawn bus's scope pointed at the
  mixer bus its sends feed, none for the program mix, a missing bus refused and the
  scope dropped with the bus's references, still gone once every source is built
  (`a_drawn_bus_gets_a_scope_fed_from_its_mixer_bus`), and a drawn source's scope fed
  from its mixer input, silence while it is muted or has none, a source with no audio
  of its own (a waveform, a `scene` source) or a missing one refused, and its delete
  refused until its `delete.plan` clears the reference and drops the scope, which
  stays dropped once every source is built (#701)
  (`a_drawn_source_gets_a_scope_fed_from_its_mixer_input`); `src/tests/audio.rs`
  also checks that a recording audio source is metered, and that turning its audio
  off closes its input and its meter and turning it on opens them again. Value bindings
  (`src/tests/value_bindings.rs`, ADR-0178): a MIDI fader bound to the master drives the
  gain the mixer is given, smoothed, only once it moves, while `state.get` keeps the
  stored 0 dB and lists the binding, and clearing it gives the stored gain back; the
  driver's own test (`value_bindings.rs`) waits for a control to move and follows it.
  A JTunnel sender left out of `MidiInputs::bindable` (ADR-0123 §3) moves no value
  binding, named or listening to every input, until it is let in; `channels.rs` and
  `reactive.rs` show the same for a channel's input and a `midi` modifier, while an
  input let in still moves them, and a sender switched off mid-hold lets go of a channel
  listening to every input. These tests name their inputs bindable.
  Channels (`src/tests/channels.rs`, ADR-0183): a held note drives a channel to 1 and
  its release to 0, `channel.set_value` takes over, `channel.switch` holds the off value,
  a missing channel's action fails, a binding's `amount` gives half the throw at
  0.5, and a collection file's channel reads its default as soon as the file loads;
  `channels.rs`'s own tests cover combining, fades, averaging, the order of
  channels reading channels and a scene's reset. Mutes (`src/tests/mute.rs`,
  ADR-0207): `source.mute` and `bus.mute` move `rev` with no undo step, an unchanged
  mute emits nothing, a missing or soundless target is refused, a binding goes with its
  bus, and a held MIDI pad bound to push to talk unmutes and mutes again on its release;
  `action_bindings.rs`'s own tests cover what fires a press and a release. A
  `width` and `height` modifier stretching one side is `motion.rs`'s. The live
  sources (`src/tests/sources.rs`): a colour source built, rebuilt and dropped, a text
  source built and rebuilt, drawn sharper when enlarged and left at its own size when a
  legacy scale of `1e35` overflows (`an_enlarged_text_item_draws_its_source_at_a_density`,
  `a_legacy_scale_that_draws_nothing_leaves_the_text_at_its_own_size`), a stored frame
  winning over the live source, a kind that
  isn't built showing the capture, a missing file showing nothing, an animated image
  advancing on the clock, on the sources thread by itself and after a clock swap, and
  a video filter's file that fails to load reported by `filter.assets` and
  `filter.assets_changed` with its reason, and cleared by a good file
  (`a_filter_file_that_fails_to_load_reports_why`), a `waveform` source painted
  by the sources thread (`a_waveform_source_is_painted_by_the_sources_thread`) only
  while a mix draws it (`a_waveform_no_mix_draws_is_not_painted`), and a
  `timer` that keeps counting through a style change and a new density, showing the
  count from the first plan after each, and starts again when its mode changes
  (`a_timer_keeps_counting_through_a_style_change_and_a_density`), and a countdown that
  starts again at its duration when its `restart` counter changes
  (`a_timer_restarts_when_its_restart_counter_changes`, #1040), and a countdown that
  starts again each time its scene goes on program and keeps that count through a
  rebuild for its look (`a_timer_starts_again_when_its_scene_goes_on_program`), keeps
  counting when it is on both scenes of a switch
  (`a_timer_on_both_scenes_keeps_counting_through_a_switch`), and starts again for
  `source.restart` and counts on from a `source.seek`
  (`source_restart_and_seek_start_a_timer_again`, ADR-0214), and one on the internal
  show scene that counts on through a program switch and starts again when its item is
  shown again (`a_timer_on_the_show_scene_starts_again_when_its_item_is_shown`), and a `media` file's
  `duration_ms` in `source.sizes` and a `source.seek` that holds whether it comes just
  before or just after the switch that shows the file, also on a file held at its start
  on the upcoming scene, and is `not_found` for a missing source
  (`a_seek_holds_through_the_switch_that_shows_the_file`), and a show's jump into a
  timed clip, and within it, seeking its file (`a_show_jump_into_a_timed_clip_seeks_its_file`), and a model source whose file is in another format or missing reporting why in `source.sizes` and `source.size_changed`, and the error clearing once it is pointed at a shape (`src/tests/source_sizes.rs`, `a_source_whose_file_fails_to_load_reports_why`), and a model listing only its named materials that have a base-colour texture, with their sizes, and their emissive and normal maps after it (`a_model_lists_its_named_materials_textures`, ADR-0300, ADR-0309), and a browser page that didn't load reporting why on the next stats tick, and the error clearing once it loads (`a_page_that_does_not_load_reports_why_until_it_loads`), and a `.glb` named by its absolute path loading as one under the collection's folder does (`a_model_by_absolute_path_loads_as_a_collection_one_does`). The upcoming scene stays warm
  past a budget of 0 and the GPU limit until cleared or deleted
  (`src/tests/warm_scenes.rs`,
  `the_upcoming_scene_is_warm_past_the_budget_and_the_gpu_limit`), and so does a scene
  `scene.warm` warmed, reported ready, until it goes on program
  (`a_warmed_scene_is_warm_past_both_limits_until_it_goes_on_program`); `scene.warm`
  refuses a keyframe scene and keeps the eight warmed last
  (`warming_refuses_a_keyframe_and_keeps_the_most_recent_requests`); a webcam its
  source keeps open is captured before any scene shows it, once per device, and not at
  all for a device asked for in two formats
  (`a_webcam_kept_open_is_captured_before_it_is_shown`,
  `a_device_is_held_once_and_not_in_two_formats`); a warmed scene
  becomes ready once it is drawn ahead on a shared software device
  (`src/tests/gpu_capture.rs`,
  `a_warmed_scene_is_ready_once_it_is_drawn_ahead_on_the_shared_device`). Effect packs over the
  protocol (`src/tests/packs.rs`): a pack written, read, rewritten and deleted, with its
  activity entries, and a setting renamed by a pack's new version (#1353): a live
  filter's value moves to the new ID in one revision, is saved at the new version, and
  the client's earlier batch then fails to undo with `undo_conflict`
  (`a_reload_moves_live_filters_through_the_renames`); a filter deleted before the
  renames can't come back with its old IDs: the undo is an `undo_conflict`
  (`undoing_a_delete_from_before_the_renames_is_an_undo_conflict`, #1418); a filter loaded from the file
  before its changed pack follows the renames from the version the file recorded once
  the pack loads (`a_loaded_filter_follows_the_renames_once_its_pack_loads`); and a
  collection holding a shader source opens before its pack loads, keeps the source as
  saved, then moves its settings through the renames once the pack loads and again on a
  reload (`a_shader_source_loads_before_its_pack_and_follows_its_renames`, #1412); and
  a pack that fails to load listed by `pack.list` with why, an unreadable manifest's
  folder by its name (`pack_list_says_why_a_pack_failed_to_load`). The parity
  tests add the fixture's `mic` kind, which no built-in kind matches.
- **Device cameras** (`src/cameras.rs`, `src/tests/remote_camera.rs`): `camera.attach`
  answers a channel and the source's format for a `remote_camera` source only, and
  refuses another kind, a missing source and more than two audio channels; a second
  session attaching takes the camera over and the first hears `camera.detached`; a
  camera frame of another kind, codec or over the size limit is refused, and one before
  a keyframe or on a channel the session doesn't feed is dropped; a feed's decoder
  shows its newest picture and asks for a keyframe when it can't decode; only the
  feeding session reports its camera controls, a bad list is refused, `camera.controls`
  answers the report and `camera.controls_changed` carries it, an edit of
  `camera_controls` reaches the device as `camera.apply_controls` and an edit of any
  other setting doesn't, and the controls go with the feed (ADR-0289).
- **PTZ** (`src/ptz/tests.rs`, `src/tests/ptz.rs`): a VISCA head emulator on loopback
  (`FakeHead`, VISCA over IP, raw UDP or raw TCP) that takes each command as a head
  does and answers inquiries with its pose; each transport aiming the head and its
  pose reaching `ptz.list`; actions becoming the VISCA commands ADR-0146 names; a
  queued drive replacing the one before it; the checks and refusals; a reply from
  another address dropped and counted, and a silent head reported, with its resent and
  unanswered command in `ptz_cameras` (ADR-0155); the daemon's camera
  syntax; the speed curve; and through the engine, the actions, the list and
  `profile.get`'s `ptz_cameras` (listed while the head runs, then gone), program
  switches firing shots (a keyframe scene's over its parent's, a camera not listed
  skipped, a longer transition pacing a pose), a preview moving only the cameras
  the program doesn't frame, and MIDI controls bound to a head's zoom and pan aiming
  it, pan keeping the tilt the head answered (`value_bindings_aim_ptz_axes`).
- **The drawn camera** (`src/tests/cameras.rs`, `src/drawn_camera.rs`): a metered frame
  of a 3D scene whose camera motion slides it is what `scene.drawn_camera` answers, the
  moved camera rather than the stored one, with none before any frame, none for a 2D
  scene and `not_found` for a missing one (GPU, skipped without an adapter); and the
  recorder's publishes (at most every `PUBLISH_MIN`, again every `REFRESH_EVERY`, a
  scene no longer drawn gone, a stopped drawer stale, the most recent drawer winning, and
  a steady frame keeping each scene's entry in place and publishing nothing).
- **PTZ controllers and the live aim** (`src/ptz/controller/tests.rs`, `src/aim/tests.rs`,
  `src/tests/cameras.rs`, `src/tests/transitions.rs`): a VISCA controller emulator on
  loopback over all three transports, driving, aiming, zooming and reading a keyframe
  scene's family camera, presets, home, the replies to what a scene camera can't do and
  to what isn't VISCA, a message to another address ignored; the allowlist dropping an
  address not on it; program and preview targets following the studio; an endpoint's
  drive stopping when it closes, when its controller goes quiet (only the axes its own
  drive left moving, on the scene cut away from too) and when a TCP controller hangs up, with `profile.get` counting it;
  the daemon's endpoint syntax and setup checks. The aim
  itself: the turn, tilt limit and zoom on a camera, the speed curves, a drive to its
  limit, a glide arriving on every axis together, a drive stopping with its session; and
  through the engine, the actions, the query, the refusals and binding, and the program
  mix drawing a panned camera (GPU).

<a id="design"></a>
## Design
<!-- @section
covers = ["crates/jstream-core/src/lib.rs", "crates/jstream-core/src/engine.rs", "crates/jstream-core/src/session.rs"]
depends_on = ["docs/ARCHITECTURE.md#protocol", "docs/adr/0013-command-model.md", "crates/jstream-protocol/README.md#design", "crates/jstream-protocol/README.md#calls", "crates/jstream-control/README.md#design"]
-->

### Engine and sessions

`Engine` is a handle around one `Arc` of shared state: the collection mutex, the
condvar the live ticker waits on (`Shared::ticker`, see *Timelines*), and the queue to
the snapshot thread. The drop ledger is a second mutex, outside that
`Arc`. Cloning it shares the engine, so a
host can give one clone to the server's connector and another to an MCP session.
`Engine::connect()` opens an `InProcessControl`, which holds a clone too: the engine
lives as long as any handle or session does. `Engine::handles` counts them, so a host
shutting down can log whether its own drop is the one that stops the engine.

A session follows the protocol's envelope
([jstream-protocol › Design](../jstream-protocol/README.md#design)) exactly as the
WebSocket API does, minus serialization:
- `hello` checks the version (`unsupported_version`; a host may hand the session to a
  client built against another protocol version) and assigns a `client_id`
  (`client_1`, `client_2`, …, unique per engine). A second `hello` returns the same
  identity with the current `rev`, and its `client_name` replaces the first in the audit
  log. A refused `hello` opens nothing.
- `send_binary` takes a device's camera frames (ADR-0283, [Device cameras](#device-cameras));
  before `hello` it fails with `handshake_required`.
- Every call before `hello` fails with `handshake_required`. `events()` does not need
  the handshake, as with the mock; `jstream-server` subscribes only after `welcome`.
- Request IDs are `req_1`, `req_2`, … per session, as `WsControl` numbers them, and
  come back in the `Response` and in the `state.changed` event a batch causes.
- Calls run to completion inside `call`, so their futures are already complete,
  except `video.snapshot`'s: it completes, and wakes its waker, when the snapshot
  thread has drawn the frame (see *Snapshots*). Frame sheets and `plugin.clap_rescan`
  complete the same way, from their own threads. Any executor drives the session, or
  a poll loop that parks until woken, and it needs no async runtime. It never fails
  with `Disconnected`. `output.start` and `output.stop` still block inside `call`
  while devices open and threads join.
- `pairing.start`, `pairing.answer`, `device.list` and `device.revoke` fail with `unsupported`: they
  concern whom a listener admits, which only the server in front of the session knows,
  and it answers them before they reach the engine
  ([ADR-0057](../../docs/adr/0057-server-answers-credential-calls.md)). Behind a server
  they never reach the engine, so the audit log doesn't record them; the server logs
  them. A device's `hello` reaches the engine as `device:<name>`, so the audit
  log names it.
- `ui_settings.get` and `ui_settings.set` fail with `unsupported` the same way: the
  server in front keeps the UI's settings
  ([ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)), so behind a
  server they never reach the engine either.
- `plugin.install`, `plugin.grant`, `plugin.enable` and `plugin.uninstall` run with no
  engine lock held (see *WASM plugins*). Built without the `wasm-plugins` feature, the
  engine answers `plugin.install` with `unsupported` and the other three with
  `not_found`, since nothing is ever installed. That is also how the mock answers, so
  the differential script sends `plugin.enable`, `plugin.grant` and `plugin.uninstall`
  for a plugin that isn't installed.

<a id="dependencies"></a>
## Dependencies
<!-- @section
covers = ["crates/jstream-core/Cargo.toml", "crates/jstream-core/src/private_file.rs"]
-->

`jstream-protocol` (the messages), `jstream-control` (the `Control` trait),
`jstream-graph` (the collection and every edit rule), `jstream-media` (frames, the
canvas `FrameSize` and the media clock's time base), `jstream-render` (the snapshot
and the pipeline compositor), `jstream-platform` (backend traits the host injects, and
the capture counters a `stats.tick` reads), `jstream-audio` (the mixer and its drop
counters), `jstream-encode` (the H.264 and AAC sessions and their drop counters),
`jstream-mux` (FLV and fragmented MP4), `jstream-outputs` (the reconnecting RTMP
publisher and the recording file sink), `jstream-sources` (the built-in kinds: their
descriptors and the sources that draw them), `jstream-jtunnel` (JTunnel's packets and
the playout the JTunnel receiver drives, ADR-0122), `jstream-plugin-proto` (the CLAP host
supervisor's block and control messages), `jstream-visca` (the VISCA commands, inquiries
and replies the PTZ heads exchange, ADR-0146), `jstream-plugin-wasm` (the wasmtime host the
WASM automation plugins run on; optional, behind the `wasm-plugins` feature, which is on
by default, ADR-0075), `jstream-cast` (the cast output's HLS window and session
states, ADR-0282), `serde` (the derives of the installed plugins' file,
ADR-0076), `jstream-youtube` (Google sign-in and the
Live API client behind the YouTube commands and `youtube` outputs), `serde_json` (settings
values: the audio filter kinds' defaults, what the mixer kernels read from a filter's
settings, and the CLAP kinds' parameter defaults), `socket2` (the JTunnel receiver's mDNS
listener, which must set address reuse before it binds port 5353, ADR-0221; already in
the tree under tokio with the same `all` feature), `png`
(encodes the snapshot readback; default features off, deflate stays pure Rust, allowed by
[ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)), `thiserror`
(`SourceFrameError`), `futures-core` (the `Stream` trait of event streams),
`arc-swap` (the published render snapshot and the mixer thread's list of bus and
source scopes), `blake3` (the digests a quarantine keeps of each blamed
shader, ADR-0097, and a project's stream-key scope, a hash of its path, ADR-0121;
already in the tree through `jstream-server`), `jiff` (the local date and time a folder
recording's file is named after, ADR-0262; already in the tree through
`jstream-sources`), `tracing` (see *Logging*) and, on Windows only,
`jstream-platform-windows` (`create_private_file` and `check_private_file` for the audit
log and the collection file, `src/private_file.rs`; the GPU capture hardware test,
`src/tests/windows_gpu.rs`, compiled only with this crate's `hw-tests` feature, uses it
too). No async runtime: `output.start` blocks the call until
the pipeline is up or has failed, and `video.snapshot` runs on a plain thread. Dev-dependencies: `jstream-control`'s `mock`
feature and `jstream-protocol`'s `fixtures` feature (the differential and parity
tests), `jstream-platform`'s `fake` feature (the pipeline test and
`tests/scenarios.rs`, and the CLAP fake hosts), `jstream-youtube`'s `fake` feature
(`src/tests/youtube.rs`), `rusty-opus` (the JTunnel receiver's Opus test codes its
stream with its encoder), `jstream-browser`'s `fake` feature (the browser pages in
`src/tests/audio.rs`, and the page API's updates in `src/tests/page_api.rs`: a granted
page's visibility on program and preview, directly and through a nested scene, the two
scenes, only the values its grant covers and a removal, an update held to the next
page frame going out as the clock moves on, nothing more once nothing changes, and nothing at all for a page without the grant; and a page given a bus reading `null`, then its levels and bands while an output runs, then `null` again; and a page granted live data reading its sender's keys as they land, and a key that goes as `null`), `jstream-crash` (the crash redaction's `Secrets` fed by the
YouTube secret hook, in `src/tests/youtube.rs`), `zune-jpeg` (decoding the preview's JPEG pictures in tests),
`insta` (the built-in kinds' snapshot, `schema/kinds.snap`), `wat` (the text-format
test plugins of `src/tests/automation.rs`), `jstream-midi` (the MIDI messages
`src/reactive.rs`'s tests feed the MIDI modifiers, ADR-0168) and `jstream-mcp`
(`tests/mcp.rs`); the tests also use `serde_json`
for settings values and saved collection files. All of them
are in lower layers
([R-ARCH-002](../../docs/RULES.md#R-ARCH-002)), and none of the clients depends on this
crate.

<a id="calls"></a>
## Calls
<!-- @section
covers = ["crates/jstream-core/src/engine.rs", "crates/jstream-core/src/session.rs", "crates/jstream-core/src/history.rs", "crates/jstream-core/src/kinds.rs"]
depends_on = ["docs/adr/0013-command-model.md", "docs/RULES.md#R-API-004", "crates/jstream-protocol/README.md#batches"]
-->

Batches and the collection queries run under the collection lock, so those calls
are serialized across sessions and their events are queued in the order the changes
happened. Placeholder output actions do too: they only step the state machine.
`clock.hold`, `clock.step` and `clock.release` (ADR-0172) do too: they hold or step the
media clock, wake the sources' thread and run the running show's tick and then the timelines', so a cue a step
passed fires before it returns; an `output.start` while the clock is held or still
ahead of real time, or a hold while an output runs, is `action_failed`.
`video.snapshot` reads `rev`, the published render snapshot, the live values and the
media clock's time under that lock and hands them to the snapshot thread after
releasing it (see *Snapshots*). A frame sheet's thread reads the same once per picture
(see *Frame sheets*), and a scene sheet follows its audio modifiers under that lock
before the picture is handed off. `plugin.clap_scan` and `plugin.clap_rescan` (0.106) run
outside it: a rescan runs plugin host processes for seconds and takes the collection
lock only to add the kinds it found (see *CLAP plugins* under Purpose).
`jtunnel.senders` (0.114) and `profile.get`'s `network` read the JTunnel receiver
outside it, taking only the audio sources' wanted-set mutex to clone the receiver.
`data.list` and `data.get` (0.140, ADR-0171) read the live data outside it, taking only
the live data's own lock. `midi.last_controls` (0.168, ADR-0178) is answered on the same
path, before the queries the graph answers: it takes the collection lock only to reach
the MIDI inputs, and reads each one's latest control change under `MidiInputs`' leaf
lock. `midi.last_notes` (ADR-0202) is answered the same way, reading each input's
latest note-on.
`camera.attach` and `camera.detach` (0.213, ADR-0283) and `camera.report_controls`
(0.215, ADR-0289) are answered on the session, which holds its own camera channels: an
attach reads the source under the collection lock, then attaches outside it
([Device cameras](#device-cameras)). `camera.controls` takes the collection lock only to
check the source exists, then reads the feed.
`scene.drawn_camera` (0.192) takes the collection lock only to check that the scene
exists, then reads the drawers' published cameras with no lock (see *Profile* under
[Contents: media](#contents-media)).
`quality.probe` (0.110) checks the output under the collection lock and finds its
session under the pipeline gate, one after the other, then measures on a thread of its
own with neither held (see *Contents: media*).

A pipeline `output.start` or `output.stop` holds the collection lock only while it
changes that output's state and queues events. Opening devices, waiting for the
compositor and joining threads happen after the lock is released, so another
session can run during that work. The two calls still cannot leave a live pipeline
behind a successful stop. The start records an in-flight generation before it
unlocks, and it settles `active` only while that generation is the one in flight.
`output.stop` in that window cancels the generation, waits until the start has
dropped any threads it opened, then settles `stopped`. The start answers
`action_failed` and does not settle `active`. Once the pipeline is `active`, stop
takes it, joins outside the lock and settles `stopped`. See *Outputs* and *Locking*.
`output.toggle` (0.181, ADR-0208) reads whether the output runs under the state lock,
then runs as the `output.start` or `output.stop` that resolves to, with its events,
audit entry and errors.

- **Batches** go to `jstream_graph::Graph::apply_batch`, which owns every edit rule:
  `rev_conflict` for a stale `expected_rev`, checked before `empty_batch`; then the
  edits in order on a working copy, the first failure aborting with `not_found`,
  `already_exists` or `invalid_argument` (`edits.<n>.<field>`) and nothing applied; on
  success `rev` goes up by exactly one, and the batch result lists the hotkey bindings
  the batch's deletes removed (`removed_hotkeys`), the controller bindings
  (`removed_bindings`, ADR-0122) and the keyframe overrides it dropped
  (`dropped_overrides`, ADR-0040 §1). The engine adds the per-client **idempotency
  keys** ([R-API-004](../../docs/RULES.md#R-API-004)): a batch whose key this client
  already used is not applied again and gets the `rev` it produced, even after `rev`
  moved on (the key check comes first) and without an event. Only applied batches
  are remembered, so a retry of a failed batch is applied. Keys are kept for the
  engine's lifetime ([protocol open question 6](../jstream-protocol/README.md#open-questions)).
  Each applied batch becomes one step of its client's undo history (see *Undo and
  redo*).
- **History calls** (`history.undo`, `history.redo`) apply a step's edits through the
  same `Graph::apply_with_running` (see *Undo and redo*).
- **Queries** that read the collection, and the kind queries, go to `Graph::query`,
  `output.list` and the `outputs` of `state.get` included; the graph holds the built-in
  kinds the engine gave it (`kinds.rs`), and the CLAP filter kinds a scan added. `output.status` reads the outputs' runtime state
  (`not_found` for an unknown one) with a `failed` one's `reason`, `cleartext` from its kind
  (`OutputKind::sends_key_in_cleartext`), and fills `key_set` from the key store after
  the collection lock is released (`internal` if the store fails). `video.snapshot` is answered here, not by
  the graph.
- **Actions**: `output.start` and `output.stop` (see *Outputs* below),
  `output.set_key` and `output.clear_key` (see *Stream keys* below), `scene.switch`,
  `studio.set_preview`, `scene.warm` and `scene.cool` (see *Program scene* below), `studio.set_warm` and
  `studio.set_rendering`, answered before the collection lock (a held rendering change
  once the program scene is primed with it; see *Program scene*), `audio.reset_loudness` (see *Audio routing*), which succeeds whether
  or not the mixer runs, `live.set` and `live.cancel` (see *Live values* below), and
  `values.set` (see [Shared values](#shared-values)), `channel.set_value`,
  `channel.nudge` and `channel.switch` (ADR-0183: no `rev` and no undo step; checked
  with `Action::channel_problem`, `not_found` for a channel the collection lacks, then
  handed to the channel driver), `scene.zoom_camera`
  ([ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md) §4: no `rev` and
  no undo step; it adds its steps to the family's zoom count and publishes the live
  values, and is `not_found`, `invalid_argument` or `action_failed` as the mock answers),
  `scene.drive_camera` and `scene.aim_camera`
  ([ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md): no `rev`
  and no undo step; they move the family's live aim from now, checked as the mock checks
  them),
  `timeline.play`, `timeline.seek`, `timeline.stop`, `source.restart` and
  `source.seek` (see [Timelines](#timelines)), `scene.set_keyframe` (see
  [Keyframe tracks](#keyframe-tracks)),
  `source.mute` and `bus.mute`
  ([ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md): they apply the
  `source.set_audio` or `bus.set_fader` mute they stand for, as `item.show` below does,
  with a `rev` and no undo step; an unchanged mute emits nothing, and a missing target is
  `not_found`),
  and `item.show`, `item.hide` and `item.toggle`
  ([ADR-0101](../../docs/adr/0101-item-show-hide-actions.md)). Those apply the
  `item.set_visible` they stand for (`toggle` reads the placement's visibility first,
  `State::visible_in`): a `rev`, `state.changed` and an entry in the undo-conflict log,
  but no undo step (`History::record_batch` with no inverse). When the program scene's
  tree holds the item, the item's effect isn't an instant one with no delay, and
  program's own placement of the item is the one that changed (its `visible_in` for the
  program scene differs after the edit), the engine reads what is on screen first (`snapshot::on_screen`, looking at sources
  quietly so the probe reaches none) and puts a Move toward the program scene on the
  studio, by item, with the default preset's duration and easing and its `unmatched`
  (none for a `cut`): every other item pairs with itself and holds still, and only the
  changed one appears or disappears with its effect. In a 3D scene whose camera moves on
  its own, the screen's camera is moved by the family's camera motion as the scene's is,
  so the Move starts from the camera on screen and doesn't jump to the camera without
  its motion and glide back. A preset that lasts no time, the
  initial cut included, starts no run, so the item shows or hides on the next frame
  even when it has its own effect. A `cut` that stores a duration still plays that
  effect over it. A transition in flight is
  continued from what is on screen, and one that draws a 3D scene as it is hands its
  running fades on (`Running::carried`, ADR-0237), as it does to a switch or a
  keyframe placed (ADR-0240); a press program doesn't see (another keyframe's
  placement) leaves it as it is. A source the next plan reaches again restarts as on a
  switch (`restart_on_show`). An item of the internal show scene's own (`scene_id`
  omitted) plays the same effect over program on its own instead
  (`State::show_scene_shown`): its fade (`transition::ShowFade`, from the item's
  `appear` or `disappear`, delay and easing and the default preset's duration, easing
  and `unmatched`) goes on the studio beside program's transition, which keeps
  running, so the two overlap (*Snapshots*, The show scene). The show runner shows and
  hides overlays through `State::set_show_scene_item_shown`, as the engine (logged as
  `engine`'s change for undo conflicts): with a `fade_ms`, a plain linear fade of that
  length with no delay replaces the item's effect, and 0 cuts.
  `live.list` is a query answered from the gesture table, and `values.list` from the
  shared values.
- **`studio.get`** reads the program and preview scenes under the collection lock, and
  **`privacy.get`** always reads off (see *No privacy screen* below).
- **`source.sizes`** reads each source's size, and every plan and stats tick sends a
  `source.size_changed` for each one that changed, under the collection lock (see
  *Source sizes* in *Snapshots*). A source's `error` (its last build failed, or the
  running source's `failure`: a page that didn't load, a file that stopped decoding) and
  `warning` (what of its file it doesn't show) are kept beside the sizes
  (`State::problems`) and a change of either is a change too (protocol 0.202).
- **`capture.targets`** lists the platform capture backend's displays, then its
  windows, then the video-device backend's devices, each with the formats the engine
  reads of it (uncompressed RGBA, BGRA, NV12 or YUY2, and MJPEG), with no engine lock
  held, since listing windows and devices calls the OS, and the camera controls it can
  set (`VideoDevices::controls`, since 0.105), then the audio backend's input devices,
  then its output devices (`AudioIo::devices`, since 0.195), each marked `primary` when
  it is the system's default of its direction, then the capture backend's Spout senders
  (since 0.225, ADR-0317), the active one marked `primary`. A device whose formats or controls can't
  be read is listed without them. With no backends it answers `action_failed`, and so it
  does when the OS refuses all three lists; when one fails, it answers with the others
  and logs a warning.
- **`font.list`** ([ADR-0092](../../docs/adr/0092-installed-fonts-query.md)) reads the OS's font folders
  (`jstream_sources::installed_fonts`) on the first call, with no engine lock held, and
  keeps the list in `Shared` for the engine's life (`tests/fonts.rs`, with a folder of
  its own through the test-only `with_font_dirs`). A font whose path isn't UTF-8 is left
  out, since a lossy copy of its path would name another file.
- **YouTube** actions and queries (`youtube.*`) run with no engine lock held, since
  most call the Live API (see *YouTube* under *Outputs*). Without `with_youtube`,
  YouTube's API features are off: `youtube.status` answers `unavailable` and the others
  `action_failed` saying the build has no OAuth client, and clients hide them.
- **Codec downloads** (`codec.downloads`, `codec.download`, `codec.delete`, protocol
  0.69, `codec_downloads.rs`) are answered from the codec backend's
  `Codecs::downloads`, `download` and `delete_download` with no engine lock held, since
  a download blocks for as long as Cisco's server takes. The list says, per download,
  whether `Codecs::list` has a hardware encoder for its codec. An ID the backend doesn't
  list, or an engine with no backends, is `invalid_argument` on `download_id`; a failed
  download or delete is `action_failed` with the platform's reason. With no backends
  the list is empty, as the mock's is.
- **Plugin** actions (`plugin.*`) run with no engine lock held, since a plugin loads,
  and may call back into the engine, while its install or enable waits (see *WASM
  plugins*).
- A call, query or action this engine does not implement answers `internal`, as the
  mock does: so far `overlay.*`
  ([ADR-0210](../../docs/adr/0210-shows-a-run-order-with-bookmarks.md)), until overlay
  tracks land, and `studio.get`'s `overlays` stays empty. The `show.*` run actions are
  the show runner's ([Shows](#shows)); the mock still answers them `internal`.
  `show.set` and `show.delete` are edits, applied by the graph like any other.

The engine's answers are the mock's for the differential script: `tests.rs` runs one
script of calls against both and compares results, error codes and fields, and events.
That script does not call `video.snapshot`. The mock has no compositor and answers it
with `internal`, so the two are not compared. Nor does it call `capture.targets` or `font.list`,
which the mock answers with a made-up display and window, and made-up fonts. It does send the folder, label and
metadata edits ([ADR-0024](../../docs/adr/0024-scene-structure.md) §3 and §4): each
refusal (a scene's missing label too), the in-use deletes, the reads, undo and redo,
and a filed, labelled scene's and a labelled source's delete, which the test checks applies, undone with their metadata;
`history.rs` checks the engine's undo of them further. It sends the keyframe edits
([ADR-0049](../../docs/adr/0049-keyframe-scene-model-and-evaluation.md)) too: overrides
written and cleared (a group's child among them), each refusal, a `live.set` on a keyframe scene, the refused parent
delete, and a keyframe scene with a role deleted and undone. It leaves out an
`item.remove` that drops an override, since the mock leaves the batch result's
`dropped_overrides` empty. The mock stays the reference
clients were developed against, and `jstream-graph` the only implementation of the edit rules
here.

<a id="undo"></a>
## Undo and redo
<!-- @section
covers = ["crates/jstream-core/src/history.rs"]
depends_on = ["crates/jstream-protocol/README.md#undo"]
-->

Per client ([ADR-0013](../../docs/adr/0013-command-model.md),
[ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)), in `history.rs`, under the
collection lock:
- **Stacks.** Each `client_id` has an undo stack and a redo stack. An applied batch
  pushes one step holding the inverse batch the graph returned, and clears the redo
  stack. An undo applies that inverse as one batch (`rev` + 1, `state.changed` with
  `cause: undo`) and moves the step to the redo stack, now holding the inverse the
  graph returned for the undo, which is the step again; a redo does the reverse. A
  step keeps the `rev` its batch first produced (`step_rev`). The undo stack keeps the
  newest 100 steps by default (`with_history_limit`; 0 keeps none). A session's
  history is dropped when it closes, since a reconnecting client gets a new
  `client_id`, and every client's when a project is opened or created, or a save as
  rewrites asset references ([ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md)).
- **Order of checks.** A used idempotency key returns its first result (keys are
  shared with batches and store the whole result); then `expected_rev`
  (`rev_conflict`); then an empty stack (`history_empty`). None of these drops a step.
- **Conflicts.** Each applied batch, undo and redo is logged with what it *touched*,
  the `Touched` set `jstream-graph` returns with it, from its edits and the inverse's
  (so a delete also names what it
  removed): objects created or deleted, objects used (an item's scene and source, both
  sources of an `item.set_source`, a `scene` source's scene, a duplicate's original,
  the scenes an `item.move` and its inverse name, the profile an `output.set_encoder`
  names, the preset a scene override or `transition.set_default` names, what a hotkey
  binding's action names), properties
  set (names, a scene's
  role, an item's placement, whether set as a transform or a geometry, crop,
  visibility, opacity and blend, an item's index, which `item.move` also sets, which
  source an item places, each settings parameter, a filter's switch, settings
  parameters and index, an output's target and encoder choice, a profile's
  encoding, each audio field a `source.set_audio` or `bus.set_fader` sets, a bus's
  name, a send's gain, a preset's fields, a scene's transition overrides, an item's
  transition settings), the scenes' order, the canvas size, and the default preset. A send is an object of its own, which uses its source
  and its bus, so changing two sources' sends into one bus doesn't conflict, and
  deleting a bus conflicts with every change to its sends. An undo or redo first applies the step's edits to a copy of the
  graph, so the step's touched set includes what they touch *now*: undoing
  `scene.create` also deletes the items the scene holds now, even ones whose own step
  was dropped. The step conflicts with another client's later entry, logged after
  the step was last applied or undone, when either creates or deletes an object the
  other touches, when both set the same property, when both reorder scenes, when
  both set the canvas size, or when both set the default preset. Two
  items added to one scene do not conflict. A conflict fails with `undo_conflict`
  naming the first such entry, nothing applied, and the step dropped. Edits that
  pass the check but no longer apply also fail with `undo_conflict`, naming the latest
  entry by another client, and drop the step. Edits that fail only because an output
  is running (undoing `output.create` while it runs, or a running output's
  `output.set_audio_buses`, which would move it to another bus) answer the graph's own
  `invalid_argument` and keep the step for a retry once it is stopped; with no other
  client's entry to blame, any other failure does too. The log is pruned to the oldest
  `since` of any kept step. Only when there is no conflict does the copy replace the
  graph.
- **Not steps:** actions (outputs, stream keys, live values), queries and history
  calls. A gesture's step is its committing batch.
- **The engine's own changes.** When an effect pack's new version moves filters'
  settings through its renames (#1353, [Snapshots](#snapshots)), that revision is
  logged under the client `engine` with the filters' settings as touched, and is no
  step. A client's earlier step that set those settings then conflicts with it, so its
  undo fails with `undo_conflict` instead of writing an old ID back. A new version is
  that revision even when no filter of the kind is left to move (#1418), so an earlier
  step that re-adds a deleted one with the old IDs, which the new version refuses, also
  fails with `undo_conflict` (a step that no longer applies names the latest other
  change), not `invalid_argument`.

<a id="live-values"></a>
## Live values
<!-- @section
covers = ["crates/jstream-core/src/gesture.rs"]
depends_on = ["crates/jstream-protocol/README.md#live-values"]
-->

Live values ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)) live in
`gesture.rs`'s table, under the collection lock, and reach the render thread through
the render parameter channel, never through the collection:
- **`live.set`** checks the message's shape (1 to 256 values, each a live-adjustable
  setter, a fader's carrying its gain alone (`live_problem`), room for a new gesture
  among the client's 16), refuses a `send.set` to a send that doesn't exist
  (`values.<n>.bus_id`: a live value never adds a send, ADR-0213),
  then applies the values to a copy of the graph exactly as a batch would, naming a failure `values.<n>.<field>`.
  The copy is thrown away: `rev`, the undo history, the collection file and every
  collection read stay as they were. The values go into the gesture, each taking its
  parameter (an item's placement, set by `item.set_transform` or `item.set_geometry`,
  or its crop) from any gesture that held it, and the table is published on the
  channel (`RenderHub::publish_live`, a `LiveParams` of per-item overrides, swapped
  with `arc-swap` only when it changed). A value whose `scene_id` names a keyframe
  scene is a parameter of its own, the keyframe's field of the item (protocol 0.53,
  #846), so a
  gesture on the parent's item and one on the keyframe's can both be open. A batch
  that deletes an item, or a keyframe scene, drops the live values addressed to it.
- **Source settings** (`source.set_settings`, protocol 0.67,
  [ADR-0091](../../docs/adr/0091-source-settings-as-live-values.md)) are live values
  too, for the parameters the source's kind marks `live`; a patch naming any other is
  refused at `values.<n>.patch.<param>` (`check_live_settings`). Each key of each
  source is a parameter of its own. So are, since protocol 0.184
  ([ADR-0213](../../docs/adr/0213-number-drags-follow-live.md)), each `live` setting of
  each filter (`filter.set_settings`, checked against the filter kind's descriptor the
  same way, the filter found by `State::filter`), each item's opacity
  (`item.set_opacity`, a keyframe scene's override a parameter of its own as for
  placement), each source's and bus's fader (`source.set_audio`, `bus.set_fader`, the
  gain alone) and each send (`send.set`). None of these go on the channel: while any
  gesture holds one, the engine keeps `shown`, the collection with those values applied
  (`Graph::with_values`, which keeps `rev`), and uses it instead of the collection for
  the live sources, the audio mix and the render snapshot, rebuilding it (and
  publishing a snapshot) when the setting values change, when a gesture ends and after
  every applied batch, undo and redo. The mixer's audio sources and the bus routing
  follow `shown` too (`redraw`, `route_audio`), so a live fader or send is heard as it
  moves. No collection read shows it. A batch that deletes a source, filter, item, bus
  or send drops the live values addressed to it (`Gestures::drop_missing`), and a
  committed one is in the collection, so it doesn't wait on the releasing list.
- **Value bindings** ([ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md))
  add their setter edits to `shown` the same way, after the gestures' values, so a
  moved control wins over a gesture on the same setting; through them `shown` also
  carries filter settings, faders and sends, which the mixer and the render snapshot
  follow as they follow a stored change. The `jstream-values` thread rebuilds it when
  those edits change, at most about 30 times a second, or 60 while a value is moving
  (ADR-0190).
- **A show's audio tracks** put their faders' levels in `shown` the same way, before
  the gestures' values and the bindings' edits, so a drag or a moved control wins
  ([Shows](#shows)); the live ticker rebuilds it when they change, a frame at a time
  while a fade runs.
- **The channel.** The render thread reads it after it adopts the snapshot on every
  tick, with a pointer compare, and hands a replaced one to the collector
  (`RenderReader::adopt`, R-RT-003). `compose` applies an item's live placement and
  crop wherever the item is drawn, nested passes included, with no new snapshot and
  no allocation. Each layer a keyframe scene draws carries the keyframe and which of
  the item's geometry and crop it overrides (`Through`): there the keyframe's own live
  value wins, then the item's own in a field the keyframe doesn't override (it follows
  the parent there, ADR-0049 §1), then the shot's. A keyframe's live value shows
  nowhere else. A running transition's tracks, a group's children moving inside its
  layer among them, are the exception: they move between
  the items as the collection holds them, so a live value on a program item shows once
  the transition ends. `video.snapshot` and the preview thread read the channel with the
  snapshot under the lock, so a snapshot or a preview picture shows an open gesture as
  the output does; a preview stream is due when the live values change.
- **`live.changed`** is coalesced per gesture: a gesture whose last event is at least
  1/30 s old sends its unsent values at once; otherwise the `jstream-live` thread sends
  the newest values when the interval is up. The thread starts when there is such work
  and exits when there is none, and never holds the lock while it sleeps.
- **Commit.** A batch with `ends_gesture` is refused with `invalid_argument` unless the
  client has that gesture open; it is checked after the idempotency key, so a retried
  commit gets its first answer. Once the batch applies, the gesture's unsent values go
  out, then `state.changed`, then `live.ended` (`committed`, with `rev`). The gesture's
  values move to the releasing list with the render generation current after the
  commit (the generation of the snapshot that carries it), and leave the channel once
  `RenderHub::caught_up` says the render thread holds that generation or is stopped.
  That is checked at once, then by `jstream-live` when it next wakes (within one
  coalescing interval, 1/30 s, if it was already sleeping) and every 4 ms after that,
  so the render thread never waits and no frame shows the value from before the gesture in between
  ([ARCH › Threads](../../docs/ARCHITECTURE.md#threading), "Live-value handover").
- **Cancel and expiry.** `live.cancel` and a session's end (`InProcessControl`'s drop)
  send the gesture's unsent values, then `live.ended` (`cancelled` or `expired`), and
  drop its values from the channel at once. Cancelling a gesture that isn't open is a
  no-op that succeeds. Each such gesture gets one audit entry (see *Audit log*); a
  `live.set` never does.
- **Deletes.** After every applied batch, undo and redo, live values on an item that is
  gone are dropped from every gesture and from the releasing list.
- **Not yet:** a parameter channel for the values drawn through `shown`, so a drag on
  one costs no copy of the collection and no replan per value, and a sample-accurate
  ramp for a live fader or send (ADR-0213's consequences).

<a id="program-scene"></a>
## Program scene
<!-- @section
covers = ["crates/jstream-core/src/studio.rs", "crates/jstream-core/src/transition.rs"]
depends_on = ["crates/jstream-protocol/README.md#transitions"]
-->

The program scene is runtime state in `studio.rs`, under the collection lock beside the
outputs' state, not in the graph
([ADR-0030](../../docs/adr/0030-studio-state-and-scene-switching.md)). `scene.switch`
sets it (`not_found` for a scene the collection doesn't have) and emits
`studio.changed`, with no `rev` change; a switch to the scene already on program emits
nothing. After every applied batch, undo and redo the engine reconciles it: the collection's first
scene goes on program when it is created, a deleted program scene gives way to the
first scene left (or none), and a reorder never moves it. A scene's `role` changes none
of this: a group is a scene here, and can go on program. The internal show scene is the
exception (*Snapshots*, The show scene): `scene.switch` and `studio.set_preview` refuse it
with `invalid_argument`, the first scene that goes on program or preview is the first other
one, and marking the scene on program or preview as the show scene moves them to it
(`Engine::set_show_scene`, which then emits `studio.changed`). A batch, undo or redo that moves
program emits `studio.changed` right after its `state.changed`, naming the same request. The
mock applies the same rules, and the differential script holds the two to each other.
Program is not saved in the collection file, so an engine that loads one (a restart) starts
with its first scene on program. The program mix, on the render thread and in
`video.snapshot`, draws the program scene, and a switch re-plans it.

**Preview** ([ADR-0052](../../docs/adr/0052-transition-mechanics-and-studio-preview.md))
follows the same rules: `studio.set_preview` sets it (`not_found` for a
missing scene; setting the scene already there emits nothing), the first scene goes on
preview when it is created, and a deleted preview scene gives way to the first scene
left. A switch never moves it, and nothing draws it until E2's preview mix does. The
studio also names the **warm scenes** (ADR-0117 §7 and
[ADR-0149](../../docs/adr/0149-where-warm-scenes-are-pinned.md), `Studio::warm`, which
reads the collection): the Preview scene, then the scenes whose `keep_warm` option is
on, in display order, then the scenes a hotkey's or a trigger binding's `scene.switch`
names, then the scenes most recently on program, never the program scene or the show
scene, each once,
at most the warm budget in all. The Preview scene is warm even past the budget. Right
after it comes the upcoming scene, the one a show runs to next (`Studio::upcoming`,
named with `State::set_upcoming`, `not_found` for a scene the collection doesn't hold;
`None` while no show runs; the running show names the scene of the program clip after
the one under its play head, see [Shows](#shows)): unless
it is on program or is the Preview scene, it is warm past the budget and the GPU limit
too, so a media file on it is held at its first frame and the cut to it starts nothing.
After it come the scenes `scene.warm` warmed
([ADR-0288](../../docs/adr/0288-a-scene-is-warmed-on-request.md), `Studio::request`,
the longest warmed first, at most `MAX_WARM_SCENES`, one more letting go of the oldest),
warm past the budget and the GPU limit too, until each goes on program
(`Studio::switch` ends its request), `scene.cool` lets it go (`Studio::cool`) or it is
deleted; `scene.warm` refuses a keyframe scene (`invalid_argument`) and changes nothing
for the program scene. `Studio::warm_by` names why each scene is warm (`WarmBy`), for
`studio.get`'s `warm`. A budget of 0 keeps only those. A deleted scene stops being
upcoming or warmed, and is forgotten. The budget is `studio.set_warm`'s (0 to
`MAX_WARM_SCENES`, `DEFAULT_WARM_SCENES` until set, `invalid_argument` past it), an
application setting: it changes no `rev` and emits nothing, a newly opened collection's
studio keeps it (`Studio::fresh`), and `studio.get` reports it. The engine answers it
before taking the collection lock (`Engine::warm_call`): it sets the budget, republishes
the warm scenes, and, with the collection lock released, saves the number in the file
the host named with `Engine::with_warm_file` (`warm_file.rs`, `warm-scenes.json` in the
data folder for the desktop app and the daemon), which the next start reads back. A
file that can't be read or holds too many is logged and read as none. Since 0.117 the
call's `gpu_mib` also sets the warm scenes' GPU-memory limit
([ADR-0150](../../docs/adr/0150-the-warm-scenes-gpu-byte-budget.md), `Studio::gpu_mib`,
0 for none, the default), which a call without it keeps; the studio keeps it as it
keeps the count, `studio.get` reports it as `warm_gpu_mib`, and the file holds it
beside the count (a file without it has no limit). Their captures stay running (see
*Preview streams*), and their other sources never rest (`LiveSources::set_warm`), so a
page they show stays loaded and painting, and a `restart_on_show` media file waits at
its start with its first frame decoded.

Whether each warm scene is **ready** (ADR-0288) is `warm_ready.rs`'s `WarmReady`, which
`State::sync_warm` feeds after every plan (from `sync_sizes`), after `studio.set_preview`,
`scene.warm` and `scene.cool`, and once more after a call's `take_primes`. A scene is
ready once every source it draws, as `WarmCaptures` planned it, has settled
(`LiveSources::build_of`: its latest build installed, started or failed) and, while the
snapshot thread shares the program stage's GPU context (`SharedGpu::lends`), it has
been drawn ahead there with what it draws now: a `Print` of its sources' builds and of
how often a batch touched it. A scene whose print moved on (a source built again, a
batch that `State::take_primes` would have primed it for, which it leaves to the warm
scene's own prime, or `scene.warm` on a warmed scene) asks for another prime once its
sources settle; `flush_warm` plans those under the collection lock and queues them with
it released (`SnapshotWorker::prime_scene_then`, a newer prime of the same scene taking
the place of one still queued), at the call, at a source's install, at
`replan_and_sync`, when the engine gets a GPU context and with the collection's primes.
Each prime's answer (`warm_primed`, on the snapshot thread) marks its print primed if it
is still the one queued, syncs again and flushes what that asks for. Without a shared
context a scene is ready once its sources have settled; a cold one never is. A change to
what `studio.get`'s `warm` reports sends `studio.warm_changed`.

The **3D rendering switches** (`studio.set_rendering`,
[ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)
decision 1) are an application setting too, checked before the collection lock
(`rendering_refusal`) and applied by `Engine::apply_rendering`: a `screen_space_steps` that isn't one of
`SCREEN_SPACE_STEPS`, a `max_probe_resolution` that isn't one of
`PROBE_RESOLUTIONS`, a `model_resolution` that is neither 0 nor in
`MODEL_RESOLUTION_RANGE` (50 to 100), a `min_model_resolution` outside it, a
`model_antialiasing` that isn't one of `MODEL_ANTIALIASING`, a `model_post_antialiasing`
this version doesn't know, a `model_temporal_history` that isn't one of
`TEMPORAL_HISTORY`, or a 3D model limit that isn't one of its choices
(`RenderFeaturesChange::model_limit_refusal`), is `invalid_argument` and changes nothing; otherwise each switch the
call names takes its value
(`RenderFeatures::with`), the live sources' `FilterAssets` take them
(`LiveSources::set_features`), and the 3D model limits (with `model_compress_textures`, ADR-0269) become the `ModelLimits` the
sources' `Context` loads model files under (`live::model_limits`), every `model` source
built again when they changed, each frame's compositor holds its uploads, mip chains and
sky bakes compact as `compact_textures` says (`Compositor::set_compact_textures`, ADR-0270),
and the engine re-plans when one changed and, with the
collection lock released, saves them in the file the host named with
`Engine::with_rendering_file` (`rendering_file.rs`, `rendering.json` in the data folder
for the desktop app and the daemon), which the next start reads back. A change then
primes every scene, with the file's lock released (*Priming*, under *Snapshots*). With a
GPU context to share, a valid change that alters the switches and finds a scene on
program is held first (`Engine::held_rendering`): the program scene is planned with the
new switches and primed (`SnapshotWorker::prime_then`), and the change is applied,
audited and answered on the snapshot thread once that prime is drawn or skipped, so the
output keeps drawing the old way meanwhile rather than freezing on a frame that compiles.
While one is held, a later change is compared with the switches the held ones leave and
queued behind them, primed if it changes them and otherwise queued to apply in its turn
(`SnapshotWorker::then_in_turn`), so the changes apply in the order they were called
(`a_rendering_change_held_for_its_prime_keeps_call_order`). A held change waits for every
prime queued before it, a previous change's other scenes among them, so one made soon
after another can take seconds to answer.
Any other change is applied and answered at once. A file that can't
be read is logged and read as none, and a switch it leaves out takes its default (on, but screen-space reflections off, and
models drawn with 4 samples, ADR-0242). `studio.get`
reports them as `rendering`. Every plan reads them (see *Snapshots*).

**Transitions** ([ADR-0029](../../docs/adr/0029-transitions.md)). A switch resolves its
preset (`transition::resolve`: the preset it names, else the new scene's
`transition_in`, else the old scene's `transition_out`, else the default). A `cut`, a
zero duration, or a kind this engine can't run puts the scene on program for the next
frame. A `fade`, `move` or `stinger` puts it on program at once too, and keeps a `Running`
transition beside it in the studio: where it starts from, the scene it goes to, its
start on the media clock, and the resolved preset. `studio.changed` names the preset and
the transition's length. While it runs, `snapshot::plan_program` plans the transition
instead of the program scene: `transition::plan` pairs the starting items with the
program scene's (as the collection holds them now, so an edit mid-transition shows),
and the shot carries one `Track` per item, which the render thread samples at each
frame's time. The plan's wake time includes the end, so the engine re-plans then, sees
the transition has ended and lets it go; from that frame the program scene is drawn
alone. That plan still looked at the scene it left, so the engine plans once more at
once without the transition: the sources only the old scene drew are then not reached,
and a switch back shows them again (`restart_on_show`) and they rest meanwhile, even when
nothing else asks for a plan before it (#1185). A switch while a transition runs samples it at the switch time
(`snapshot::on_screen`, the function the render thread draws with) and starts the new
one from those items, so nothing jumps
([ADR-0052](../../docs/adr/0052-transition-mechanics-and-studio-preview.md) §1). A transition that has ended
though no plan has let it go yet (the clock held, [ADR-0172](../../docs/adr/0172-a-media-clock-a-client-can-hold-and-step.md)) isn't sampled:
`snapshot::still_on_screen` finds it ended, and the switch, `set_keyframe` and
`item.show` start from the program scene at rest, as after the plan that lets it go
(#1598, #1632). Any of them that cuts short a Move drawn as the scene carries that
Move's running fades (`Running::carried`, found by `Engine::running_fades` through
`snapshot::glide_fades`, ADR-0237 and ADR-0240), and an `item.show` or `item.hide` that
starts from program at rest or so is marked `Running::in_place`. A switch to the scene already on program, even
mid-transition, does nothing. An edit that moves program drops the transition.
Beside it the studio keeps the show scene's items fading in or out on their own
(`Studio::fades`, one `ShowFade` per item: its start, direction, effect and timing),
which no switch touches. A new fade of an item replaces the one it ran; one reversed
partway with no delay on either side starts as far along as the last had still to go
(`ShowFade::after`), so it turns back without a jump. Each plan first lets go of the
fades that ended, or whose item left the show scene (`Studio::end_fades`).

A `stinger` pairs nothing: what is on screen shows until its `cut_ms` (at most the
duration) and the new scene from then on, with no effect (`transition::cut_under`). Its
`scene`'s items, planned as the scene places them, are drawn over both as
`Track::Through` (`transition::through`): each comes in by its own appear effect after
its delay plus `stagger_ms` × its index and is in by the cut, then goes by its disappear
effect after the cut by the same delay, and is gone at the end. The transition runs for
its whole duration. A preset with no scene cuts at the cut point; the scene it names
can't be deleted while it does (the graph lists the preset as a blocker, and
`delete.plan` sets its `scene` to `null`). The stinger scene's sources are shown when it starts, so a
`browser` source with `restart_on_show` plays from the beginning each time.

Pairing and its inputs: each visible item that has a frame (or places a nested scene,
or a `display` or `window` source showing its capture) becomes a `Visual` at its stored opacity, its
placement converted to a geometry (a legacy placement through `ItemGeometry::from_legacy`
at its frame size; a reflection is not kept mid-transition). `move` pairs by source as
the protocol says, except between two members of one family (a scene and its keyframe
scenes, `State::family_of`, decided when the switch starts): those show the same items,
so it pairs each item with itself (`Running::by_item`, ADR-0049 §3), which stays exact
when a source is placed twice or an item is hidden on one side. For `move`, a nested scene's items are flattened into its parent only
when its item covers the canvas exactly (an identity placement, no crop, not rotated)
and is opaque, so a scene shown at another size or faded moves as one image
(ADR-0052 §2). Within a family, such a group carries its children's own tracks,
planned by item between its two sides with the group item's timing, which the pass
that draws its layer samples at the frame's time (ADR-0049 §3), and the layers the
two sides planned for it, with their chains and boxes, are dropped when no track reads
them; a switch mid-Move holds them where `on_screen` finds them. Stagger delays only
the incoming items (§3). A switch into a keyframe scene gives `transition::plan` that
keyframe's overrides, and an item the keyframe times
([ADR-0129](../../docs/adr/0129-keyframe-timing-and-more-easings.md)) takes its delay
and easing in place of the item's own and its duration in place of the preset's, on
either side of the switch; a group's children still follow the group item's timing.
A switch's `via` ([ADR-0166](../../docs/adr/0166-moves-curve-through-keyframes-turn-as-one-and-may-orbit.md)
decision 2) is checked when it starts (`transition::check_via`) and kept on the
`Running` only for a Move within the family. The planner then plans each stop as a side
of its own into a scratch shot it drops (`Planner::pass_through`), so nothing only a
stop shows is drawn, and gives each pair its values in the stops that show it
(`Track::Pair`'s `via`, `Stops`); the sampler runs the pair along one curve through
them. A group's children inside its layer go straight between their ends.
Audio does not follow a transition
yet (D29).

Cameras ([ADR-0094](../../docs/adr/0094-scene-cameras.md) decision 7): each pass of a
scene carries the cameras its effective camera comes from (its own or a keyframe
variant's override, and a variant's parent's) as `Pass.camera`, and live
`scene.set_camera` values resolve through them as committed ones do
(`LiveParams::camera`): a live removal of a variant's override falls back to its
parent's camera, and a live removal of the parent's makes its variants 2D. The switch records the camera on screen when it starts
(`Running.from_camera`, which a switch mid-Move takes from the running Move). A Move
between two 3D scenes interpolates the camera with the Move's own timing
(`move_camera`: `lerp_camera` for a straight Move, or along the curve through the
cameras of a path's stops, `TrackCameras.via`, a 2D stop through the framing camera,
and around the target under a `camera_path` of `orbit`, `Run::orbit`, ADR-0166
decisions 2 and 3; its focus and blur too, a side with no focus taken as focused where the
other is with no blur, [ADR-0108](../../docs/adr/0108-camera-depth-of-field.md)) and draws both sides' tracks through it. A Move between a 3D side and
a 2D one moves too ([ADR-0128](../../docs/adr/0128-moves-between-2d-and-3d-glide.md)):
`Planner::track_cameras` takes the canvas's framing camera for the 2D end, which draws
it as 2D does, unless `Planner::transition` finds an item on the 2D side that the
framing camera would draw differently (tilted, turned, pushed in depth or a billboard,
`framed_alike`), in which case it plans a Fade of the same duration, its sides planned
again unflattened as a Fade's are; the engine no longer fades such a switch up front. A Fade
keeps each side's own camera on its items. A keyframe of a 2D scene may have a camera
of its own (`PassCamera::committed` is the override, else the parent's), and a live
removal of a 3D parent's camera makes its keyframes 2D while it lasts. A stinger's items are seen through their
own scene's camera (`TrackCameras.overlay`), none for a 2D stinger scene, in a
`depth_run` of their own (one past every run held from the screen,
`TrackCameras.overlay_run`), so they sort among themselves and stay over the scenes
under them and over a stinger they cut short. A switch that cuts a transition short takes what is on screen with the
camera each item was seen through and the depth run it sorted in (`Seen::Held`): it
leaves through that camera, a stinger's items still over what they covered (a whole
scene's picture, drawn flat, holds its scene's own camera, which drew it, so a Move
from it starts there and not at the framing camera of a 2D side), and only a
screen seen through one camera (a Move cut short) moves it toward the new scene's, for
every track; one seen through several (a Fade or stinger between cameras) makes the
switch a Fade (`transition::shared_camera`).

<a id="timelines"></a>
## Timelines
<!-- @section
covers = ["crates/jstream-core/src/timelines.rs", "crates/jstream-core/src/tests/timelines.rs", "crates/jstream-core/src/sequences.rs", "crates/jstream-core/src/tests/sequences.rs"]
depends_on = ["crates/jstream-protocol/README.md#timelines", "docs/adr/0115-timelines-on-the-wire.md"]
-->

The engine plays timelines ([ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md))
as studio state beside the program scene (`timelines.rs`): `Timelines` keeps, for each
one playing, when its pass 0 started on the animation clock (the media clock the sources
and the render thread draw on, in nanoseconds), how far its cues have fired, its pass,
and the client and request that started it. Nothing of it is saved or undone. A timeline's labels
([ADR-0133](../../docs/adr/0133-labels-on-hotkeys-and-timelines.md)) are collection
state the graph checks and saves; playing ignores them. The tests show a label gathering
two keyframe scenes, their hotkeys and a timeline in one `label.members`, and their
preset changed in one batch that one undo takes back.
- **Schedule:** a stored `TimelineInfo` becomes `jstream-anim`'s `Timeline` (`schedule`),
  whose `due` gives each cue's exact fire time in a window, `seek` the state cues a seek
  runs, and `position` where it is. `Timelines::advance` takes the cues due up to now,
  marks them fired (a half-open window, so each fires once a pass) and reports a new
  pass (`looped`) or the end of a `once` timeline (`ended`, which stops it);
  `next_due` is the next cue or pass boundary.
- **Ticks:** the live ticker (`live_tick`, which also sends coalesced `live.changed`
  events) runs the running show's tick ([Shows](#shows)), then `timeline_tick`, so a
  sequence the show started is ticked with the others, then waits until the next
  timeline or show point is due, as well as until its gestures are. A tick runs every playing timeline's due cues in time order
  across timelines, in up to `MAX_ROUNDS` (16) rounds: a cue that plays a timeline starts
  it at the cue's time, so that timeline's first cues are due in the next round. A
  round sends each loop or end in time order with its cues, once the cues due at or
  before that pass boundary (`boundary`) have run, and drops it when one of them
  stopped that run or started the timeline again (`send_timeline_step`): a stopped
  timeline sends no `looped`, and a run restarted before its end sends no `ended`
  after the new run's `started`. A round collects every
  timeline's due fires before it runs them, and skips a fire when an earlier cue in
  that round stopped its timeline or started it again (`started_ns`); a timeline that
  only reached its own end still runs the cues that were due before the end. When all
  16 rounds ran with cues due (timelines that start each other, or one that plays
  itself, at 0), the next tick waits at least `CAPPED_WAIT_NS` (a frame at 60 fps), so
  such a cycle fires at most 16 cues a frame instead of spinning the ticker.
  `timeline.play` and `timeline.seek` from a client run a tick before they return and
  start the ticker while a timeline plays (`start_ticker`), or, if it is already
  waiting, wake it to plan again: it waits on `Shared::ticker`, a condvar of the
  collection lock, and goes on waiting only while `ticker_rev`, which `start_ticker`
  counts up, is the count it planned with, so a timeline started while it waits for a
  later cue is not held back. It holds the engine at most `TICKER_HOLD` (250 ms) a
  wait, so a dropped engine is not kept for a far cue. So do `clock.hold`,
  `clock.step` and `clock.release` (ADR-0172): the ticker waits in real time, so on a
  held clock a cue a step passed fires in that step's call, before the next snapshot.
- **A cue** runs through `State::action`, as the call would (with no audit or activity
  entry of its own, and nothing logged), credited to the client and request that
  started the timeline, with `cue_at` set to its exact time:
  `action_now` gives that time to `scene.switch`, `item.show`/`hide`/`toggle`,
  `item.trigger_motion` and `source.restart`, so the transition, appear effect, fire or
  file it starts begins at the cue's time, however late the tick. Its result is
  `timeline.cue_fired`'s `error`.
- **Seek:** `timeline.seek` validates `at_ms` (within a `once` timeline's length, before
  a loop's jump back), starts the clock `at_ms` earlier, and runs at once the state cues
  before `at_ms` that `Timeline::seek` keeps.
- **Removal:** after every batch, undo or redo, `changed` stops each timeline the
  collection no longer holds (`reconcile_timelines`), with `timeline.changed` `removed`.
- **Lanes** ([ADR-0184](../../docs/adr/0184-sequences-lanes-and-triggers.md)): when a
  timeline plays or is sought, `ChannelDriver::lanes_start` gives each of its lanes that
  is on its channel, from the channel's value then (a seek keeps the value this
  timeline's lane already started from, so scrubbing never jumps); each `jstream-values` tick moves
  every playing timeline's lanes to its position on the animation clock (`lanes_at`)
  before the channels tick, and an end sets each lane's last point. The values thread
  ticks every 16.7 ms while a lane drives a channel, and while a channel's value or a
  binding's setting is still moving ([ADR-0190](../../docs/adr/0190-moving-values-tick-at-frame-pace.md)). See *Channels* in
  [Contents: motion](#contents-motion).
- **Triggers and waits** (`sequences.rs`): `Sequences` keeps the timelines waiting on a
  `delay_ms`, which the values tick plays when due, credited to the engine, and the
  state of each `starts` and `stops` trigger. After the channels and value bindings each
  tick, `check` compares the program scene, the keyframe each scene is drawn through (a
  placement's, or a keyframe scene on program), each channel's value and switch, and the
  timeline events `timeline_play` and `send_timeline_step` noted (`starts`, `ends`,
  `loops`), and plays (at once, or after the trigger's delay) or stops each timeline
  whose trigger fired. The first check after the engine starts or a collection opens
  (`restart`) only looks, and a channel trigger's first check notes which side of its
  level the channel is on, so a rise fires only from a side a check saw. A channel trigger crosses back only past a 0.02 dead band and
  fires at most once every 50 ms; an edge that limit holds back fires once it is over,
  if the channel is still on that side. The values thread runs while any timeline has a
  trigger or a wait. `src/tests/sequences.rs` checks a lane gliding down from where its
  channel was, never rising and passing through several values, and holding its end,
  driven by the sequence (on a fake media clock stepped 50 ms at a time, so a slow
  runner still samples the glide's middle, #1749); a channel rising (from a value a tick saw) playing a timeline
  after its delay, listed in `waiting` meanwhile, falling
  stopping it, and a stop cancelling a delayed play; and a seek to 0 returning a lane to
  the value it started from.
- **`source.restart`** calls `LiveSources::restart` at `action_now` (the cue's time
  while a cue runs, otherwise the clock's now), which restarts the source's running
  instance (`Source::restart`): a `browser` page reloads, a `media` file seeks to 0 and
  an effect pack's stand-in starts its program again. A `timer`
  (`Source::counts_from_zero`) is started again by moving its time zero instead
  (`Entry::rezero`, [ADR-0214](../../docs/adr/0214-a-timer-restarts-when-shown.md)). A
  source with no running instance has nothing to restart.
- **`source.seek`** (since 0.177; not a cue, so `action_now` is the clock's now) is
  `not_found` for a source the collection doesn't hold, and otherwise calls
  `LiveSources::seek`, which plays the running instance on from the point (`Source::seek`: a `media` file
  restarts its timeline there; a kind with nothing to seek restarts; a `timer`'s time
  zero moves to `at_ms` before now, so it counts on from there) and marks it
  sought. A sought source isn't started again by the next plan that shows it
  (`Source::show`), nor cued at its start meanwhile, so a switch to its scene and the
  seek may come in either order. Its length, when it has one (`Source::duration`), is
  reported beside its size (`source.sizes`' `duration_ms`, `Engine::sync_sizes`).

<a id="shows"></a>
## Shows
<!-- @section
covers = ["crates/jstream-core/src/engine/shows.rs", "crates/jstream-core/src/tests/shows.rs"]
depends_on = ["crates/jstream-anim/README.md#purpose"]
-->

The engine runs one show at a time (ADR-0210) as studio state beside the program scene
(`engine/shows.rs`): `show.play` builds `jstream-anim`'s show `Plan` from the
collection's `ShowInfo` (overlay tracks flattened by start, a `timeline.play` cue as a
sequence clip as long as its sequence, every other cue an event) and starts a `Runner`
from the start or as a jump to a bookmark would land. The plan is built again on every
call and tick, and when an edit (`show.set`) changes it the runner re-plans onto it at
the same show time (`Runner::replan`), so a clip changed or removed under the play head
takes effect at once. The live ticker advances
it before the timelines (`show_tick`), as do `clock.step` and `clock.release`, so a
sequence clip's cues fire on time. A show call ends by ticking the show and the
timelines and waking the ticker (`show_settle`), so after a jump it plans from the
landing, not the point it was waiting for. `show.play` at a bookmark lands as a jump
there would, with its arrive transition; `show.play` with no bookmark of the show the
runner holds by hand (`show.pause`, `Runner::pause`) plays it on from where it holds
instead of from the start. `show.pause` holds a playing show's play head where it is,
stops the sequences it started and keeps program as it is; `show.continue` plays on
from there too. Program, its media included, runs on through the pause (ADR-0210). Each
`Effect` runs as of its own time (`cue_at`) as the call a key or pad would make:
`scene.switch` with the clip's preset; for a keyframe marker, a `scene.switch` of program
to that keyframe scene (or back to its family's own scene for none), with the marker's
preset, when the keyframe is of the scene on program (a placed keyframe,
`scene.set_keyframe`, only changes how other scenes draw a scene, never program
itself), else `scene.set_keyframe` on the program scene;
`timeline.play` or `timeline.seek` and `timeline.stop`, or the cue's own action (a
`show.*` action in a cue is skipped, so a cue can't re-enter the runner). A clip whose
scene draws a `media` file is timed: a jump into it, or within it, seeks every such file
the scene's family draws to that spot (`source.seek`'s `LiveSources::seek`, as of the
effect's time), and so does an overlay put up partway through its clip (ADR-0210
decision 9). After each tick the scene of the program clip after the one under the play
head is the upcoming scene (`State::set_upcoming`, see *Program scene*), or at a loop's
last clip, unless the runner is leaving it (`Runner::leaving`), the clip at the loop's
start, which the wrap runs to; so its file is
held at its first frame and the cut to it starts nothing; it clears when the show
stops. `show.continue` is ignored while a scene
switch's transition plays. A `scene.switch` that the show didn't make takes the
running show off script. `show.stop`, deleting the show and opening a collection stop
it, taking its overlays down and stopping its sequences (a deleted show by the plan it
ran, `Run::plan`). A show that starts on the scene already on program restarts every `timer` source
that scene draws (`source.restart`), as the cut to it would have.
`studio.get`'s `show` reports it, and `show.changed` says what it did. `show.play` with
`rehearse` runs the show on preview instead (ADR-0210 decision 13, `rehearse` in the
report): its program clips, and keyframe markers of the scene on preview, go to preview
as `studio.set_preview` would, its pauses, jumps, loops and end report as usual, and
nothing else runs, so program, the overlays, the sequences, the cues, the channels and
the mixer are left alone; it names no upcoming scene, restarts no timer, and a hand
switch of program doesn't take it off script.

An overlay clip, and `overlay.show`, `overlay.hide` and `overlay.toggle` with or without
a show running, put a scene over program through the internal show scene
([Program scene](#program-scene)): the first time a scene is an overlay, the engine
makes the show scene if the collection has none ("Show overlays"), a `scene` source of
the overlay scene unless one exists ("Overlay: <name>"), and a hidden item of it in the
show scene, as one engine change that is no client's undo step, and saves the
collection (if the show scene can't be marked, the change is still logged and announced,
and no item is returned). Showing or hiding it then goes through `State::set_show_scene_item_shown`,
so it fades over program on its own, apart from any scene switch: a clip's
`fade_in_ms` or `fade_out_ms` is a plain fade of that length, and 0 uses the item's own
show or hide transition. `studio.get`'s `overlays` lists the scenes shown over program.
A batch can't delete the show scene (`not_found`, as for a scene it can't see). The
overlay scene sources are still listed with the collection's sources, and an overlay's
place among the others follows the order the items were made, not later track order.
An audio clip (`engine/show_audio.rs`, ADR-0210 decision 3) brings its source up for its
span. A source whose audio follows `when_shown` (a webcam's microphone, a nested scene)
or that is a `media` file gets an item of the show scene at opacity 0 ("show-audio-<n>",
made as an overlay's is), shown while a clip of it is up: the show scene is drawn over
program, so the source is shown on the Program mix and heard, and the plan reaches it, so
a file plays from its start as it comes up. A clip brought up part way in, or again
across a jump or a loop wrap, seeks it to its place (`LiveSources::seek`). An `always`
source gets no item. While a show runs, every source on its audio tracks is the show's:
its fader follows the clip up (`AudioClip::gain_db_at`: up to the clip's level over its
fade in, down over its fade out, linear in amplitude), sits at −100 dB while no clip of
it is up, and falls over about 0.3 s when a jump, a wrap or a stop cuts a clip off, then
the item hides. The levels are live values the collection is drawn and heard with
(`refresh_shown`), under a live drag's and the value bindings', so the collection's own
fader is never written; the live ticker moves them a frame at a time while a fade runs,
and wakes at the next fade out. A source whose fader is set while the show drives it is
left to that until its next clip comes up. When the show stops, its faders go back to
the collection's over the same short fade, once the clips it had up have faded. A clip
that ends while another clip of the same source (on another track) is up leaves it up. A rehearsal moves no fader.
`src/tests/shows.rs` checks playing through, pausing before a pausing bookmark's
point and continuing, a cue firing, a non-pausing bookmark playing through, the end,
going to bookmarks by ID and number, Back, early Continue, arming, a hand switch going
off script, stopping, deleting, refused calls, a sequence clip's cue firing within the
`clock.step` that starts it, a jump waking the live ticker in real time,
`show.pause` holding show time until `show.continue` or `show.play` plays on,
keyframe markers moving program to a keyframe scene and back, an edit of the running
show cutting program to the clip now under the play head, an overlay clip up for its
span and taken down when an edit removes it or the show is deleted, the overlay actions with no show, the
show scene refusing a delete and being heard, the next program clip named upcoming (the
loop's first at its last clip), a rehearsal on preview leaving program, its cues and off
script alone, a webcam's audio clip held at the floor before it, heard and rising,
level, falling and down again over its clip, a hand on its fader taking over until the
show stops, a jump fading a cut-off clip down over the short fade, the stopped show
handing a source at the floor back to its own fader over that fade, and a source kept up
by its clip on a second track when the first ends.
`src/tests/sources.rs` checks that a show's jump into a timed clip, and within it,
seeks its file (`a_show_jump_into_a_timed_clip_seeks_its_file`). `src/tests/timelines.rs` checks that a
timeline played while the ticker waits for a later cue fires on time.

<a id="privacy"></a>
## No privacy screen
<!-- @section
covers = ["crates/jstream-core/src/engine.rs"]
-->

JStream has no privacy screen
([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md) §4). The
deprecated `privacy.set` is refused with `unsupported` and audited as a refusal,
`privacy.get` always answers `on: false`, and the engine never emits `privacy.changed`.
The calls go in 1.0. What a microphone records is decided by the collection: a webcam's
paired microphone opens only while its audio is on and the source has at least one send
(see *Audio sources* below), so a webcam no bus hears never records. Audio inputs open
while the program stage runs, and the stage runs while an H.264 preview stream of the
program is open as well as while an output runs
([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §6), so a microphone
the collection hears is open while the app shows the program, as in OBS. A webcam or
capture card is open while the program stage runs and a mix or a warm scene shows it,
or while it runs and a `webcam` source keeps the device open (`keep_open`, on by
default, so the first show starts nothing; see *Preview streams*): with the default,
its light is on from the moment the app shows the program of a collection that holds
it, and a source with `keep_open` off leaves it off until it is shown. Holding the
video open never opens its paired microphone, which follows the sends above. A phone
camera's microphone (ADR-0283) is the phone's, not the host's: the phone's page opens
it while the person has the camera started there, unless the source's `microphone`
setting is off, and the phone's browser shows that it records.

<a id="keyframe-tracks"></a>
## Keyframe tracks
<!-- @section
covers = ["crates/jstream-core/src/tests/keyframe_tracks.rs"]
depends_on = ["crates/jstream-protocol/README.md#keyframe-tracks", "docs/adr/0116-keyframe-tracks.md", "docs/adr/0118-placed-keyframes-on-the-graph.md"]
-->

The engine keeps the keyframe each placed scene is switched to
([ADR-0116](../../docs/adr/0116-keyframe-tracks.md),
[ADR-0118](../../docs/adr/0118-placed-keyframes-on-the-graph.md)) on the graph
(`Graph::place_keyframe`): no `rev`, never undone or saved, listed by `studio.get`'s
`keyframes`. A batch keeps the field.
- **Drawing:** planners read that graph. `refresh_shown` copies the collection only
  while a gesture has live source settings (`Graph::with_values`); the copy carries the
  switched keyframes because it clones the graph. A placed keyframe alone does not
  rebuild a copy on each batch. The snapshot planner (`Planner::nested`) draws a placed
  scene through the view `view_id(scene, keyframe)`, unless the placing scene's own
  keyframe overrides an item in its tree, which keeps drawing it. Audio activity
  (`reachable`) follows the same view, so a child the keyframe hides is silent:
  `route_audio` and the meters read the graph the planners draw (the collection graph,
  or the settings copy while one is open).
- **A switch** (`set_keyframe`) checks the scene, keyframe and preset, and does nothing
  when the scene already shows that keyframe. When program draws the scene
  (`State::draws`) and isn't the scene itself or one of its keyframe scenes
  (`State::family_of`), where it draws as itself, and the preset (the default one when
  none is named) is a `move` or `fade`, it takes what is on screen (`screen_now`),
  switches, and runs the transition from that screen to program as now drawn, as
  `item.show` does; `preset_run` builds it. It then redraws and sends
  `scene.keyframe_changed`.
- **Removal:** after every batch, undo or redo, `changed` releases each switch whose
  scene or keyframe scene the collection no longer holds (`reconcile_keyframes`), with
  `scene.keyframe_changed` and no `keyframe_id`.

<a id="snapshots"></a>
## Snapshots
<!-- @section
covers = ["crates/jstream-core/src/snapshot.rs", "crates/jstream-core/src/snapshot/probes.rs", "crates/jstream-core/src/snapshot/frame.rs", "crates/jstream-core/src/chain.rs", "crates/jstream-core/src/warp_aim.rs", "crates/jstream-core/src/model_uploads.rs", "crates/jstream-core/src/effect_packs.rs", "crates/jstream-core/src/pack_store.rs", "crates/jstream-core/src/pack_source.rs", "crates/jstream-core/src/filter_assets.rs", "crates/jstream-core/src/live.rs", "crates/jstream-core/src/audio_sources.rs", "crates/jstream-core/src/forget.rs", "crates/jstream-core/src/kinds.rs"]
depends_on = ["crates/jstream-protocol/README.md#filters", "crates/jstream-protocol/README.md#geometry", "docs/adr/0264-the-shared-3d-pass-is-multisampled.md", "docs/adr/0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md"]
-->

`video.snapshot` returns the program mix as a PNG
([jstream-protocol › Design](../jstream-protocol/README.md#design)): the program
scene, read under the collection lock when the shot is copied, so a snapshot after a
`scene.switch` shows the new scene, or the transition onto it at the snapshot's time. An empty collection is an opaque black canvas.

The canvas is the collection's (`State::canvas`, default 1920×1080, changed by
`canvas.set_size`), copied into the shot with the items, so every scene of a snapshot,
nested ones included, is composited at that size; the PNG is that canvas scaled to fit
1280. Each item is drawn in its stored placement form
([ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md)): a geometry by the
shared formula, a legacy transform evaluated against the frame's size.
Hidden items are skipped (but a show scene item still fading out, *The show scene*). A source with no stored frame is skipped, not drawn as a
placeholder. Each item is drawn at its `opacity`, multiplied into its premultiplied
colour in linear light, so a nested scene's layer fades as one image; during a
transition each track's sampled opacity runs between its items' own. Each item is
drawn with its blend mode ([ADR-0082](../../docs/adr/0082-blend-modes-drawn.md)), in
the collection's blending space, which each shot carries and sets on the compositor
before it draws ([ADR-0126](../../docs/adr/0126-one-set-of-blend-modes-and-a-blending-space.md)); a
transition's track takes its endpoint's, and a pair whose ends differ switches halfway.
A nested scene's items blend with its own layer, so a transition flattens a nested
scene into its items only when it and they are all `normal`.

**Priming.** When a collection is opened, when the engine gets its backends, and when
`studio.set_rendering` changes a switch (one turned on draws with pipelines no scene
needed before: a shadow map's, a screen-space reflection's), every
scene of it is planned alone, as a frame sheet of that scene plans it (reaching no
source), and queued to the snapshot thread (`SnapshotWorker::prime`), which draws each
once, at most 256 pixels on its longer side, with no captures and no readback, and
throws the picture away. A snapshot or a frame sheet queued behind scenes to prime is
drawn before them, so a preview waits for no more than the scene being primed. The draw makes the pipelines the scene draws with, and every
compositor on the engine's context shares them
([jstream-render › Scope](../jstream-render/README.md#purpose)), so the program stage
compiles no shader on its first frame of a scene it never showed: on Direct3D 12 a 3D
scene's shaders take seconds, which was a stall at the output's start or at the switch.
A scene with a camera also has what a 3D scene alone draws with made
(`Compositor::warm_3d`, after setting the samples its models draw with, so their
multisampled pipelines are made too, and whether its textures are compact, so the sky
bake's pipeline is the one it will use), whether or not anything in it draws yet. A primed draw has
images and filters of its own, dropped after it, so it leaves the snapshots' cache and
GPU memory as they were. It runs only with a GPU context to share (`SharedGpu::lends`,
and the snapshot thread skips the job when the context won't open, so nothing is drawn
on a software device of its own);
a scene that fails to draw is logged at `debug`. A rendering change reaches the program
stage only after the program scene was primed with it (see *Program scene*), so its
next frame finds that scene's new pipelines made; the other scenes are primed after. A program frame that waited for a pipeline
is logged at `info` ("a program frame stalled on pipeline compiles", with how many it
made and waited for, the time that took and the frame's, and the first 8 by label, each
made or waited for and how long it took), from
`jstream_render::pipeline_waits_on_this_thread` and
`jstream_render::take_pipeline_stalls_on_this_thread`, which is how a stall the priming
missed shows. A batch, undo or redo that makes a scene or gives one new items or
effects (`scene.create`, `scene.create_variant`, `item.add`, `item.set_effects`)
primes that scene once the call's lock is released (`State::take_primes`), unless it
is on program, whose stage draws it anyway, or warm, whose own prime draws it again
(`SnapshotWorker::prime_scene_then`, ADR-0288, see *Program scene*)
(`a_scene_given_new_items_is_primed_and_the_program_is_not`). A queued job's answer
(a `Then`) runs once the queue's lock is let go, so it may take the collection lock. Such a prime takes the place of
one of the same scene still queued, so a scene built up over many batches is drawn
about once (`a_scenes_newer_prime_replaces_the_one_waiting`). Without a context to
share they wait for the first call that has one. A source's settings or filters
changing (`source.set_settings`, or a `filter.*` edit on a source's chain) marks every
scene with an item of that source, and a filter edit on a scene's, item's or keyframe's
chain marks that scene (`State::prime_scenes_showing`,
`a_scene_whose_source_or_filters_change_is_primed`); the master's and an output's chains
mark none, as no scene draws them; as for a batch's new items, the program scene and a
warm one are left out. A settings patch (`source.set_settings`, `filter.set_settings`)
marks a scene at most once a second (`SETTINGS_PRIME_EVERY`), so a slider dragged, or a
control a source stores every few hundred milliseconds, draws it about once a second
rather than once a patch. A scene a patch skipped is marked once its second is up, on the
stats tick (`State::mark_settings_due`, `prime_settings_due`), so a drag's last value is
drawn ahead too, unless a mark meanwhile drew it
(`a_skipped_settings_patch_is_primed_when_its_second_is_up`); a filter added, removed,
turned on or off or moved always marks it. Not primed: a scene that only nests a scene showing
such a source, which is compiled where it is first drawn (its preview, while it is
edited); a source's filters while the source has no frame; and each
compositor's own uploads and bakes (a still's texture, a sky seed's cube maps, a model's
buffers), which the stage still makes when it first draws the scene, a model's on its
`jstream-models` thread unless a warm scene already keeps it uploaded (below).

**Nested scenes.** A `scene` source shows its scene composited at the canvas size,
then placed like any image. The shot is scheduled inside out: each nested scene is
one pass into its own layer (`Compositor::render_into`), which stays on the GPU as
premultiplied linear `Rgba16Float` (no sRGB round trip, no readback) and is kept for
the next frame while the program still nests it. Each pass clears to its scene's
background ([ADR-0089](../../docs/adr/0089-scene-options-and-nested-audio.md) §4; a
keyframe scene's is its parent's, and a group has none), so a nested scene without one is transparent where it
draws nothing and the scene under it shows through; the program scene's pass clears to
its background over opaque black (`Color::over_black`). While a transition runs, its
tracks are drawn over the two scenes' backgrounds mixed by the time since it started
(`Transitioning::background`). Both blend in the project's blending space, as the
composite does (ADR-0126). A scene placed more than once at the same depth is composited once.
Depth is bounded: the program scene is depth 0, and a scene source more than 8
levels below it draws nothing (logged at `debug`). A scene with a scene filter
(ADR-0065) is composited once per frame at depth 0 wherever it shows, so the count
restarts below it, and a scene a `scene_mask` reads restarts it at 1. It is one limit,
`snapshot::MAX_NESTING`, for the render thread and `video.snapshot` alike, and ARCH ›
Data model states it for clients. Width is not bounded: each distinct `(scene, depth)`
keeps its own FP16 layer, so a program with *k* distinct nested scene
sources holds *k* such textures. Each is the canvas's size, except a 2D scene's that
only items (other scenes', an item's effects box) and a transition's tracks place,
whether a mix or the chains draw it, and that no video chain or model reflection reads
as texels (`Shot::reads_texels`; a model's texture records what it needs as an item
does), which the program stage and
the preview hold at the size those items draw it, down to a sixteenth of the canvas each way
and up, placed at the canvas's size: its items are laid out on the canvas and scaled
onto the layer (`snapshot::drawn_small`, `layer_need`, `scale_items`;
[ADR-0249](../../docs/adr/0249-a-nested-scene-is-drawn-at-the-size-it-is-shown.md)).
A nested 2D scene with a `resolution` of its own has a layer of exactly that size wherever
it is drawn below the program, read as texels or not, placed at the canvas's size with
its items scaled onto it the same way, unless it draws a view depth, reflection,
surface buffer or shadow maps, or places a layer drawn in the canvas's pixels (a 3D
scene's are below); it is
never drawn straight into the scene that places it nor passed through as its one
picture (`Shot::resolutions`, `snapshot::pinned`;
[ADR-0298](../../docs/adr/0298-a-scene-can-be-drawn-with-pixels-of-its-own.md)). One with a
`size` of its own is pinned the same way, with that many pixels unless its resolution
says otherwise, and its layer stands for the box of that size centred on the canvas:
`layout_of` gives the box and its top-left, which `scale_items` moves the items by
before scaling them (`Shot::sizes`;
[ADR-0306](../../docs/adr/0306-a-scene-can-have-a-size-of-its-own.md)).
A nested 3D scene with either option, drawn this frame only nested (not the program, a
mix's scene, the show scene or a running transition's end), is seen on pixels of its own
(`Shot::seen`, `see_nested`, `OwnPixels`): its resolution or size, reshaped to its box's
shape with as many pixels when the resolution has another, which its pass (its composite
too, for its chain), view depth, sky, ground, floor mirror, surface buffer and its
models' own layers have (`Shot::seen_size`, `Shot::seen_canvas`; `see_nested` gives its
model items' boxes those pixels). Its items stay where they are in its space and are not
scaled; its camera is framed on its box by `Lens` in `moved_camera` (the field of view's
half-angle tangent times the box's height over the canvas's, the blur in its pixels),
and `unlensed` reports the scene's own camera
([ADR-0316](../../docs/adr/0316-a-nested-3d-scene-is-drawn-at-its-own-size.md)).
Such a scene that only shows one capture, or one picture over no background, covering
its canvas this frame (to a hundredth of a pixel, unturned or turned a half turn) has
no layer at all: its key holds that picture's image, placed at the canvas's size
(`passes_through`, `share_pass`, `ResourceCache::share`). A flipped or turned-over one
is placed mirrored by the items that show it (`fills_canvas`, `Chains::mirrored`,
`mirror_layer`), and is drawn into a layer while a transition, a box or a model shows it
([ADR-0255](../../docs/adr/0255-a-whole-picture-turned-over-or-flipped-has-no-layer-either.md)). The graph already rejects cycles at every
edit that adds nesting; if a copied shot had one, the scene source that closes it
draws nothing. A group that shares its 3D scene's space
([ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md)) is the exception:
it has no pass or layer, and its children are drawn in the scene's own pass, each placed
through the group item's pose (*Contents: live sources and snapshots*). Its nesting
counts toward the same limit, and a deeper one draws flat.

**The show scene.** The internal show scene (`State::show_scene`, set by
`Engine::set_show_scene`, see ARCH › Data model) is planned with the program mix when
it shows anything (`Shot::show`, its passes scheduled like a mix's), and drawn wherever
the program mix is (`Shot::show_of`): every output, with or without an output stage, and
the program monitor, but not a `scene` mix or a scene's own preview. The program root,
its scene's pass or a running transition's tracks, is drawn into the canvas-sized
`GpuKey::UnderShow` layer, which is placed over the canvas under the show scene's own
items; the scenes they nest are passes beside program's (one that program nests at the
same depth is drawn once), and its background is never drawn. Its items count as drawn
items like any pass's (`Shot::drawn_passes`): their `shown` clock, their motion's redraws,
their sources reached as program reaches them (so a `timer` on it counts on through a
program switch and starts again when the show scene shows it again, ADR-0214),
and the sizes their sources are decoded and captured at. A show scene with no item shown is not planned at all, so a frame without
overlays is drawn exactly as before, and one with overlays costs one more canvas-sized
composite. Its nesting counts from it, as a program scene's does. An item of it fading
on its own (`snapshot::plan_program` takes the studio's fades) carries its `ShowFade`
on its layer (`Layer::fading`), and one going is still planned until its fade ends;
the plan wakes at each fade's end. The render thread samples the fade over the pose
the layer has at rest (its live values, motion and groups applied, `faded`): a box
appears or disappears as a transition's unpaired item does (`Track::Appear` or
`Track::Disappear`, so `scale` and `slide` move it), and a legacy or model placement
only fades. Program's own transition never sees these fades, so an overlay's fade and a
program cut or fade run at once. A show scene drawn through a scene chain draws its
chain's output, which no item fade reaches.

**Sky backdrops.** A 3D scene whose first environment light has `backdrop` on
([ADR-0167](../../docs/adr/0167-a-sky-backdrop-for-3d-scenes.md)) has its sky drawn
before each of its colour passes, through the camera that pass's items are seen
through, into a canvas-sized `GpuKey::Sky` layer (`draw_sky`), which `under_sky` puts
under its items, flat and seen through no camera, only in the cache frame that drew it.
A sky drawn at full opacity (its item's opacity times its fade) gets a packed layer,
half the memory, where the device can draw one and the `compact_textures` switch is on,
and one under full opacity (or with the switch off) a plain layer, which keeps its alpha
and full precision
([ADR-0311](../../docs/adr/0311-3d-render-target-formats.md)).
The compositor leaves the layer as it is when it still holds the sky asked for (the same
values, a camera looking the same way), so a scene whose camera and sky hold still pays
for its sky once, not once a frame.
When the sky's layers are all that lies under a sharing scene's models (no other
camera-less item, a transparent background, no depth of field) and they are the scene
layer's size, `render_models` doesn't composite them: the shared pass draws them itself
after its opaque models' depth, where none covers a sample
(`Compositor::draw_shared_models_under_sky`, #1989), which saves compositing the sky
into the layer and copying it into a multisampled pass's samples. Without depth of
field, `render_models` hands the pass its cards too
(`Compositor::draw_shared_models_with_cards`, with or without that sky), which draws
them between its transparent primitives by distance, so a card behind glass is under it
([ADR-0303](../../docs/adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md)
decision 5); under depth of field they are composited after the blurred models as
before.
`Chains::skies` keeps one `SkyState` per scene family (`sky_family`, the parent of a
keyframe scene, so every view of a scene shows one sky, warp and arrival,
[ADR-0238](../../docs/adr/0238-a-scenes-views-share-one-sky.md)), and
`Chains::skies_drawn` the frames that drew each drawn scene's sky and leaving-sky
layers, which it places only in those frames. A sky state holds the warp it
streams at now, which moves toward the setting, as its item's motion modifiers drive
it (`sourced::environment`), at its ramp's pace (dropping while it
is above it, which zooms the deep sky back in), and how far its
stars have travelled, advanced once a frame by the warp's mean rate times the media
time since the last (a step back or of over a second jumps to the setting and moves
nothing; a step of no time, a held clock, keeps the warp as it is).
With its warp aimed ahead
([ADR-0187](../../docs/adr/0187-a-warp-can-travel-straight-ahead.md)) it also keeps the
rotation that lays the sky out around the scene's straight ahead, taken as a warp starts
and adjusted while at warp to hold the travel within its limit (`warp_aim.rs` holds the
rotations), and the sky
it cross-fades from for half a second after a warp starts, which `draw_sky_of` draws,
still, into a `GpuKey::SkyLeaving` layer that `sky_layers` puts under the `GpuKey::Sky`
one (`a_warp_aimed_ahead_cross_fades_the_backdrop_to_straight_ahead`).
With arrival pictures
([ADR-0188](../../docs/adr/0188-a-backdrop-arrives-at-pictures-pinned-in-its-sky.md)),
planning puts the frames of the visible items of the light's `sky_pictures` scene in the
shot (`Shot::sky_pictures`, by the light's source), one arrival each, or one of up to four
pictures for an item showing a nested scene
([ADR-0198](../../docs/adr/0198-an-arrival-can-be-a-planet-with-its-sun.md); `SkyPart`s: each with how much its item's
width scales `sky_picture_deg`, `picture_scale`, and its turn and tilt from the first,
which `part_direction` places), and the state keeps the arrival shown
and where it is pinned (`Arrival`): none while the deep sky is gone at warp
(`deep_shown`), and another, at random, picked once as it starts to show again with the
warp still, dropping or lower than the step before
([ADR-0224](../../docs/adr/0224-an-arrival-picture-fades-with-the-warp-it-follows.md),
so a warp that follows a channel down fades it in too;
`a_backdrop_arrives_at_another_picture_after_each_warp`,
`a_warp_followed_down_picks_its_arrival_as_the_sky_shows`); a warp aimed ahead keeps it
where it is seen, turned into the sky it lays out (`Arrival::relaid`), so it fades as the
warp builds. Going into warp it is gone by 0.05, as the stars start to move, and dropping
out it comes back with the deep sky (`picture_shown`, passed as each picture's opacity
over the deep sky's fade, `picture_opacity`;
[ADR-0239](../../docs/adr/0239-an-arrival-picture-goes-as-the-stars-start-to-move.md),
`an_arrival_picture_is_gone_as_the_stars_start_to_move`);
`draw_sky_of` passes its pictures to the backdrop, the upload loop takes the average
colour of the shown arrival's last picture once per version (`note_picture_mean`, kept in
`Chains::picture_means`, and kept while another mix or monitored scene draws without
it, so the program never asks a let-go still for its pixels again on every frame;
only past 32 kept does a draw drop those it doesn't show), and `light_scene` and a probe's capture
add a directional light from that picture in that colour (`arrival_light`,
`an_arrival_picture_shows_ahead_and_lights_the_scene`,
`an_arrival_of_a_planet_and_its_sun_lights_from_the_sun`; the arrival test's keyframe of
the scene keeps the one sky state and its arrival, which lights the view too).
Its stars, star brightness, nebula, galaxy band and colours are drawn as those
modifiers drive them too.
Its view depth, shadow maps and floor reflection leave it out. While a transition runs,
`draw_transition_skies` draws each end's sky through that end's camera, the shown
scene's fading in, and `fill_tracks` puts them under the tracks.

**Grounds.** A 3D scene whose first environment light has a `ground_plane`
([ADR-0308](../../docs/adr/0308-a-3d-scenes-environment-can-lay-a-ground.md)) has its
ground drawn each frame by `draw_ground`, right after its sky and through the same
camera, into a canvas-sized `GpuKey::Ground` layer that `sky_layers` puts over the sky
layers, so `under_sky` places it under every item. `draw_ground_of` lights it with
`light_scene`, which draws the scene's shadow maps first if no model has this frame, so
the models after it read the same maps, and hands the lights back to `Chains`; it passes
the environment light's sky, its item's opacity, the media time (which only water moves
by) and whether the light is a backdrop, which the ground hazes into. A ground whose
surface mirrors (water, studio, grid) with a `reflection` above 0
([ADR-0312](../../docs/adr/0312-a-glossy-ground-mirrors-the-scene.md)) first has its scene's
pass drawn mirrored in its plane by `draw_reflection`, the `floor_reflection` drawing, into
the scene's `GpuKey::Reflection` at the canvas size and with the frame's anti-aliasing,
and reads it; `Chains::ground_mirrors` records the frame
and plane, so a `floor_reflection` mirroring in the same plane that frame reuses it rather
than drawing it again (`a_glossy_ground_mirrors_the_items_above_it`). A scene whose chain
reads its view depth gets the ground there too
([ADR-0313](../../docs/adr/0313-the-ground-is-in-the-view-depth.md)): `draw_view_depth`,
through the scene's own camera and in a frame that drew the ground, ends with
`draw_ground_depth`, so fog, ambient occlusion and `floor_reflection` see it
(`depth_fog_sees_the_ground`); a camera's depth of field blurs the ground's layer itself,
in the compositor.
`Chains::grounds_drawn` holds the frame that last drew each scene's ground, which is
placed only in that frame. During a transition `draw_transition_skies` draws each end's
ground through its camera too: the one it leaves stays whole under one the shown scene
has too, and fades out otherwise
(`a_ground_draws_below_the_horizon_and_under_the_items`, `no_ground_draws_nothing_new`).

**The render snapshot.** `snapshot::plan` copies the program scene, the scene each
`scene` video mix shows, the scenes they reach, the frames they place and the passes
that draw them (`schedule`, made once here, once per root scene) into an immutable
`Shot`. The program scene is the one `scene.switch` put on program (*Program scene*),
or the transition running onto it, whose tracks the shot holds in place of the
program's pass. A `program` or `preview` mix draws the program's passes, or the
transition while one runs (no mix draws studio mode's preview scene yet), and
so does a mix the shot doesn't have, such as one deleted while an output still
renders it. The mixes' scenes are planned after the transition, so a scene a Move
inside a group left out of the shot (`Shot::keep_read`) is planned again in full, with
its chain and its items' boxes, for a mix that shows it (#961). The engine re-plans after every applied batch, undo and redo, a
`scene.switch` that moves program, a transition's end, every `set_source_frame`, a
collection file's load, a live source's build and a live source's next frame (see
*Live sources*), under the collection lock, and `RenderHub::publish` stores
it through `arc-swap` as the next render generation only when it draws something new
(the canvas, the scenes, their placements, the scene each mix shows, the frames'
versions or the transition differ). So a batch that changes nothing on program or any
mix, or a frame for a source no such scene shows, publishes nothing. Each stored frame
carries a version, so a cache re-uploads it only when it changed. `video.snapshot`
reads `rev`, the published snapshot, the live values and the media clock's time
together under the lock and hands them to the snapshot thread, which draws a running
transition at that time.

`snapshot::compose` draws one mix of a `Shot`, with the live values over it, for the
render, snapshot and preview threads through a `jstream-render` `ResourceCache` keyed
by `GpuKey`: a source's upload (or the import of a `browser` page's texture, see
*Live sources*), each capture's (an upload of a CPU frame, or an import of the
platform's texture, `ResourceCache::import_opaque`; a capture is opaque on both paths,
its alpha read as 255, #451, but for a `spout` source whose `alpha` is `straight` or
`premultiplied`, whose texture is imported with that alpha, ADR-0317; a premultiplied
one's capture starts with `CaptureOptions::premultiplied`, so its texture is the `Unorm`
format `import_premultiplied` takes), a nested scene's layer at its depth, and
the mix's scene at the canvas size. An unchanged frame is not uploaded again, and each
nested scene is redrawn into the layer it had (`render_into`), so a steady frame
allocates no texture. A source's frame that no video chain reads and no model stands on
(`Shot::drawn_only`), stored or taken from its frame slot, goes through `ResourceCache::upload_drawn`: the program stage's and
the preview's caches (`draw_uploads_small`) hold it at the size its items draw it, never
under what `Shot::scales` plans for it over every mix (so a mix that isn't due on a
tick, and only claims its layers, doesn't let it shrink), and its first upload at that
plan, so a 1080p still in a small box keeps a small texture (#1139). A capture's CPU frame is held the same way
(`ResourceCache::upload_frame_drawn`) when `Shot::capture_need` gives its planned need: how much its placements enlarge it
over every mix and every item whose effects draw it. It gives none, and the frame is uploaded whole, when a video chain reads
the capture or a model shows or reflects it. So a 1080p webcam shown as a small picture is converted straight into the
texels it is drawn with. The snapshot thread's cache draws every upload whole. A still image's frame (`Pixels::Still`, from a source whose
`Source::still` is `Some`) is uploaded through `upload_if_needed` and
`upload_drawn_if_needed`, which read its pixels only when the cache has to upload:
`still::ShownStill` holds them while a draw may need them, and the `jstream-stills`
thread lets go of them once the program stage's cache says it has what it needs, so a
shown still costs its texture and no decoded copy (#1139, ADR-0117 §2). That cache
keeps the still's upload while no mix draws it, for as long as the still is shown
(`ResourceCache::keep_while` on `ShownStill::alive`, which turns false when the source
is deleted or rebuilt), so a cut back to it draws it at once. A program-stage draw that
needs the pixels again (a larger placement, a program stage opened again) finds none, asks for them, and draws the texture it has (or nothing, with none, which it logs once
per shown still: #1562) until the thread has decoded the file again
(`jstream_sources::Still::frame`, logged at info). So that a cut to a warm scene never
draws its stills as nothing, the engine also publishes the still each warm scene's
source shows (`LiveSources::warm_stills`, the same frame a plan of the scene draws,
showing one no plan showed yet), and after each tick's draws the program stage uploads
whole each one its cache holds no texture of, at most two a tick, asking for the pixels
when they are gone, and keeps it as it keeps a drawn still's upload
(`snapshot::keep_warm_stills`, ADR-0212, #1737;
`a_warm_still_draws_on_the_first_program_frame_after_the_cut`). The show scene is never
warm: the stills its shown items draw are uploaded with the program's, and one an item
shows for the first time since the program stage opened can still come some frames
late, as on a scene that isn't warm; the
render thread only reads atomics and unparks the thread, never decodes, and never frees
the pixels, which the thread does once no draw reads them (R-RT-002, R-RT-003). The
decode takes the still's own decode lock, never the one `frame_if_held` takes, so a
plan never waits for it. The snapshot thread's and the preview streams' compositors read the pixels
themselves, decoding the file again when no one holds them (`ShownStill::read`). A file
that fails to decode again (or now has another size) is logged once and tried again
every 5 s; the still keeps drawing what its cache holds. On a render tick, a mix that isn't due claims its layers without
drawing (`snapshot::claim_layers`), so mixes at different rates keep theirs between
the ticks they draw on. Images no frame references are retired and freed after the GPU
has finished with them. The mix's scene is drawn at the canvas: straight to the output
when that is the canvas size (`video.snapshot`, and the program at the program stage's
size, which is the canvas the stage opened with), else into a layer that a last pass
fits inside the output, centred, with black bars where the aspect ratios differ, never
stretched ([ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md); the render
thread draws at each mix's encoder size). A transition replaces the program scene's
pass in every mix that shows the program: `compose` samples each track at the frame's
time and draws the sampled items over opaque black, bottom first, the nested scenes
they show composited first. Without a scene to draw, the primary display's capture is
scaled to fill the canvas, which is fitted the same way, or the output is black.
A 3D scene's camera may move on its own
([ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md)), and a 2D scene
with a `follow_pointer` effect draws through the framing camera so it can
([ADR-0120](../../docs/adr/0120-follow-pointer-is-a-filter.md)): its pass, and a
transition's ends, carry the family's `CameraMoves` (worked out once a plan for each
scene, and shared by every model and lit card drawn through its camera, #2054), which `compose` applies to the
camera as it draws (a follow camera's springs in that compositor's `Chains`, stepped
once per frame time, then the camera's motion, whose `midi` and `data` modifiers read
the shot's bindings, ADR-0176), with the zoom steps from the live
values. Such a shot changes with time, so it redraws each frame. Each compositor keeps
its own springs. The preview thread draws with the captures, so its follow camera
follows the pointer apart from the render thread, from rest. The snapshot thread now
draws with captures of its own (*Snapshots* below), so it gets the pointer too; its
springs are its compositor's own, stepped only as it draws, so `video.snapshot` and a
frame sheet can show a follow camera short of where the program's has moved, starting
from rest, aimed at the box's centre, on the first picture.

**Video chains** (`chain.rs`, [ADR-0026](../../docs/adr/0026-source-filter-chains.md),
roadmap V0). Planning copies each reached source's video chain into the `Shot`: its
input (the source's upload or its capture) and its enabled filters of a kind the
engine draws, in order: a `jstream-render` built-in, or an effect pack's kind whose
pack is loaded. A disabled filter, one of a kind it doesn't draw (a pack that isn't
loaded), or one a 3D rendering switch that is off names (`RenderFeatures::draws_filter`
on the plan's `FilterAssets::features`, ADR-0170 decision 1: `ambient_occlusion`,
`volumetric_fog`, `floor_reflection`), is bypassed, and a source with no filter left has
no chain. So with a switch off nothing that filter reads is drawn for it either: no view
depth, shadow maps or mirrored scene. The `Shot` keeps the switches too
(`Shot::features`): with `shadows` off no light is among a scene's shadowed lights, so no
shadow map is drawn and nothing receives one. Every
item that places a source with a chain shows the chain's output (`GpuKey::Filtered`)
instead of its input, in every mix and in a transition's tracks, at the size the chain
reports. A chain over a capture keeps that capture among the shot's captures. Each
compositor that draws shots (render, snapshot, preview) keeps a `Chains` (the preview
thread one per stream, with a cache of its own, `preview::StreamDraws`, so drawing one
stream never retires another's uploads, layers or filters, and a stream that draws
nothing for 10 s lets them go): one
`VideoFilter` per running filter, made when it first draws, updated in place when its
settings change and kept while the shot keeps it, so a stateful kind sees its frames
in order. `compose` runs every chain once per frame of the cache, after the uploads and
captures, however many mixes the tick draws (`ResourceCache::frame`). The render
thread first names every chain the tick's shots have (`snapshot::want_chains`), so the
first shot drawn keeps the chains only a later one has; a later shot of the frame (a
monitored scene, drawn after the mixes) runs just the chains, item boxes and passes no
earlier shot ran (`Chains::first_step`) and reads the rest's layers. Each filter goes into
a layer of the cache (`GpuKey::Chain`, the last into `GpuKey::Filtered`) through
`Compositor::apply_filter_into`, so a steady chain allocates no output texture, and
each multi-pass filter's `VideoFilter` keeps its scratch layers while the size holds,
and each filter's draws keep their uniform buffers (their bind groups are made per
draw).
`claim_layers` keeps those layers for a mix that isn't due. A filter no shot runs any
more is retired into the cache (`ResourceCache::retire_filter`) and dropped with the
images it reclaims, on that thread's collector. A chain whose filter fails (its layer
can't be made, or it fails to draw) draws nothing that frame, logged once per filter
until a frame it draws. Unlike a failed audio filter, which ADR-0026 bypasses, it
doesn't show its unfiltered input, so a failing key or mask reveals nothing it hides.

**Effect packs** (`effect_packs.rs`, [ADR-0035](../../docs/adr/0035-clap-plugins-out-of-process.md),
X1). `Engine::watch_effect_packs(root)` watches a folder of pack folders with
`jstream-effects`' `PackWatcher`: it loads them before it returns, then a
`jstream-effect-packs` thread polls every 500 ms while the engine lives. It is called
once; a second call is logged and ignored. A pack whose load panics (naga parsing or
validating untrusted WGSL) is one that failed to load: the watcher catches the panic
around that pack, so the other packs keep loading and hot-reloading. The load runs on
`jstream_effects::LOAD_THREAD`, which `HANDLED_PANIC_THREADS` lists, so the apps' crash
hook writes no report for it (#999), unless its load thread can't start: the load then
runs on the poll thread, still caught, and its panic writes a report. Each effect is a
`video_filter` kind, `<pack>/<effect>`, added to the graph's kinds, so `kind.list` and
`kind.describe` report it and a video chain, a scene's or an item's effects take it. A
poll that changes kinds applies them under the collection lock (`Graph::without_kinds`
for the ones gone, `with_kinds` for the added and changed ones), hands the effects to
the live sources' `FilterAssets`, which every plan reads, and re-plans. Every pack
update, a poll's, a blame's or an `effect.enable`'s, is installed with the packs' lock
still held (then the collection's; nothing takes them the other way round), so an
older update can't land after a newer one and undo it. An update that adds, changes or
removes a kind, or changes the quarantine, sends every client `kinds.changed`
(`effect_packs`, 0.107). A chain's filter
of a pack kind carries its `PackEffect`, so each compositor draws it through
`Effect::video_filter` like a built-in kind. A reload is a new `PackEffect`, so the
running filter is made again with the new WGSL and uniform layout; an effect that didn't
change keeps its filter. A pack that fails to load is logged and adds nothing; one that
fails a reload keeps its last good version. A filter of a kind no loaded pack has stays
in the collection and is bypassed, as before its pack loaded. The daemon watches
`--effects-dir` (default `effects` in the data folder, `paths::EFFECTS_DIR`) and the
desktop app the data folder's `effects`. When a load or reload describes a kind, every
filter of it, on any chain or keyframe override, and every shader source of it, is
upgraded to it (#1353, #1412, `Graph::upgrade_kinds`, ADR-0025 › Versioning a kind):
settings stored by an older version (the one the filter or source records, loaded
before its pack or kept while its pack was gone, else the one the engine described
before a reload) move through the effect's or shader source's renames (`Migration`,
`Effect::migrate`, `ShaderSource::migrate`), and a setting they lack takes its default.
Every other value stays, one the kind doesn't declare included, and settings of the
kind's own version aren't touched at all, so a `pack.write` that drops a setting and
puts it back loses nothing. Settings from a newer version than the pack's stay as they
are, and keep that version through a save. The upgrade is a revision of its own, sent as `state.changed` from the
client `engine` and saved, but no undo step: it is logged in the undo history, so a
client's earlier step on those settings fails with `undo_conflict` instead of writing
the old IDs back. A changed shader source's live source is synced, as after a batch.
A kind's new version is that revision even when no source or filter of it is in the
collection (sent as `state.changed` and saved like any other), so undoing a delete of
one from before it is an `undo_conflict` too (#1418).
A GPU device loss on the program stage (#349, [Runtime](#runtime),
[ADR-0087](../../docs/adr/0087-effect-quarantine-after-gpu-device-loss.md)) is blamed on the pack
kinds the frames before it drew (`Packs::blame`): each is quarantined, and a pack one
of whose effects is blamed a second time in a run is quarantined whole. A quarantined
kind stays in `kind.list`, marked `quarantined`, and is left out of the effects plans
read, so its filters are bypassed. The quarantine is kept in `quarantine.json` in the
packs folder (`QUARANTINE_FILE`; the watcher reads only sub-folders), not in the
collection, so it isn't undoable and survives restarts; editing the pack doesn't lift
it, and a file that can't be read quarantines nothing. It follows the shader too
([ADR-0097](../../docs/adr/0097-agents-write-effect-packs.md) decision 6): a blamed
kind's entry keeps the BLAKE3 digest of each WGSL module it drew (the prelude, header
and shader of an effect; each pass of a shader source), and any loaded kind that draws
one of them is quarantined, under whatever pack or kind ID. A kind quarantined in a file
from before that gains its digests when its pack loads. Only blamed kinds keep digests: the other
kinds of a pack quarantined whole after a second blame are held by its pack ID alone,
so a copy of that pack under another ID draws them (only the blamed one stays off). Only `effect.enable` lifts it,
for the kind and its pack and for every entry whose digests the kind draws, run before
the collection lock is taken. The engine then
sends `gpu.device_lost` with the cause, the blamed and quarantined kinds, and whether
it is recovering. A kind whose pass runs too long on the GPU (the guard in
[Runtime](#runtime)) is blamed and quarantined the same way, alone (`blame_slow`), and
the engine sends `gpu.effect_slow` with the kind, its time, the limit and the kinds
quarantined. A report of a kind already quarantined, drawn again before the quarantine
reached the render thread, is dropped: it is no second blame, so it can't take the
pack.

**Page API** (`LiveSources::feed_pages`, ADR-0102 decisions 4 to 7). After every plan
(where the engine also syncs source sizes), after `studio.set_preview`, after a
`values.set` that changed something, and after live settings redraw the collection, the
engine hands each running source whose page has the page API (`Source::page_api`) a
`PageView` of the collection as drawn: whether the program scene shows the source,
and whether the preview scene does (`activity::shown_sources`: the visible items, and
through every placed nested scene source to any depth, whatever its audio, a keyframe's
overrides applied as for audio), the two scenes' IDs and names, the shared values, and
each bus's post-fader levels (`AudioRouting::page_levels`, read without restarting the
held peak that `meters.tick` takes; empty while no mixer runs, and read only while a
page is granted). Attaching and detaching the mixer feed the pages too, so a page given
a bus reads `null` and then its levels. A source granted a MIDI input finds it in the
engine's `MidiInputs` as it opens, and reads it itself on each look
([ADR-0147](../../docs/adr/0147-midi-tempo-and-state-for-pages.md) §5); the engine's
`tempo.*` values reach pages as other shared values do, but only a page granted
`page_api_tempo` (ADR-0147 §2).
The source sends its page only what changed, so this costs nothing when no page is
granted and little when nothing changed, and at most one update per page frame (ADR-0102
decision 3): what changes within a frame is merged and held, and `page_view` returns
when it may go, which is every page frame while a page's bus has a reading. The
earliest of those is the sources' page wake, which the sources
thread wakes for as it does for the plan's own (`LiveSources::wake_at`), so a held
update goes out a frame later whether or not anything else changes. Each look at a
source (`look_timed`) hands it the plan's time too (`Source::page_clock`), from which a
granted page gets its clock anchors.

**Packs written over the protocol** (`pack_store.rs`, `Packs::write`, `delete`, `list`
and `read`, [ADR-0097](../../docs/adr/0097-agents-write-effect-packs.md)). The engine
runs `pack.write`, `pack.delete`, `pack.list` and `pack.read` under the packs' lock, as
`effect.enable`, so the watcher is held and they run one at a time; without a packs
folder they fail with `unsupported`. A write checks the pack ID (a folder name on every
platform), its files (at most 64, the asset-path rules for each component, no
dot-component or trailing dot or space, `effect.toml`, `.wgsl` and `.glsl` (a shader
source's Shadertoy passes, protocol 0.221,
[ADR-0301](../../docs/adr/0301-shader-sources-take-shadertoy-glsl-passes.md)) files as text and
`.png`, `.jpg` and `.jpeg` images as base64 of at most 2 MiB, decoded strictly by
`snapshot::decode_base64`; no path is both a file and a folder) and their size as sent
(3 MiB, else `too_large`, before any is decoded). It puts back a `.trash/<pack>` an
earlier failed undo left with no `<pack>`, refuses a pack ID another folder's manifest
names and a folder `<pack>` whose manifest doesn't name it (folder names compared
without case on Windows and macOS), and clears any leftover `.staging/<pack>` and
`.trash/<pack>`. It then writes the files into `.staging/<pack>` and loads them there
(`jstream_effects::load_pack`, so a panic is caught), with the staging folder taken out
of an error's paths, and refuses a manifest that names another ID. Only a pack that
loads is swapped in: the old folder renamed to `.trash/<pack>`, the staged one into its
place, the old one removed, each rename retried for up to a second; a second rename
that still fails is undone, and when the undo fails too the answer says the pack is off
air until the next start. The engine then marks the folder stale
(`PackWatcher::mark_stale`, as new files may keep the old sizes and times) and polls at
once, so its kinds change before the answer, which is the pack as `pack.list` shows
it. `pack.list` also gives each pack folder's latest load error (`PackWatcher::error`,
its paths relative to the packs folder; protocol 0.205), and lists a folder whose
`effect.toml` can't be read for its ID by its folder name, so a pack that fails to
load is never only a log line. A delete first removes a `.trash/<pack>` a rewrite left (its old version, when removing
it failed), so the next start can't take it for a stopped swap and bring the deleted pack
back, then moves each folder whose manifest names the pack to `.deleted/<pack>` and
removes it. `Packs::new` first recovers a stopped swap (`pack_store::recover`): a
`.trash/<pack>` with no `<pack>` is renamed back, one beside its `<pack>` removed, and
`.staging` and `.deleted` emptied. The last writer's client name of each pack ID is kept
in `.writers.json` in the packs folder (none for a client that gave no name), and the
activity log and audit log record every write and delete (`Wrote effect pack “tint” (2
files)`).
**Shader sources** (`pack_source.rs`, `chain.rs`,
[ADR-0093](../../docs/adr/0093-shader-sources-from-effect-packs.md), X2). A pack's
`[[source]]` table is a `source` kind, `<pack>/<source>`, loaded, described, quarantined
and forgotten with its pack like its effects (`PackSource`, `Update::sources`), so
`kind.list` reports it and `source.create` takes it. A source of such a kind runs a
`StandIn` among the live sources: a transparent texel placed at its `width` by
`height`, which is the size `source.size_changed` reports. Only those two settings
build a new stand-in, and it is never drawn at a density. Its picture is the kind's
program, which `Chain::of` puts first in the source's chain, made with the source's
settings, so the others are live. The scenes its `scene` parameters name fill the
program's input slots: they are scheduled before the chain like a `scene_mask`'s, and
each layer is handed in once it is remade, the old one retired into the cache
(`ResourceCache::retire_image`), so the program keeps its feedback. When the program
mix shows the source again, or `source.restart` names it, its stand-in makes a new frame,
and a new frame restarts the program (`time` and frame count from 0, feedback cleared). While its pack isn't loaded,
or the kind is quarantined, no program runs and the source draws nothing at its size.
The collection file loads before the packs, so a shader source loads with its kind
missing: it is kept as the file has it, with its recorded kind version, and follows the
kind's renames once the pack loads (#1412, above).
A shader source that hears audio (`audio = true`) hears the scope its `audio` and
`audio_source` settings name, as a `spectrum` does: the live sources find it on each
sync (`FilterAssets::heard`), the source it names is fed like a scope source's
(`audio::retain_scopes`), and each frame the chain runs, the program's `AudioMeter`
(made with the program, or when it starts to hear, never while a steady frame draws)
measures it and hands the levels, bands and waveform to the
program (`VideoFilter::set_audio`). A shader source that reads the DAW data image
(`daw = true`, [ADR-0304](../../docs/adr/0304-shaders-read-the-song-and-a-daws-data.md),
`daw.rs`) gets a `DawFeed` with its plan: a watch on each of the 32 Mods (the `params`
key's `values`, any sender, shared by every program that reads them) and the bindable
inputs' MIDI state. Its `DawReader` (made with the program, or when its feed changes)
reads them each frame the chain runs, with atomic loads and the note log read into a
list made with room for all of it, and hands a `ProgramDaw` to the program
(`VideoFilter::set_daw`). Items' `audio` motion modifiers hear their scopes
the same way, through the same sync (*Audio-reactive motion* in [Purpose](#purpose)).
Items' `data` motion modifiers read the engine's `LiveData`, which the live sources'
`FilterAssets` carry to every plan (`FilterAssets::data`, handed over once as the
engine starts), so a snapshot records a watch on the field each one names
(*Data-driven motion* in [Contents: motion](#contents-motion)). A `channel` modifier
and an `amount` read a channel's `ChannelCell` from the same `LiveData`, so the snapshot
draws the levels the channels hold as it starts.
Each filter's layer key is made when the chain's shape changes, so a steady frame
builds none. A shot with a chain counts as
changing with time (`Shot::changes_with_time`), so the preview redraws it like a
running transition. `video.snapshot` runs the chains on its own compositor, so a
stateful kind (a video delay) starts empty there. The built-in video filter kinds are
in `kind.list` and `filter.add` takes them on a video chain.

A scene's video chain ([ADR-0065](../../docs/adr/0065-scene-chains-and-item-effects.md),
a keyframe scene's being its parent's) runs the same way, keyed by its owner
(`ChainOwner`), over the scene's composite: when a filter of it runs, the chain phase
draws the scene once per frame into `GpuKey::Composite`, at depth 0 as the program
scene is, and runs the chain into `GpuKey::Filtered`. Every place
that shows the scene shows that output: a `scene` source's item, a `scene_mask` that
reads it, and the program or a video mix, which places it over the canvas. So it runs
once per frame however many mixes and places show it, and a disabled or empty chain
leaves the scene composited as before.

A 3D scene whose chain holds a filter that reads depth (`Chain::reads_depth`, the render
crate's `video_filter_reads_depth`: `depth_fog`, `ambient_occlusion`, `volumetric_fog`,
`floor_reflection`, `depth_bloom` and the screen-space reflections the engine adds, below)
also gets its view depth
([ADR-0143](../../docs/adr/0143-scene-lights-and-depth-aware-scene-filters.md) decision 4):
planning gives its composite's pass a `GpuKey::ViewDepth` depth layer
(`ResourceCache::depth_layer`: one channel, as every view depth, model depth and shadow
map the engine keeps is), and right after the
composite draws, `draw_view_depth` draws the cards' depth as that pass placed them, with
each model it shows at least half opaque, whether the pass places
the model's layer (`GpuKey::ItemBox`) or its effects' output (`GpuKey::Filtered`). On
the program stage and the preview a model's layer and its depth hold only the part of the
canvas its box is in, a step of 64, 96, 128 and so on each way, unless filters run over
it, it draws a surface, its camera has depth of field or its box can't be told
(`model_window`, `GpuModel::seen_box`,
[ADR-0251](../../docs/adr/0251-a-models-layer-holds-only-its-part-of-the-canvas.md)).
`claim_layers`, which runs after the models are drawn, keeps such a layer and its depth
at the size they have. Claimed at the box's size, they would be replaced by blank layers
of the whole canvas and the model would not show
(`a_small_model_draws_live_as_a_snapshot_does_from_every_side`). A model whose draw
fails or is skipped in a frame leaves no window on its layer or depth
(`a_model_that_fails_keeps_no_window_on_its_layer`).
A scene with two or more models that can share one depth draws those into the scene
instead of into those layers
([ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md)); a model alone keeps
its window, unless its layer would hold the whole canvas anyway: it writes the scene's
surface buffer, or the camera has depth of field. Then it shares the pass too
(`SceneModels::shares`, `a_lone_model_shares_under_depth_of_field`,
[ADR-0290](../../docs/adr/0290-a-lone-model-shares-where-its-own-layer-would-fill-the-canvas.md)). That draw stays in linear light even when the canvas blends in sRGB. An sRGB
pass decodes its target when it finishes, and decoding the models' linear texels would
darken the scene under a bloom
(`a_depth_bloom_does_not_darken_a_rectangle_over_shared_models`). A faded or additive
model in that draw writes no depth, and a model whose blend reads the picture under it
keeps its layer. A camera with depth of field doesn't stop the models sharing: the pass
draws them apart from the sky, blurs them once, and `render_models` places that blurred
layer flat over the scene layer before the cards
([ADR-0287](../../docs/adr/0287-depth-of-field-blurs-a-scenes-shared-models-once.md),
`depth_of_field_blurs_shared_models_once`). Program's own layer is used for that draw only when its scene shares. A model that shares does not carry `Item::depth`, so the view depth is not a
copy of its private depth image. When the view depth is the canvas's size (one of another size has every model drawn into it instead), `Compositor::blend_scene_depth` max-blends the scene
depth into it, which holds the opaque and masked primitives of every fully
drawn model that shared, so `draw_view_depth` does not draw those again: such a model
with no blended material is skipped, and one with some has only those drawn
(`draw_model_blended_depth`), as its own layer's view depth holds them at half alpha or
more, so fog and the other filters see such a fragment
([ADR-0279](../../docs/adr/0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md)). A faded or additive model wrote no scene depth, so `draw_model_depth` still draws
it whole at half opacity or more
(`a_shared_models_view_depth_is_not_drawn_again`). The models a view depth, a shadow map or the mirror's depth draws are gathered and drawn in one `draw_models_depth` call, one pass and one submit for all of them (#1983); each carries a `DepthAlpha` by which depth it is (`DepthKind`): the scene's own keeps a blended fragment at half alpha or more (`Half`); a light's shadow map takes every casting model at any opacity and marks it `Hashed` with its item's opacity, which keeps a fragment by a hash of its alpha times that opacity, so glass and a faded model cast a partial shadow ([ADR-0303](../../docs/adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md) decision 4, [ADR-0315](../../docs/adr/0315-a-faded-model-casts-part-of-a-shadow-and-faint-glass-is-mirrored.md) decision 1, `a_faded_model_casts_a_partial_shadow`), and a caster's opacity is part of what the kept maps were drawn of (`Caster::Model`); the mirror's depth takes every model at any opacity and marks it `Seen`, which keeps every fragment that shows, so the floor finds faint glass and a faded model in the mirror ([ADR-0315](../../docs/adr/0315-a-faded-model-casts-part-of-a-shadow-and-faint-glass-is-mirrored.md) decision 2, `a_floor_mirrors_glass_and_a_faded_model`); a rigged model already gathered that another item shows in another pose has what was gathered drawn first, since a batch draws after every pose is written. Whether a scene shares is asked by
every model's draw, every layer's pose and the view depth, so the shot works out once
which models of each scene's pass can share (`SceneModels`, kept on the shot the first
time a frame asks, `a_shots_shared_models_are_planned_once_and_leave_the_governor_be`),
and each of those asks reads that one answer with the frame's camera. A model a running
transition's track draws through the track's camera keeps its own layer, so the pass
leaves it out, while it still counts towards the two that make the scene share
(`a_tracked_model_is_left_out_of_the_shared_pass_but_still_counts`). The private
layer and depth, which the item still names and nothing draws, are held at one texel
each (`stub_skipped_model`) rather than at the canvas's size, placed as the canvas with
any window they had dropped, and cleared to transparent once: the layer names an empty
box so a composite draws none of it. `claim_layers` keeps that size as it keeps a
windowed layer's, and the model's own draw makes both again at its size when it stops
sharing (`a_shared_model_holds_one_texel_of_layer_and_depth`). The pass runs whenever
the scene shares and any of those models has a pose this frame, even one alone: a model
beside one whose upload was refused is drawn by the pass, since its own layer was left
undrawn for it (`a_model_shows_beside_one_whose_upload_is_refused`). The box
step draws the shadow maps then, before a later chain replaces the pictures they read.
After the shared pass the composite names no content box, so a scene filter reads the
whole picture
(`a_scene_filter_ignores_an_additive_plumes_undrawn_depth`). A model that keeps a layer,
seen through its scene's camera, is drawn behind the scene's other models that write the
scene depth (`nearer_models`: a shared one at full opacity with the `normal` blend, one
with its own layer that occludes, `normal`, at half opacity or more), posed as the pass
places them, through `Compositor::draw_model_and_depth_behind`
([ADR-0291](../../docs/adr/0291-a-models-own-layer-is-drawn-behind-the-other-models.md));
one a track draws is not. It
carries its `GpuKey::ModelDepth` there
(`Item::depth`), and `Compositor::render_view_depth` writes that layer into the view depth
only at half opacity or more, so that model's
geometry, drawn once into its layer with its colour, isn't drawn a second time for the
scene's filters; a shadow map and a floor reflection, which see it through another
camera, draw it posed as its layer is (`depth_models`). `Chains::drew_depth`
keeps it with the camera's view and the scene's lights, as `scene_lights` gives them
([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md) decision 1: the lights
copied only when they change), and `run_one` hands it to the chain's
depth-aware filters for that run only; anywhere else (a 2D scene, a source, item or
output chain) they get none and pass their input through. A scene without such a filter
draws and allocates no depth. A layer remade at another size retires the old one into
the cache, as a scene a filter reads does
(`depth_fog_on_a_scene_fogs_cards_and_models_by_their_distance`; the camera and lights
reaching black volumetric fog, `volumetric_fog_on_a_scene_is_lit_by_its_lights`).
A chain that also reads the shadow maps (`Chain::reads_shadows`, the render crate's
`video_filter_reads_shadows`: `volumetric_fog`, ADR-0151 decision 6) marks its pass
(`Pass::reads_shadows`): after the view depth, the pass draws the scene's maps with
`draw_shadows` unless a receiving model drew them this run, and `drew_depth` hands them to
the fog in `ViewDepth::shadows`, made again only when a map, its light or its camera
changes (`volumetric_fog_gets_the_shadow_maps_of_its_scene`).
A chain with a `floor_reflection` (`Chain::reflection_floor`, its first one's floor,
ADR-0151 decision 4) gives its pass that floor (`Pass::reflection`): after the view
depth, `draw_reflection` draws the scene through the camera mirrored in the floor
(`mirrored_camera`: position and target mirrored, rolled so its down is the mirrored
down, `a_camera_mirrors_in_the_floor`) into a `GpuKey::Reflection` layer. The models that
share the scene pass are drawn through that camera in one shared pass into it
(`draw_mirrored_shared`, `Compositor::draw_shared_models`, in linear light, with their
items' opacity and blend,
[ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md) decision
10), placed as `pass_models` poses them whether or not they have a layer, and the cards
are composited over them tested against its depth (`Compositor::render_over`,
`a_floor_mirrors_shared_models_in_one_pass`); each other model it shows is drawn again
through that camera into its `GpuKey::ReflectedModel` in place of its layer. All are lit
as they are but unshadowed, and items without a camera are left out; then that
picture's view depth into the depth layer `GpuKey::ReflectionDepth` (`draw_view_depth` through the
mirrored camera). The shared models' depth is the one the mirrored shared pass left in the
scene depth, cut at the floor, folded in under the cards (`Compositor::blend_scene_depth`)
as the scene's own view depth folds it; only the models that don't share, and the blended
primitives of those that do, are drawn into it one by one. The pass is cut at the floor, since the mirrored
camera looks up at it from below and the floor would hide everything on it: each model
is drawn with `ModelDraw::floor`, so nothing of it at or below the plane is drawn or
written to the depth, and a card whose four corners (`ItemGeometry::corners_in_scene`)
are all within half a pixel of the floor or below it is left out. Each model that keeps
its layer costs a canvas-sized mirrored layer (about 16 MB at 1080p) while a reflection is
on; the sharing models cost none. `drew_depth` hands
both and the floor to the filter in `ViewDepth::reflection`
(`a_floor_reflection_gets_its_scene_mirrored_in_its_floor`,
`a_floor_card_reflects_what_stands_on_it`).
The filter's mirror, read blurred, has its models drawn with one sample and no
post-process anti-aliasing, as a probe's faces are, and the frame's settings are put back
after
([ADR-0310](../../docs/adr/0310-a-floor-mirror-is-drawn-single-sampled-and-only-when-the-floor-is-seen.md));
a glossy ground's, read sharp, keeps the frame's settings and the canvas size.
No mirror is drawn for a frame whose camera can't see the floor (`floor_region`: no
ray through a corner of the canvas, four pixels out, heads towards the plane), and the
filter then leaves the picture as it is. A filter's mirror has its shared pass drawn only
over the box around the floor's part of the canvas (the canvas cut by the horizon line,
widened by four pixels and the filter's reach, `Chain::reflection`'s blur and a texel),
turned about the principal point as the filter reads it (at `2 cx - x`) and taken in
the mirror's texels (`mirror_clip`, `Compositor::set_model_clip`,
[ADR-0314](../../docs/adr/0314-a-floor-mirror-is-drawn-only-over-the-floor.md)); the rest
of it stays cleared (`the_floor_is_seen_only_where_a_ray_reaches_it`). A ground's mirror,
which its relief moves, is drawn whole.
A blurred floor (`blur_px` 2 or more, `Chain::reflection`'s divisor) has its mirror, the
mirror's depth and each mirrored model layer drawn on a canvas half the size each way:
seen through a camera, a smaller canvas draws the same picture smaller, so the placed
items keep their scene pixels (`a_floor_reflection_gets_its_scene_mirrored_in_its_floor`,
`a_floor_card_reflects_what_stands_on_it`).

In a transition the scene is one picture
(ADR-0065 §6): one track over the canvas that pairs with nothing, so Fade crossfades
it, Move falls back to that, and a filtered nested scene is never flattened into its
items. A Move by item within a 3D scene's family is the exception
([ADR-0180](../../docs/adr/0180-a-move-within-a-3d-family-glides-through-its-chain.md)):
it plans each side's items one by one (`Planner::moves_within_3d_family`,
`Planner::end_of`), so the views glide, and the chain waits for it to end. When such a
Move moves only the camera (every track a still pair, or an item that can't glide going
and coming back the same, or one whose effects cover the canvas going and coming back
at all, no effect blend, no camera riding
a group: `Planner::moves_only_the_camera`,
[ADR-0226](../../docs/adr/0226-a-camera-only-move-keeps-its-scenes-chain.md)), no
transition is planned: the program scene is planned at rest, chain and all, and its
camera carries a `CameraGlide` (`PassCamera::glide`, set through `Planner::glide`) that
`moved_camera` draws in place of the committed camera until the Move ends, so the chain
runs through the glide (`a_camera_only_move_in_a_3d_family_keeps_its_chain`). Only the
scene the Move goes to glides, which a mix of it shares: a mix of another scene of the
family keeps that scene's camera
([ADR-0244](../../docs/adr/0244-a-camera-only-glide-moves-only-the-scene-it-goes-to.md),
`a_camera_only_glide_moves_only_the_scene_it_goes_to`). An item of the scene itself
that only appears or goes in such a Move, where the scene places it (an item shown or
hidden on a 3D scene), doesn't stop the glide
([ADR-0237](../../docs/adr/0237-an-item-shown-or-hidden-on-a-3d-scene-keeps-its-chain.md)):
`moves_only_the_camera` hands back its track's effect and timing as a `ShowFade`, set
through `Planner::appearing`, and `Planner::fading` samples it on the item's layer in
the program scene's own pass, as the show scene's items fade, so the chain runs while
it appears or goes (`an_item_shown_on_a_3d_keyframe_is_drawn_through_its_camera`). An
item's show or hide that starts from the program scene as drawn (`Running::in_place`)
lets its other items differ at their ends, and in their effects' settings, by the live
values that moved since the cue
(`items_hidden_one_after_another_on_a_3d_keyframe_keep_its_chain`), and an item that
can't glide go and come back as two halves that differ
(`items_shown_one_after_another_beside_an_item_that_cant_glide_keep_the_chain`). The
fades of the Move it cut short (`Running::carried`) go on in its own: one going the same
way keeps its course and one turned back picks up where it is (`ShowFade::after`), so a
card half gone neither jumps nor starts again
(`a_second_show_or_hide_carries_a_fade_on_from_where_it_is`). A switch to a view or a
keyframe placed carries them on too, and an item whose effects cover the canvas
(`Visual::covers_canvas`) swaps its halves at once in any Move within a family rather
than crossfading with itself, so it never shows what is behind it, even drawn track by
track ([ADR-0240](../../docs/adr/0240-no-cue-shows-through-an-item-that-covers-the-canvas.md),
`no_overlap_of_cues_shows_through_what_covers_the_canvas`). A 3D
scene's picture was drawn through its own camera, so its track is drawn flat, through
no camera (`Visual::is_whole_scene`, `Transitioning::whole`): a Fade into or out of a
filtered 3D scene shows it as it is
(`a_3d_scene_with_a_chain_fades_as_a_flat_picture`). A model's layer that a
track draws is drawn through that track's camera (`track_camera`), so a glide turns
it with the rest.

A `scene` source's own video chain (ADR-0065 §4) runs where it places its scene, after
the scene's own (#1018). Its chain (`ChainOwner::Placed`, shown as `SourceRef::Placed`)
is keyed by the source and the ID its scene is planned under there, so a keyframe that
draws a group through a view (ADR-0049 §3) gets a chain over that view, and the group's
parent one over the group. It reads the scene drawn as a `scene_mask`'s scene is, at
depth 1, or the scene's chain output when it has one, and its output is placed like any
source's frame, at the size the chain draws for the canvas. It runs once per frame for
each such ID, however many places show it, and an item's effects on it read that output.
In a transition the source shows one picture, never flattened into its scene's items,
and a switch that retargets the transition keeps the ID each side was planned under.

What a 3D scene looks like at one moment is worked out once a composition
(#1982, `snapshot/frame.rs`,
`Chains::frame`, cleared as `compose_metered` starts): a pass's moved camera
(`moved_camera`, by its planned camera, base camera, time and when it was first shown),
a layer's pose before its camera and the frame's drawn depth (`layer_pose`, by layer,
time, canvas size, and its image's extent for a 3D group's child only), a scene's lights
before a camera sees them (`scene_lights`; a billboard light still turns to face each
view), an environment light's sky without its picture (`environment_at`), and which
rigged models were posed on the GPU (`pose`), and how a driven item's modifiers change
its model's materials (`model_drives`, by the item's drives and the time; an item with
none skips the lookup). A model's live textures aren't kept: a later chain of the same
composition may draw their pictures again. The vectors each draw of a scene's models
gathers its drives, textures, probes and shared models into are kept on `Chains`
(`frame::Scratch`), emptied rather than let go, so a frame doesn't allocate them again.
The scene pass, its models, its view depth,
its shadow maps, its floor mirror, its surface buffer and its probe faces read them in
place of working them out again; each is worked out the first time it is asked for, so
what draws first still draws first (`a_floor_mirrors_shared_models_in_one_pass` checks
that at most four layer poses are worked out, fewer than are asked for). A model upload
replaced mid-composition forgets which models were posed, so the new upload is posed
again rather than drawn at rest.

An item's effects (ADR-0065 §5, in v1 under
[ADR-0068](../../docs/adr/0068-item-effects-in-v1.md)) run over its box, once per frame,
as the scene that draws the item draws it: a keyframe scene's items have chains of
their own, at their effective values, with the keyframe's own effects where it
overrides them (ADR-0088). The chain phase draws the item into
`GpuKey::ItemBox`, a layer the size of its planned box, in canvas pixels. The effects'
outset is the sum of what each draws past its input at its settings
(`jstream_render::video_filter_outset`: a drop shadow its offset plus its blur, a glow
or a bloom its radius, an outline outside its width, a border its outer stroke after
its gap, #1376), each rounded up to 16 px (`OUTSET_STEP`) and at most its kind's
`max_outset_px`; a pack effect that declares one takes it whole (render › Filters). The chain grows the layer by it where the first
effect that draws past its input runs (`Chain::pad_at`, that effect's
`VideoFilter::set_pad`), so the effects before it frame the box itself
([ADR-0125](../../docs/adr/0125-item-effects-layer-grows-where-it-is-needed.md),
[ADR-0136](../../docs/adr/0136-an-effects-outset-follows-its-settings.md)). While a Move blends an item's effects (ADR-0127), each effect's outset is
the larger of the two looks' (`widen`, `Chain::outset_also`), so the layer holds both,
and an item whose motion drives its effects' settings (ADR-0138, `driven.rs`) is padded
for the least and the most they reach (`Driven::extremes`), from its own settings and,
during a Move, from the look it leaves. A box
longer with its outset than 8192 pixels on a side is scaled down uniformly, leaving room
for its side and the pad each rounded up (`fit_scale`), and its layer is given the box's
size in canvas pixels as its extent, so its effects' pixel settings count in canvas
pixels as the pad does and reach as far across the canvas as on a smaller item
([ADR-0219](../../docs/adr/0219-a-big-items-effects-layer-is-placed-at-its-boxs-size.md), #1720,
`golden_a_big_items_shadow_reaches_as_far_as_a_small_items`). A pad grows the extent of
what its filter draws by as many extent pixels as its texels stand for
(`chain::placed_after`). The item is
drawn cropped and fitted, centred, flat and unrotated,
with its fit and flips, and its live values applied. Then the chain runs into
`GpuKey::Filtered`. The item's layer in its scene shows that output, stretched over the
item's box grown by the outset in proportion, and turned and projected as the box is,
before its opacity and blend. So a live resize draws the same layer, scaled, until
the plan is made again. An item whose `effects_space` is `canvas`
([ADR-0106](../../docs/adr/0106-item-effects-in-canvas-space.md)) has a canvas-sized
layer instead, with no outset, scaled down the same way: the item is drawn into it
where it is placed, turned, flipped and tilted as it is (a live resize redraws it
there), and the layer covers the canvas flat. Its transition visual never glides, and
within a family it swaps at once rather than crossfading with itself (ADR-0240).
An item that shows a 3D model ([ADR-0107](../../docs/adr/0107-3d-models.md) decision 6;
its source's frame carries the model, from `Source::model`, beside the transparent
stand-in) always has a canvas-sized layer, effects or not. The layer is drawn with
`Chains::model_percent` of the canvas's width and of its height in pixels, rounded up
(`Boxed::pixels`, [ADR-0197](../../docs/adr/0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md)):
100 everywhere but on the program stage's render thread while its GPU is short of time
(see [Runtime](#runtime)), which first, at full size, draws it with one sample a pixel
and hands its scene's view depth `Chains::economy` for the depth-aware filters
(ADR-0245). A smaller layer, its `GpuKey::ModelDepth` and its
`GpuKey::ModelSurface` layers are given the canvas as their extent, so the model is
placed on the canvas and the pass places the layer over it
(`golden_a_model_is_seen_through_the_scene_camera`); the scene's surface buffer merges
a smaller surface whatever its size (`a_metal_floor_reflects_a_card_on_screen`). The
chain phase draws the
model into it with `Compositor::draw_model`: posed by the item's geometry with its live
values and motion applied, seen through its scene's camera with the camera's live value,
motion and follow applied as the scene's pass resolves them, and lit as the source says.
A `scene`-lit model in a 3D scene is lit by its scene's lights
([ADR-0143](../../docs/adr/0143-scene-lights-and-depth-aware-scene-filters.md)): planning records, in
`Shot::lights`, each item of a scene that shows a `light` source (a frame with a
`ShownLight`, which `Frame::with_light` gives a light source's transparent pixel), in
stacking order, whether it copies the scene whole or plans it as a transition's end, so a
model stays lit through a switch (`a_scene_lit_model_stays_lit_through_a_transition`).
`scene_lights` takes each of them with its live values and
motion applied, at the centre of its box and shining out of its back
(`ItemGeometry::light_pose_seen` through the scene camera's view, so a billboard light
turns with its box to face the camera and shines away from it,
[ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md) decision 2), at its
intensity times its opacity, with its item's `source` modifiers changing its colour,
intensity, range, cone and softness that frame
([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md) decision 4,
`sourced.rs`, `Shot::sourced`). A model's item's `source` modifiers change its materials
as that item draws it (`ModelDraw::materials`,
`source_modifiers_drive_a_lights_and_a_models_settings`). The renderer lights the
model with the first 8 point, spot and directional ones and every ambient one; a scene
with more is logged once (`Chains::lights_warned`). A light placed without a box has no
position and is left out. In a 2D scene a `scene`-lit model is studio-lit
(`a_scene_lit_model_is_lit_by_the_lights_its_scene_places`).
An environment light ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
decision 9) isn't one of those lights: `scene_environment` takes the scene's first one,
in stacking order, as the model's sky (`ModelDraw::environment`), at its intensity
times its item's opacity and oriented by its item's turn, tilt and rotation
([ADR-0182](../../docs/adr/0182-a-sky-follows-its-items-tilt-and-roll.md)), after the
layout a warp aimed ahead keeps in its backdrop's `SkyState` (ADR-0187), and a second one is logged once
(`Chains::environments_warned`). Planning puts the frame of the source its `image`
names in the shot when it places the light (`look_sky`), so it is uploaded though no
item shows it, and the sky reads that upload; a source the pipeline captures isn't
drawn for a sky alone. A reflection's models take the same sky
(`an_environment_light_lights_a_scene_lit_model_with_its_sky`).
A model source's own video filters run over that layer, not over its transparent
stand-in ([ADR-0107](../../docs/adr/0107-3d-models.md) decision 6): `Planner::shown`
plans no chain for a source whose frame carries a model, and `boxed` plans one per item
that shows it (`ChainOwner::Shown`, by source, scene and item) over the item's layer,
which the item's effects then read in place of the layer. Its output is what the pass
places when the item has no effects (`boxed_key`, `key`), `GpuKey::boxed_item` names
the item behind any of the three images, and `ChainOrder::chain` draws the layer before
whichever chain reads it. A profile counts it toward the item's effects, as its box is
(`golden_a_models_source_filters_run_over_its_layer`).
A model's texture slots and `reflection` ([ADR-0107](../../docs/adr/0107-3d-models.md)
decision 5, [ADR-0250](../../docs/adr/0250-a-model-shows-a-live-texture-on-each-part-it-names.md))
name other sources, one picture a slot (`ModelMaps::textures`, in slot order). Planning resolves each where it places the model
(`look_maps`) as an item would show it, its frame, its video chain or, for a `scene`
source, its scene, into `Shot::maps` by the model's source, though no item shows it; a
capture it names joins the shot's captures. `schedule_chains` draws a model's layer
(`ChainStep::Box`) after the chains and scene passes those read, and after the models
without maps, which such a scene may show. `draw_model` and a floor reflection's models
take them through `model_maps`: a texture whose picture isn't there reads transparent,
and a reflection whose picture isn't there leaves the environment. The graph refuses a
map that reaches a scene showing the model as it refuses any reference cycle
(`golden_a_model_shows_another_sources_picture_as_its_texture`,
`a_models_texture_reaching_its_own_scene_is_a_cycle`).
A model in a scene with a camera also gets a depth layer (`GpuKey::ModelDepth`, decision 7):
`draw_model` draws the model's view depth into it with its layer
(`Compositor::draw_model_and_depth`, which reads it from the depth the layer's pass
tested, so the model's geometry is drawn once for both; with its surface too, when its
scene reads one, and a model drawn so is drawn through the scene's camera once a frame,
`Chains::scene_model_draws` counting it in tests, `a_metal_floor_reflects_a_card_on_screen`),
and `layer_item` hands it to the scene pass as the
model's `Item::depth` while the model is at least half opaque, so a card that stacks in
front of the model but sits behind it is hidden where the model is nearer
(`golden_a_card_behind_a_model_is_hidden_where_the_model_is_nearer`). A floor
reflection's and a shadow's items carry none.
A lit card ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md) decision
10): a box in a 3D scene whose `ItemGeometry::surface` is `lit` and which shows its
source's own frame, with its effects in its box, is boxed (`Boxed::lit`) even without a
chain. `draw_box` draws it flat into a `GpuKey::UnlitBox` layer, then `light_card`
shades that layer by the same lights, shadow maps and sky a `scene`-lit model takes
(`light_scene`, `shadow_maps`, `scene_sky`) through `Compositor::light_card`, and the
box is placed from the lit layer; with no lights and no environment it is the flat
picture (`a_lit_card_is_shaded_by_its_scenes_lights`). A canvas-space effect chain, a
group or a `scene` source isn't lit yet, and a hidden back also leaves the card out of
the shadow maps.
Shadows ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md) decision 3):
`scene_lights` also lists the spot and directional lights whose source has `shadows`,
by index with their softness (`Chains::shadowed`). The first `scene`-lit model of a run
that receives shadows (`ShownModel::receives_shadows`) in a scene with any draws that
scene's maps (`draw_shadows`): for each of the first 2 such lights, a
`GpuKey::ShadowMap` depth layer of 2048² holding the view depth of the scene's pass (found
among the chains', the program's and the mixes' passes, `scene_pass`) seen from the
light, its cards through `render_view_depth` and its models through `draw_view_depth`'s
model loop, leaving out a model whose source doesn't cast (`casts_shadows`) and a card
with the `additive` or `screen` blend, which only adds light (`casts_shadow`,
[ADR-0179](../../docs/adr/0179-cards-that-only-add-light-cast-no-shadow.md)). A spot
light looks from where it is along its aim, through its cone and a tenth more; a
directional light from far back along its aim, at the sphere around what the pass places
(`caster_bounds`, casting models included), through a 30° view that holds it, which stands
in for an orthographic view. When a scene's only shadowed light is directional, it takes
both maps ([ADR-0295](../../docs/adr/0295-a-lone-shadowed-sun-draws-a-sharper-map-near-the-camera.md)):
first a near map (`near_light_camera`), along its aim at the sphere around the pass
camera's view out to a quarter of the casters' radius (`NEAR_SHARE`), from the whole
map's own eye so both maps put a shadow in the same place, its middle turned to whole map
texels and its distance to quarters of its radius so a small camera move keeps it, and its softness widened to keep shadows' edges as wide in
the scene; then its map of the whole scene. It is left out where that sphere is over 0.6
of the casters' radius or misses them
(`a_camera_inside_a_large_scene_gets_a_much_sharper_near_map`,
`the_near_map_casts_from_the_whole_maps_eye`, `a_tiny_camera_move_keeps_the_near_map`,
`no_near_map_where_it_would_not_be_sharper`). Before drawing them it uploads every model the pass shows
(`ready_casting_models`), and a model is posed from its item (`layer_pose`) without
waiting for its layer, so a model drawn after the first, not yet drawn by this
compositor, or whose layer is its effects' output, casts in that frame too
(`the_first_frame_shadows_with_every_model`,
`the_first_frame_shadows_with_a_model_with_effects`). More than 2 such lights are logged once (`Chains::shadows_warned`). `Chains` keeps
the maps for that run (`shadows_of`), and every receiving model of the scene draws with
them. A map that can't be drawn leaves its light unshadowed that frame, logged at debug
(`a_card_shadows_a_scene_lit_wall`).
Reflection probes ([ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)
decisions 2 and 3, `snapshot/probes.rs`): planning notes each item that places a
`reflection_probe` source as it notes a light (`Shot::probes`), and the scenes whose
`reflections` option is on (`Shot::reflective`, a keyframe scene's its parent's). Once
the chains have run, so every item's layer holds this frame's picture, `draw_probes`
captures one due probe of those scenes at a time while the `reflection_probes` switch is
on, the one that has waited longest since it last tried (`Chains::probe_tries`: one
never tried first, and a try counts whether or not it drew), so a probe due every frame
starves no other (`a_probe_due_every_frame_starves_no_other`). A capture draws one face a
frame (`Chains::probe_run`, which goes on while its probe is due with the same box, face
size and refresh, and starts again otherwise), so a refresh costs a sixth of a capture
each frame for six frames rather than all of it in one; each face is the scene's pass drawn from the probe's box's centre (its item's centre in the
scene's space, `centre_of`) through six 90° cameras along ±x, ±y and ±z
(`face_cameras`), into square `GpuKey::ProbeFace` layers at the probe's `resolution`
capped by `max_probe_resolution` (`RenderFeatures::probe_face`). Every model it shows is
drawn again through each face camera, all of them in one shared pass into the face with one
depth (`Compositor::draw_shared_models`,
[ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md)), so a nearer
model hides a farther one, with its item's opacity and blend, lit by the scene's
lights as that face sees them and its environment, unshadowed, with one sample
(ADR-0242 decision 4), no post-process or temporal pass (ADR-0265, ADR-0266) and no probe, so a capture never reads itself. Each model is
placed as its layer would be whether or not the scene pass drew that layer
(`pass_models`): a model that shares the scene pass has none. The cards are then
composited over the models through the face camera, tested against that depth
(`Compositor::render_over`), keeping their lit layers, and sorted again for each face
(`probe_faces_draw_every_model_in_one_pass`). The faces are kept between the frames of a capture, and in the frame
that draws the sixth `Compositor::resample_probe` turns the six into the probe's
`GpuKey::ProbeMap`, which every frame keeps while the scene is drawn; until then surfaces
read its previous capture. A probe is due
when it has no capture, its box or face size changed, `refresh_frames` have passed
since its last, or, set to capture once, `SETTLE_FRAMES` (60) after its first, when
what it sees has loaded; `Chains::probes` keeps what each was captured with. A
`scene`-lit model whose source has `reflections` on, and a lit card, then reads the
smallest box holding its centre among the captured probes of its scene (`lookup`, as
`ModelDraw::probe` and `CardDraw::probe`, projected through the box it was captured
from), so a probe shows from the frame after its
first capture finishes (`a_mirror_inside_a_probe_reflects_what_is_behind_the_camera`). With the
switch or the scene's option off nothing captures or reads a probe, and a capture the
cache let go captures again. The warm scenes' estimate counts a probe's capture in a
warm scene whose `reflections` is on while the switch is (`probe_bytes`, its panorama and
faces in half-float RGBA at its capped face size,
`a_reflection_probe_counts_its_capture`).
Screen-space reflections (ADR-0170 decision 4): while the `screen_space_reflections`
switch is on, a 3D scene whose `reflections` is on starts its video chain with the
`screen_space_reflections` pass at `screen_space_steps` (`Chain::with_screen_reflections`,
before the scene's own filters, and the whole chain when it has none), so its composite
draws a view depth. Such a chain reads the scene's surface buffer too
(`Chain::reads_surface`, `Pass::surface`). When its models share the
scene pass (two or more, or one alone that reflects it, ADR-0290) and it draws one sample (`Compositor::shared_pass_samples`,
[ADR-0286](../../docs/adr/0286-a-multisampled-scene-pass-leaves-its-surface-buffer-to-a-batch.md)),
that pass writes the scene's three `GpuKey::Surface` layers as it shades
them (`Compositor::draw_shared_models_over_with_surface`,
[ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md) decision 9):
each opaque item that reflects the scene writes its surface where it is nearest, one that
doesn't writes none there, and the items it wrote are noted in `Chains::shared_surface`
for the frame. `draw_surface` then neither clears the buffer nor draws those again; a
reflecting model the pass did not write (faded or additive there, or one with its own
layer) is merged or drawn after `Compositor::seed_surface` sets the buffer's depth from
what the pass wrote (`shared_models_write_the_surface_buffer_and_reflect_a_card`).
A pass drawn at more samples writes none, and its reflecting models are drawn into the
cleared buffer after it like any other, their draws one batch
(`Compositor::begin_model_surfaces`, `draw_surface_models`), which costs less GPU than a
multisampled buffer and its resolve.
Otherwise, each model item in such a scene that
reflects it (`scene`-lit, its source's `reflections` on) draws its surface with its layer, into three `GpuKey::ModelSurface` layers of its layer's size
(`Compositor::draw_model_with_surface`, noted in `Chains::surfaced` for the frame), so
it is shaded once. After the view depth, `draw_surface` hands the pass those layers
themselves when one model alone reflects the scene and drew them this frame at the
buffer's size, since a merge would only copy them
([ADR-0192](../../docs/adr/0192-cheaper-sampling-in-3d-scenes.md)). Otherwise it clears the scene's three
`GpuKey::Surface` layers and merges each reflecting model the view depth holds into them
(`Compositor::merge_model_surface`); a model whose layer drew no surface this frame is
drawn into them again through the scene's camera with the scene's lights, sky and probe
as its layer was lit, and with its live texture and its materials' drives. A model that
doesn't reflect writes no surface: in front of one that does, it is nearer in the view
depth, where the pass leaves the picture as it is. Each reflecting model with a layer of its
own costs three canvas-sized half-float layers for its surface (about 48 MB at 1080p) while
the pass runs; one in the shared pass costs none.
`Chains::drew_depth` hands the scene's layers to the pass as `ViewDepth::surface`
(`a_metal_floor_reflects_a_card_on_screen`, which checks the surface was merged). Since the scene then
has a chain, a transition shows it as one picture.

A shadow map is drawn again only when it would show something else. `Chains::shadow_maps` keeps,
for each scene, what its maps were last drawn of (`KeptShadows`): every card a view depth
draws, by what its picture covers (`jstream_render::Outline`: which picture, its sizes and,
unless the picture is opaque, its texels' generation), placement, crop and opacity, and every
casting model `depth_models` lists, by its upload (`SeenModel`), where its item places
it and its pose; and for each map the light's view it was drawn through and what its
layer held after the draw. A map whose casters, light view and layer all match is left
as it is, so a scene whose lights and casters hold still pays for its shadow maps once,
not once a frame; a card showing a new frame with alpha, a moved item, a clip's next pose, a moved
light or a layer the cache made again draws it
(`a_shadow_map_is_drawn_again_only_when_what_casts_changes`). An opaque picture (a
capture, a CPU video frame) casts its whole rectangle whatever it shows, so a live card
showing one keeps the maps while it only shows new frames
(`a_live_opaque_card_keeps_the_shadow_maps`, #1988). A card whose picture is a
filter chain's output changes every time the filter runs, since the compositor counts each
run as a change of that layer, so its map is drawn every frame, of the picture the filter
drew the frame before, as it was before maps were kept: the maps are drawn before that
card's chain runs (`a_filtered_cards_shadow_follows_its_picture`). `Chains::begin` drops
what is kept for a scene whose shadows the last run didn't draw.
`Chains` uploads each source's model once per version and lets go of one no frame drew.
The program stage's render thread doesn't make the upload itself
([ADR-0177](../../docs/adr/0177-models-upload-off-the-render-thread.md)): its `Chains`
(`upload_models_aside`) asks the `jstream-models` thread for it (`model_uploads.rs`,
over the compositor's `ModelUploader`) and takes it when a later frame begins, never
waiting. Until then the item draws nothing, or the version it had, and both versions
are held while the new one uploads
(`a_model_uploaded_aside_draws_once_its_upload_is_back`). A refused upload fails its
item as before and isn't asked for again until the model changes
(`a_refused_upload_is_not_asked_for_again_until_the_model_changes`). The thread
skips a model that a newer one of the same source already waits behind, and if it dies
with uploads owed they are refused, not awaited
(`a_superseded_job_is_skipped_and_a_dead_thread_refuses_what_it_owed`). The thread starts
with the first model and ends with the `Chains`. Every other compositor (the snapshot
thread's, a preview's) uploads where it draws. `Chains::keep_models` uploads the
models the warm scenes show the same way and keeps them while they are kept, though no
frame draws them (decision 5; `a_kept_model_stays_uploaded_though_no_frame_draws_it`).
A rigged model ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
decision 7) is posed before it is drawn: `pose` writes its source's `ShownModel::pose`
to the upload with `Compositor::pose_model`, before its layer, its reflection and its
view depth or shadow-map draws, so all of them show the same pose. A frame's
`model_key` counts the pose, so a plan whose only change is the next pose of a clip is
a new shot, and the wake the source asks for (the next program frame while a clip
moves) replans it (`golden_a_posed_model_draws_where_its_pose_places_it`). The model's
box is fitted to its rest pose's bounds, so an animation moves within it and never
rescales it. `Look::Frame` holds its frame boxed, which keeps a look small now a frame
carries a pose.
Without effects the layer is shown as drawn (`GpuKey::ItemBox`); with them it is their
input, as for canvas space, so they run over the canvas. The item is placed as
`Placement::Layer`, flat at the canvas's top-left, sorting in a 3D scene by the model's
pose. Like a canvas-space layer it never glides in a transition. A model that can't be
uploaded blanks its item, logged once. Goldens in `chain.rs` draw an unlit plane in its
box, moved by its motion, with a `vignette` over its layer, and turned 60° through a
scene camera, where it covers the cells a flat item in the same pose covers. A layer that can't be made or drawn (too large for the
adapter) blanks only its item that frame, logged once until a frame draws it, as a
failed chain blanks only its owner. What the item shows is read as the chain phase draws it: a
source's frame or chain output, a capture, or a nested scene through its own chain or
drawn as a `scene_mask`'s scene is, at depth 1, so the nesting count restarts below
it. A legacy transform has the box its quad covers, so
over a capture, whose size isn't known when planning, its effects are bypassed. A
source's own chain still runs once, wherever it is placed. In a transition an item
with effects is its effects' layer over its grown box, uncropped, and two items pair
only when their effects are the same kinds in order
([ADR-0081](../../docs/adr/0081-effects-pair-by-their-look.md)) with settings a Move can
blend (`transition::effects_pair`, [ADR-0127](../../docs/adr/0127-moves-interpolate-effect-settings.md)):
equal, or plain values on both sides, not a scene, source or file reference that differs.
A pair whose settings differ carries the leaving side's (`Visual::blend_from`); the shot
keeps one `EffectBlend` per such chain, with the item's timing and each filter's `int`
parameters from its descriptor (`Chain::whole_params`), and the render thread
hands `Chains::begin` each frame's blend (`jstream_render::transition::blend_settings`:
numbers and colours linearly, every other value switching halfway, the eased progress
clamped to `[0, 1]`), which updates the running filters in place. Settings an item's
motion drives (ADR-0138) are added on top of that blend, or of the plan's settings, in
the same list (`Shot::drive`), and only on a frame where they add something. Every
filter also draws on the song (`FilterClock::beat`, which a border's speed
in beats follows,
[ADR-0148](../../docs/adr/0148-a-borders-speed-in-beats.md), and its tempo, bar and
transport, which every shader reads, ADR-0304): `Live::set_midi` hands
the engine's MIDI inputs to the filter assets, a plan hands them to its shot
(`tempo::Tempo`), and each mix's frame reads the every-input tempo (a MIDI clock, or a
DAW's clock over JTunnel) once, at its
media time and without a lock (`Shot::song_at`, a `tempo::Song`), for every chain it runs, the master
and output stages included. A shot planned without them is at beat 0. Goldens in `chain.rs`
draw a hard-edged `vignette` and compare small text grids of the canvas, as the render
crate's geometry goldens do: on a cropped item, against the same vignette on its source,
whose corners the crop cuts away; on a scene, against one on each of its items; and on an
item turned 90°, whose ellipse stands with its box. Another draws a glow and a drop shadow
on an opaque item, which show past its box in the outset (#1226), and a vignette
before a glow, which still frames the box, and a rounded `border` whose outer stroke
rings an opaque item's box (#1227). Each `stats.tick` reports what
they cost (ADR-0065 §7) in its `chains`: `Shot::chain_cost` walks the chain phase's
steps (`schedule_chains`) and counts each scene chain as its canvas-sized composite
plus one layer and pass per filter, and each item's effects as its box layer and pass
plus one per effect, and one more where the chain is padded, for the copy into the
grown layer (`Chain::pad_layer`, ADR-0125, #1285), with each layer's texture bytes at
the sizes `Chains` makes them (`Chain::layer_sizes`). A filter's own scratch layers (a
blur's) are not counted. It reads the plan the render hub holds, on the control side,
so the render thread does no extra work. Not counted: a source's own chain, a scene a
`scene_mask` or a `scene` source's chain reads, and the canvas-sized layer a nested scene without a chain is drawn
into for an item's effects (it takes the place of the layer it would be drawn into
anyway). The output stage (below) runs only for an output's frame, so the engine hands
`chain_cost` each running output (`Outputs::running`) as its frames are drawn since
its latest `output.start` (`State::started_frames`): its session's mix and owner, the
`MixKey` of its `EncodeKey` (`shown_mix`, the program for a virtual camera, which is
always drawn as the program). A filter or mix set on a running output so waits for
its next start, as the frame does. It counts what `Shot::stage_of` gives each frame:
each staged mix's canvas-sized `GpuKey::Mixed` layer and composite pass and its master
chain's layers and passes once, however many outputs get the mix, as `Chains::stage`
draws them, and the owner's own chain over the master chain's output size (0.66). The pass fitting the result into each output's
frame is not counted, since every output frame draws one.

**The output stage** ([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)).
Planning the program stage's shot (not a preview's) copies the master stage's video
chain into `Shot::stages` once for the program and once for each video mix, keyed
`ChainOwner::Master(mix)` over `GpuKey::Mixed(mix)`, and each output's own chain,
keyed `ChainOwner::Output(id)`, over the master chain's output for the mix it shows
(`snapshot::shown_mix`: its mix if the collection has it, else the program, as its
encoder session is keyed; a virtual camera, drawn as the program at the canvas size, is
always planned over the program, whatever mix it names, #1006), or over the mix itself
when the master chain is empty. The render thread draws each
output's frame with `View::output(mix, owner)`, `owner` being the output whose session
is its own. When the frame's mix has a master chain or its owner a chain of its own,
`compose` draws the mix at the canvas size into `GpuKey::Mixed` instead of straight to
the output, runs the master chain over it, then the owner's, and fits the last output
inside the output's frame, centred, with black bars. `Chains::stage` records what the
cache's frame has drawn, so a mix that two outputs draw at different sizes is composited
and its master chain run once per tick, as ADR-0080 §1 asks, and each output chain runs
once. A failed stage chain draws a black frame: the unfiltered mix never leaves in its
place. A frame without either chain draws as before, with no extra layer. The editing
canvas, previews and `video.snapshot` draw with `View::default()`, before the master
stage, and so does the program stage's render thread for a monitored scene
(`View::monitored`, which only marks it drawn by that thread). The stage's chains count toward `Shot::changes_with_time`, and `Chains::begin`
keeps their filters with the shot's other chains, so a stateful kind sees each frame
of its mix in order. Their filters hold no scene, source or bus reference (the graph
refuses one), so none reads a scene, but one may read a file: the asset sync below
lists the master's and outputs' video filters with the rest, and `plan_stages` hands
each its asset, so a LUT grades the program or one output.

A filter that reads an asset (`apply_lut`'s `lut`, a `.cube` file or a tiled PNG, and
`image_mask`'s `image`, whose first frame is the mask, and `border`'s `frame`, the
image of its 9-slice frame, #1294) gets it through the live
sources (`filter_assets.rs`). Each sync lists the assets the collection's video filters
name, a source's, a scene's, an item's, the master stage's or an output's, enabled or not, so enabling one needs no load. The `jstream-sources` thread
reads and decodes each new one, as it builds sources, and an asset no filter names any
more is let go. A plan hands each chain filter the asset it names, numbered by its load,
and each compositor makes the filter's reference image from it once: the LUT's tile
layout (`jstream_render::lut_image`) or the mask or frame uploaded as straight sRGB. A reference
kind keeps no state between frames, so a new load makes the filter again with the new
image, and the old filter, which holds the old image, is retired through the cache. A
file that can't be read or decoded is logged and its filter passes its input through
until the setting changes. Its reason is kept on the asset (`LoadError::message`: the
file, what is wrong and, for a LUT, that a LUT filter reads a 3D `.cube` text file or a
tiled PNG table), and `LiveSources::asset_states` lists every asset as loading, loaded
or failed: the engine answers `filter.assets` from it and sends `filter.assets_changed`
when it changes (`State::sync_filter_assets`, run after every plan and after a failed
load, which changes no plan; protocol 0.205). Moving the collection file reloads every
`collection` asset.

A `scene_mask` reads its `scene` as drawn this frame. Planning collects that scene
like a nested one, and `Shot` holds the order a frame runs its chains in
(`schedule_chains`): each chain after the passes of the scenes it reads, and each such
pass after the chains of the sources it places and the scenes it nests, so a chain
that masks with a scene of filtered sources sees them filtered this frame. The scene is
drawn at depth 1, as a nested scene, into its own layer (`GpuKey::reference`, at the
canvas size), and those passes run once per frame with the chains, before any mix
draws; `claim_layers` keeps their layers too. That layer is the one a mix nesting the
same scene at depth 1 draws into, so a mix pass whose layer the chains already drew
this frame reads it as it is instead of drawing it again (`Chains::reuse`, #1070): a
group shown both as itself and through a `scene` source's chain, as a reflection is,
costs one pass. The filter holds a clone of the layer and
is made again only when the layer is remade, the old one retired through the cache. A
scene pass that fails (its layer can't be made, or the draw fails) fails the frame, as
a failed nested pass does, and the chains after it don't run that tick. The graph
refuses a cycle through a filter's scene reference (ADR-0026). Were one there, the
chain that closes it would find no layer on its first frame and draw nothing, logged
once, and would read the frame before after that.
A `display`, `window` or `webcam` source with no stored frame shows what the pipeline
captures for it on the render thread, and nothing in `video.snapshot`, which has no
capture; a stored frame wins. The `Shot` lists what the passes of the program, or the
tracks of a running transition, and of every mix capture (`Shot::captures`, a
`jstream-sources` `CaptureSpec` each: a display or window by its capture-backend target
ID, or the primary display; a video device by its ID, or the first one listed), with the
source it is for and its `show_cursor` setting (`snapshot::CaptureKey`). Each display or
window source has a capture of its own, whichever mixes show it, so a backend that keeps
a grant per source (the ScreenCast portal's restore token, `Capture::start_with` with
`CaptureOptions::for_source`) keeps each source's apart. The cost: two sources showing
the same monitor or window run two captures of it, each with its own stream, mailbox and
upload or import; one source shown by several mixes still runs one. A video device opens
once, so sources with the same `device` share one capture, whose key names no source.
The primary display that fills an output with no scene belongs to no source and has a
capture of its own. A window source with no window chosen shows nothing. The capture is part of
what the shot draws, so a new target publishes a new snapshot.

**Live sources.** `live::LiveSources` keeps one running `jstream-sources` `Source` per
source in the collection with a built-in kind, built from the registry
(`Registry::create`) with the source's settings. `sync` runs under the collection lock
after every applied batch, undo and redo, a collection file's load and the host's
injection of media files (`with_backends`), which rebuilds every source so a `media`
source loaded before it plays: it queues a build for a source that is new or whose
settings changed, and drops the instance of a deleted one. Building reads and decodes files, so it runs on `jstream-sources`, a
thread the engine starts with its first build, never under the collection lock; the
thread then installs the source under the lock and re-plans. Each build is numbered,
and only the latest build asked for a source installs, so a slow build can't replace
a newer one. Until its build installs, a source keeps showing what it showed before,
or nothing. A changed setting always rebuilds the source, live or not, so an
animation restarts with it, unless its kind keeps the old instance's time zero for that
change (`Registry::keeps_time`, `SourceKind::keeps_time`): a `timer` keeps counting
through any change but its `mode`, `duration` or `restart` counter (#1027, #1040). The build then carries that
time zero (`Entry::anchor`; a build queued while another is in flight keeps what that
one keeps, so a later style edit can't undo a restart, and a `timer` started again
moves that anchor with its running instance's zero, `Entry::rezero`), the thread paints the new
instance for it as soon as it is created, off the lock, so its first plan already shows
the count, and `install` gives it that start. A build that fails is logged at `warn` with the source ID
and its error, which names the file by the path its setting holds, the source draws
nothing, and the error is kept on it (`Entry::failed`) for `source.sizes` to report
until a later build succeeds; a kind that is only described (`NotBuilt`) draws nothing
and reports no error. Audio-only kinds
(`audio_input`, `desktop_audio`, `app_audio`, whose descriptors have no video) get no
`Source`: the program stage records them (*Audio sources*). A source with sound of
its own that plays while shown (`Source::sound`, a `media` file's `MediaAudio`) keeps
it beside the source: after each plan (`end_plan`) it is audible exactly when that
plan reached the source, so a hidden item, or a scene that isn't the program, is
silent. `take_audio` hands the engine every running source's sound, with its build's
number and time zero, when an install, a deletion or a new clock changed it; the
engine passes that to the audio sources (`AudioSources::sync_live`) as it publishes
the plan. Every source is built with the engine's one `jstream_sources::AudioScopes`
in its `Context`: the mixer thread pushes each program block into its program scope,
each block of a bus a source draws into that bus's scope, and each block of a source
a source draws into that source's scope (*Audio routing*), and the `waveform` and
`spectrum` sources draw the latest 2048 samples of the scope their `audio_source`
setting names, else their `audio` setting's. The program mix runs only while the
program stage does, so with no output running they draw silence, and once settled on
it they are checked every 250 ms rather than every frame. A `browser` source opens
its page in the backend the host gave `with_browser` (none by default, so it draws
nothing and logs `NoBackend`); giving one rebuilds the sources already there that
open through it (`browser` and its `youtube_chat` preset,
`jstream_sources::opens_browser`). Its page's picture is a GPU frame (`Source::gpu_frame`) on the
engine's one GPU context ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §5,
`runtime/gpu.rs`), which `with_browser` hands the browser engine
(`LiveSources::set_browser`, `BrowserBackend::use_device`) before any page opens. A
program stage lends the live sources its context (`Engine::use_gpu`,
`LiveSources::use_gpu`), the same one, so nothing moves; when the stage stops or its
render thread leaves the GPU path mid-run (see [Runtime](#runtime)) they are handed the
engine's context as it is then, which is new only after a loss, and a context that
replaces a lost one is handed over whichever holder saw the loss
(`SharedGpu::on_replaced`). The plan
then shows the page's newest texture in place of its transparent stand-in, as a
`Frame` that carries the context's `ContextKey`. `compose` imports it, premultiplied
sRGB (`ResourceCache::import_premultiplied`), only on a compositor of that context:
the program stage's, the preview's and `video.snapshot`'s all open on it. A compositor
on a device of its own (no interop, or a stage after a fallback) draws it as nothing. A page repaints on its
own, so while a context is set a source that opens through the browser engine asks for a re-plan at
the next program frame, painted yet or not, as an animation asks at its next frame: every frame of the frame grid, at 30 or at 60 (ADR-0119). A texture
equal to the last one keeps its version, so the shot doesn't change. Without a
context the page shows its stand-in, transparent. A page that paints on the CPU (CEF
on Linux, ADR-0095) is a painter instead (*Live sources*): its paints reach the
picture through its frame slot, with or without a context, and it asks for no re-plan. `LiveSources::audio` lists every
running source's own audio (`Source::audio`, heard whether or not it is shown) for
*Audio sources*.

A source the program mix shows enlarged is drawn at a density, when its kind can be
(`Source::set_density`, the `text` and `timer` kinds,
[ADR-0073](../../docs/adr/0073-sources-drawn-at-their-shown-size.md)). After each plan
`Shot::scales` measures how much each frame its passes draw is enlarged: canvas pixels
per pixel of the frame's extent, from the placements the collection holds (not a
gesture's live values, so a drag is measured once it commits), the most of any item, in
the program's passes and the video mixes', and the items whose effects draw it into
their layer. A legacy item counts only when `legacy_quad` returns a quad. A crop or a
zero scale leaves none, and so does a finite scale whose size or a corner overflows
`f32`: the compositor draws nothing there, and the item doesn't raise the density
(#1168). A source a video chain runs over counts as 1,
since its filters' settings are in its pixels. `LiveSources::densities` turns each scale
into the next quarter step of a doubling at or above it (1, 1.19, 1.41, … up to 32, ADR-0079) and,
when that differs from the source's density, queues a build at it: the thread creates the
source and sets its density there, and `install` keeps the extent it returned. A build at
a new density keeps the running instance's time zero, so a `timer` keeps counting when its
item is resized. The
source's frames then reach the plan as `Frame`s placed at that extent, and `compose`
gives their upload that extent (`ResourceCache::set_extent`), as the chains give their
layers their input's. A source with a build in flight is not asked for another; the plan
that installs it measures again. A source drawn only in a transition's tracks, or not at
all, keeps its density.

**Source sizes** (ADR-0022 §4, protocol 0.40). The engine keeps each source's size,
which `source.sizes` reports, under the collection lock, and brings it up to date after
every plan (`sync_sizes`): after a batch, undo or redo (following its `state.changed`, so
a deleted source's unknown size comes after its deletion), a switch, a
`set_source_frame`, a live source's install, a video filter asset's install, every
re-plan an animation asks for, and each stats tick (`emit_stats_tick`, about once a
second), so a running source whose `failure` comes or goes, such as a page that didn't
load, is reported though nothing was planned. Each change is one
`source.size_changed`; a plan that changes no size sends none. A source's size is its
stored frame's when `set_source_frame` gave one, as that frame is what it shows, else its
live source's: the first frame's, which the `jstream-sources` thread reads when it
builds the source (its frame at time zero, which a plan shows first anyway), then each
new frame's that a plan takes, so a source no plan reaches keeps its first size. A
source that shows a 3D model also has a depth (`model_depth`, ADR-0107 decision 8): its
bounds front to back at the scale of its stand-in's size, kept beside the size and sent
with it, so a change of depth alone is a size change too. Its named objects are kept
there as well (`Objects`, `model_objects`, protocol 0.198): each glTF node's, else
mesh's, box, which `source.sizes` sends as fractions of the model's whole box, so the
size and depth beside them scale them, and its named materials' base-colour textures
with their sizes, which `source.sizes` sends as `textures` (`model_textures`, protocol
0.222, ADR-0300), with their emissive and normal maps after each base colour's, each
saying which map it is (protocol 0.224, ADR-0309). The same pass brings the video filters' files
up to date (`sync_filter_assets`, protocol 0.205): one `filter.assets_changed` when any
started or finished loading, failed or is no longer read, and a failed file's load,
which changes no plan, runs it alone. A
source drawn at a density reports its extent, the size its frames are placed at
([ADR-0073](../../docs/adr/0073-sources-drawn-at-their-shown-size.md)). A capture
source's (`display`, `window`, `webcam`) is the frame size of the capture the program
stage runs for it (`capture_sizes`, by capture key, so the sources sharing a webcam share
its size), which the render thread reports (*Captures* in [Runtime](#runtime)). It has
none while no output runs or its capture hasn't delivered a frame, and loses it when no
source on program shows its capture any more, which stops that capture, or the stage
closes. A `display` or `window` source's capture is its own, so it runs only while that
source is on program; a webcam's runs while any source showing that device is, so a
webcam source off program can have the shared device's size. A source that failed to
build has no size, nor does an audio-only one or a deleted one; one that failed has its
`error` instead, and a running one whose file it shows only in part its `warning`
(`LiveSources::problem`, kept in `problems` and sent with the size, protocol 0.202), so
a failure, a recovery or a new warning is a size change too. A source of a video kind with nothing to show (an `image` or `media` source
with no file, or a `media` file with no video stream) shows one transparent pixel, and so
reports 1×1. A `media` file whose length is known also has a duration
(`LiveSources::duration_ms`, from `Source::duration`: its container's length, else one
play's once a play has reached its end), kept beside the size (`durations`) and sent
with it as `duration_ms`, so a length becoming known is a size change too, even when the
size stays the same; a file with no video stream sends its length beside its 1×1.

**Audio sources.** `audio_sources::AudioSources` holds, under the collection lock, the
`jstream_sources::AudioTarget` of every audio-only source, and each running source's own
audio, or none while the source's audio is off (ADR-0028: off, the engine doesn't open its stream); `sync` runs beside the live
sources' and wakes the program stage's thread when that set changes. When the program
stage starts, its `AudioInputs` opens one mixer input per audio source that is on through
`MixerControl` (D1's live API). A source's input opens muted and is listed in
`audio_sources::Routed`, where the audio routing finds it (see *Audio routing*) and
sets it up as the collection says. Each source's input runs the
source's audio filter chain ([ADR-0026](../../docs/adr/0026-source-filter-chains.md)):
`sync` also records each source's enabled filters of a built-in or `clap/` kind, in
order (`filters::chain_of`; a disabled filter or a pack kind is left out, so
bypassed), and on every pass the thread brings the input's filters in line
(`filters::Chain::apply`).
The filters run before the fader and sends the routing sets, which leave them alone.
When only settings changed, each changed filter is updated in place
(`FilterControl::set`), so a gate's envelope or a delay line carries on; a new kind, a
reorder, or a limiter's look-ahead (its latency) rebuilds the chain. A filter the mixer
refuses to add is bypassed, and new settings it refuses (a full command queue) leave
the filter on its old ones until the next pass tries again; each refusal is logged at
`warn`, never an edit failure, and a reopened input gets its chain again.

A CLAP filter ([ADR-0035](../../docs/adr/0035-clap-plugins-out-of-process.md)) gets a
`ClapFilter` from the `ClapCatalog` the scan gave (`AudioSources::add_clap_plugins`):
a `HostSupervisor` whose host runs on a block at the mixer's rate and block size
(`InputControl::mixer_rate`, `mixer_block_frames`) and `DEFAULT_DEPTH`. Every pass
ticks it. It is bypassed until its host is `Ready`, then the chain is rebuilt with the
mixer's CLAP filter on the host's block (`insert_host_filter`). When the host crashes
the mixer filter stays on the dead block and passes the dry signal itself, delayed by
the same latency, so the input's latency doesn't change during the restart backoff;
the restarted host's new block rebuilds the chain onto it, and a disabled filter is
removed (bypassed, its latency gone). A chain rebuilt around it (a filter added,
removed or moved) puts a new mixer filter on the same block, so the host keeps
running; no new filter goes on a block until its old one's removal is queued. Its
settings go to the plugin as parameter changes on the block's ring, never through a
rebuild: each setting whose ID is a CLAP parameter id with a finite number, when it
differs from what the host was sent, all of them when a new host is ready. A CLAP
filter with no plugin for its kind (no scan yet, or the plugin is gone) is logged once
and bypassed; one removed from the chain, or on a closed input, stops its host. The
same thread runs the hosts of the master stage's and the running output taps' CLAP
filters (`filters::ClapHosts`), the master stage's once more for each bus other than
the master that a running tap reads (ADR-0086), which the routing names with
`Wanted::set_routed_chains`: started, ticked, sent their settings and stopped as a
source's are, at the mixer's rate and block size, and each ready host's block listed in
`Routed` (`Wanted::routed_blocks`) for the routing (see *Audio routing*). A change to
that list marks the routing stale, as a new input does, so the next `meters.tick`
syncs it. They stop when the program stage closes. Host
crashes, a disabled filter, host errors (as `plugin_text`) and a degraded or recovered
host are logged at `warn` like refusals. Each input is opened by asking the platform
for the format the device delivers (`AudioIo::input_format`), adding the mixer input
in that format, and opening the stream with the input's producer as its handler; a
stream that opens in another format is closed and tried again. An `audio_input`
with no device records the default input (`AudioInputTarget::DefaultInput`), which
the platform follows when the default changes, and one with a device records that
device (`AudioInputTarget::Input`); `desktop_audio` with no device records the default
output's loopback (`DefaultOutputLoopback`), followed the same way, and one with a
device records that output device's loopback (`OutputLoopback`); `app_audio` records process loopback of the running process whose
executable has the source's `exe` name, ignoring case (of several, one whose parent
is not one of them, lowest ID first).

The program stage's `jstream-audio-sources` thread follows the collection: when it
changes, and every 500 ms, it closes the inputs no longer wanted or wanted
differently, reopens one whose stream failed (`InputStats::failed`: a device
unplugged, or a followed default replaced by one in another format) or whose
application's process has exited (so a restarted application is found again under
its new ID), and opens every input that isn't recording. A source that can't be
recorded (a missing device, an application that isn't running, a refused format) is
unavailable: logged at `warn` once per reason, retried on every pass, and the program
runs without it; it never fails `output.start`. Closing an input stops its stream
first, then removes the input (`InputControl::remove`; the mixer frees the ring on its
collector thread, and a removal its full command queue refuses is retried on the next
pass). Each recording input registers an `AudioInputDrops` source while it records,
so its drops are latched when it closes. Opening a device never runs under the
collection lock; the thread takes only its own lock, the wanted set's and the drop
ledger's. When the program stage stops it joins the thread and closes every input
after the mixer thread has stopped.

**Bus monitors.** The same thread plays each bus's monitor (ADR-0028's D22). Each
routing sync hands it the monitors to play (`Wanted::set_monitors`): each bus with a
monitor that the mixer holds, with its mixer bus, and none once the routing's mixer
goes, since the next program's mixer has buses of its own. On each pass it closes the
monitors no longer wanted or wanted differently (another device, tap or mixer bus),
reopens one whose stream failed (`MonitorStats::failed`), and opens every one that
isn't playing. Opening one starts the device's stream (`AudioIo::open_output`; an
empty `device` is the default output) on a `jstream_audio::MonitorSocket`, which plays
silence, builds the monitor for the format the stream reports
(`MixerControl::add_monitor`), plugs its player into the socket, and sends its feed to
the mixer thread as a `MonitorRoute` over a channel that holds one per bus. A monitor
that can't play (a device that isn't there, a format the player refuses) is
unavailable, as an input is: logged at `warn` once per reason, retried on every pass,
and never a failure of `output.start`. Closing one sets the route's `closed` flag and
stops its stream. After each block the mixer thread hands the routes whose flag is set
to the collector, takes the new ones while it has room (it keeps room for two per
bus, so taking one never allocates), and pushes `Mixer::monitor_block` of each route's
mixer bus and tap into its feed, at the block's engine frame. When it stops it hands
every route to the collector.

A running source with audio of its own (a `browser` page's, from
`LiveSources::audio`) is wanted too, as `Recorded::Own`: `sync` takes those beside the
graph, and also runs whenever a build installs, so a page's audio is recorded once its
source is built. Its input is added in the format the source reports and fed by
`SourceAudio::open`, and is replaced when the source is built again (compared by
identity) and closed when it is deleted or its audio is turned off. Like an audio
source's, it opens muted and is listed for the routing. A failed stream is reopened
like a device's. Such audio doesn't count as an audio source for the defaults below.

A `webcam` source with audio settings is wanted as `Recorded::Paired`, naming its
`device` (`jstream_sources::webcam_device`; empty is the first device listed). The
thread resolves it when it opens the input, not under the collection lock: it lists
the backends' `VideoDevices` once per pass, and only while such an input isn't
recording or its stream failed, finds the device, and records its paired input
(`VideoDeviceInfo::audio`) as `AudioInputTarget::Input`, opened, routed and reopened as
an `audio_input`'s. A device that isn't connected, or that the platform pairs with no
input (a capture card without audio, a camera built into the computer), is unavailable
with that reason and tried again on the next pass. A webcam source with no audio
settings records nothing. Like a page's audio, a webcam's doesn't count as an audio
source for the defaults below.

A webcam's paired input opens only while the source has at least one send, whatever
its visibility or `follow` (#716). A webcam can have its audio on and no send, for
example once its last send is removed; without the rule its microphone would record
whenever the program stage runs, heard by no bus. (A webcam saved before webcams had
audio loads with its audio off; see `jstream-graph`'s persistence.) A new webcam gets its master send and records at once; removing
its last send closes the input, and a send opens it again. The trade-off: a webcam
with no send records nothing, so its channel meter reads silence.

The program records only what the collection's sources name
([ADR-0276](../../docs/adr/0276-audio-devices-are-sources-and-jtunnel-plays-like-a-device.md)):
a new collection starts with a **Microphone** (`audio_input`) and a **Desktop audio**
(`desktop_audio`) source, each following its default device, and a collection file from
before version 25 with no audio-only source gains the two as it loads, so it sounds as it
did. Deleting them silences them. Whether a source is recording or unavailable is not reported to
clients yet: that needs a protocol field (D5's lane).

A live source's sound is one more input of the same set, keyed by its source ID and,
like an audio source's, opened muted and listed in `Routed`, so the routing gives it
its fader and sends (a `media` source gets its master send at creation, as every
source with a channel does) and its activity gain. Whatever that gain, the feeder
hands sound on only while the program's own plan reaches the source (`end_plan`): a
`when_shown` file inside a nested scene that follows `always` gets a gain of 1 off
program, but is fed nothing there, so it is silent. It isn't opened while the source's audio is off (`sync`
also notes which sources' audio is off). The thread opens it by adding a mixer input
in the sound's format and opening the source's own stream on its producer
(`MediaAudio::open`, stamped on the program stage's media clock from the source's
time zero), and closes it like any other. A rebuilt source, or one whose time zero
moved, is a new input. It doesn't count as an audio source for the defaults: a
collection whose only sound is a video still records the microphone and desktop
audio.

`snapshot::plan_program` (the engine's plan of the program mix) asks what each source an item it reaches places shows: the
stored frame if `set_source_frame` gave one, else, for a live `display` or `window`
source, what the pipeline captures for it (`Source::capture`), else the live source's
frame at the current time, counted from its time zero: when it was built, or the time
zero its build kept (*Live sources*). A live frame is shared with
the source (an `Arc` of its `VideoFrame`, not a copy) and gets a new version only when
the source hands out a different one, so a still image is uploaded once. The plan also
returns the earliest time one of its frames changes (`Source::next_change`), and the
thread re-plans then, so a source that changes with time and has no painter advances on
the clock and a still one is never re-planned. That time is rounded to the frame grid at the
collection's base rate (`LiveSources::wake_at`): the thread re-plans a quarter period
before the first program tick at least that long after the change, so every change due
before a tick shares one plan, finished by the tick, and animations out of phase with
each other plan once a frame at most, not once each (#1138). A change due in that last
quarter is shown a tick later. A source with a `jstream_sources::Painter` (the
`waveform` and `spectrum` kinds, which draw a whole frame and, for the spectrum, an
FFT each 1/30 s, `chat_message`, which redraws when another message is featured, and
`timer`, which redraws when the value it shows changes, and, drawing nothing, an
animated `image`, a `media` file with video and a `browser` page that paints on the
CPU, which hand out the frame due or painted last)
is painted by that thread, holding no engine lock, so under the collection lock the
plan only takes the frame painted last; `install`, `sync` and a clock swap hand the
thread the running painters and their time zeros. A painter's frames go through a
**frame slot** (`slot.rs`, ADR-0117 §3): a one-frame mailbox made when the source is
installed, which the plan shows as the source's frame (`Frame::from_slot`). The thread
paints on its own wake, the earliest `Painter::next_change` rounded to the frame grid
like a plan's, and stores each new frame in the slot (`FrameSlot::store_latest`) with no
re-plan; every draw uploads what the slot holds then, by the slot frame's own version,
reading it without a lock (an `ArcSwap`). The slot's writers, the plan and this
thread, keep each frame they replace until no draw holds it and free it themselves, so
the render thread never frees one (R-RT-003), and each stores the painter's frame as it
is when it writes, so the slot never goes back to an older one;
and a preview stream that skips an unchanged picture draws one whose slots changed
(`Shot::slot_stamp`). Only a frame of another size waits for a plan, which the thread
asks for, since where it is placed depends on its size. A painter whose frames aren't
packed RGBA8 has no slot and re-plans as other animations do. The thread paints only the painters the latest round of plans looked at, the
program's or a preview's (the same end-of-round `LiveSources::rest_undrawn` that rests a browser page), so one no mix draws costs nothing
while something else re-plans every frame, and of those it paints one with a slot only
once the time its last paint's `next_change` gave has come (rounded as its wake is), so
a tick another source asked for (a page re-plans every program frame) leaves a timer
whose text changes once a second alone, and `profile.get`'s `paints` counts its
redraws, not the program's frames (#1556). A painter that polls (a settled scope or MIDI
source every 250 ms, `chat_message` every 100 ms) so notices new sound, notes or a
featured message within its own interval, as it does when it is alone; a plan that reaches one again paints it for
the current time first, under the lock, so it never shows the frame it had when it was
last drawn. Every other built kind makes its frames when built, or (a `media` file) decodes
them ahead on a thread of its own, so apart from that catch-up the plan's `frame`
calls under the lock never draw or decode. A still `image` is planned by its `jstream_sources::Still`
(`Source::still`), whose pixels the plan never asks for: it shows a `still::ShownStill`
(`Frame::from_still`), whose pixels the `jstream-stills` thread holds and lets go of
(see *Snapshots*), and `source.sizes` takes its size from the still. Each plan is numbered (`begin_plan`), and each source remembers the
last plan that reached it, starting from the plan current when it was built: one that
a plan reaches after plans that didn't (its item was hidden, or its scene wasn't the
program) is told so first (`Source::show`), so a media file can restart, including
the first time it is shown, and a `timer` countdown or stopwatch
(`Source::counts_from_zero`) starts its count again: its time zero moves to the plan's
time, shared with the thread's paint under one lock (`Running::zero`) so a paint for
the old zero can't land after the new one, and it is painted there before the plan
shows it (ADR-0214). Neither happens when `source.seek` sought it since the program last
reached it (`LiveSources::seek`'s `sought`): then it plays on from the seek, and the
plan clears the mark. Each source also remembers the last plan any mix looked at
it in (the program's, a video mix's, or a scene or source preview's, all drawn in the
same re-plan): after that re-plan, one none of them looked at is told nothing draws it
(`Source::set_drawn(false)`), and the next look at it tells it it is drawn again, before
its frame is taken. A `browser` page rests while nothing draws it (#1071). A source a
warm scene draws never rests, and is cued when nothing draws it and it wasn't sought (`LiveSources::set_warm`, ADR-0117 §7; see *Preview
streams*). Sources run on the media clock of the backends the host
injects (`with_backends`), else on a monotonic clock of the engine's own. A clock swap
restarts every running source's timing and drops the re-plan timed on the old clock:
the thread re-plans at once on the new one. That clock is the engine's own holdable
one (`clock.rs`, `HeldClock`, [ADR-0172](../../docs/adr/0172-a-media-clock-a-client-can-hold-and-step.md)),
wrapping the injected clock, and the engine's state and MIDI read it too:
`clock.hold` stops it, `clock.step` moves the held time on and wakes the sources thread
(`LiveSources::clock_moved`), and `clock.release` lets it run again, never below the
time it was held at. A clock swap releases it. The output pipeline keeps the injected
clock, so `clock.hold` fails while an output runs and `output.start` while it is held.
`media` sources play through the injected
backends' media files (`Backends::media`); before any are injected a `media` source
fails to build (`NoBackend`), and injecting them rebuilds every source. `collection` asset
references resolve in the collection file's folder; without a collection file, and
for every `app` reference, the asset is unreadable and the source draws nothing.

`Engine::set_source_frame` stores the latest straight sRGB RGBA8 frame for a source
id. It changes no `rev`, emits no event but a `source.size_changed` when the frame
changes the source's size (*Source sizes* below), and a frame may arrive before the
source exists. An applied `source.delete` drops the deleted source's frame, unless the same
batch created a source under that id again, and then has the capture backend forget
what it keeps for that source (`Capture::forget_source`, such as the portal's restore
token), so a new source given the id asks again. So does a source an undo brings back:
the grant isn't held for undo history, so it never outlives the source it was given to.
That runs on `jstream-forget`, a
thread the engine starts when backends are injected (`forget.rs`), since it can remove
a file, never under the engine's lock; the deleted source's capture, if one runs,
stops when the render thread takes the next snapshot. Without that thread (it failed
to start, which is logged) deleted sources keep their grants. Width or height of zero, a buffer whose length is not `width * height * 4`,
or a size that does not fit in memory is `SourceFrameError`.

The work runs on `jstream-snapshot`, a thread the engine starts on the first
snapshot, or before it to prime a collection's scenes (*Priming* above). It owns the
compositor, serves requests in order (a scene to prime after any request waiting), and stops when the
engine goes away. The compositor opens on its first job, on the engine's GPU
context when it has one, so it draws the browser pages painted there
([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §5), and otherwise on a
device of its own, hardware adapter first, with lavapipe or WARP as the fallback
(`OpenOptions::hardware`). A compositor whose device was lost opens again before the
next job, on the context as it is then.

The displays, windows and video devices a snapshot shows are captured by the snapshot
thread itself (#1184), as the preview hub does: on a `jstream-capture` thread of its own,
on the CPU path, with the engine's capture backends (`SnapshotWorker::set_capture`) and
the shared video devices, so a webcam the program or the preview has open is read, not
opened again. It can't read the program stage's captures, and a snapshot is taken with no
stage running too. The first job that shows one starts them; a job waits until each it
shows has a frame or has failed to start (`RenderCaptures::settled`), for at most 1.5 s,
and one still starting after that draws as nothing (logged at `info`). The captures keep
running between jobs and stop after 10 s without one. Then too the snapshot thread lets
go of what its last job drew with: its cache's layers (probe captures among them), its
chains and the compositor's own model targets (`ResourceCache::drain`,
`Compositor::let_go_of_kept`), so a snapshot of a costly 3D scene, at 8x anti-aliasing
with reflections, holds no GPU memory once it is answered; the next job makes them
again. A frame sheet's pictures all draw
each capture's frame at the time the sheet is drawn, not at each sample's time. No adapter is `action_failed` (#1073), as for
`output.start`, and the reason starts with `no wgpu adapter` and, on Linux, ends naming
the software Vulkan driver to install (`mesa-vulkan-drivers`). On Linux the daemon asks
the same thing at startup through `no_adapter_warning` (`lib.rs`): it lists the adapters wgpu can
see, on every backend, without opening a device, and when there are none it returns
"no graphics adapter, so scenes can't be drawn" for the daemon to log as a warning, with
the same driver hint on Linux; it is `None` when an adapter is there. A failed open is cached: until its retry time,
snapshots answer that error at once instead of probing adapters again. The first
retry is 5 s after the failure, and each failure in a row doubles the wait, up to
5 minutes; a successful open clears it. A panic while drawing answers `internal`,
and the compositor is reopened for the next snapshot. The readback is scaled so its longest side is at most
1280 ([ARCH › MCP](../../docs/ARCHITECTURE.md#mcp)), nearest-neighbour. Equal sizes
are not resampled. The PNG is standard base64 with padding and no line breaks.

The collection lock is not held across the GPU wait
([R-RT-002](../../docs/RULES.md#R-RT-002)), and neither is the caller's thread: the
call's future waits for the snapshot thread, so an async host's worker thread is
free while the GPU renders, reads back and the PNG is encoded. This query is
control-plane work, not the render thread.

<a id="frame-sheets"></a>
## Frame sheets
<!-- @section
covers = ["crates/jstream-core/src/frames.rs"]
depends_on = ["crates/jstream-protocol/README.md#queries"]
-->

`video.frames` and `scene.switch_and_watch` (#1061,
[jstream-protocol › Queries](../jstream-protocol/README.md#queries)) answer with a frame
sheet: several pictures taken in real time, tiled into one PNG (`frames.rs`). Each
sheet gets a `jstream-frames` thread, which wakes when each picture is due (the call's
`Instant` plus `delay_ms + i × interval_ms`, but never sooner than `interval_ms` after
the picture before was read, `engine::sample_due`: a thread that starts late or falls
behind takes its overdue pictures an interval apart, not all at one instant showing one
frame, so the sheet runs longer instead, #1538) and reads, under the collection lock,
what `video.snapshot` would draw then (`Shared::sample`): the published program
render snapshot, or for `scene_id` that scene planned alone as its preview stream plans
it (`State::plan_scene_alone`, reaching no source, ADR-0028), with the live values,
`rev` and the media clock's time, and what each frame slot it shows holds then
(`Shot::pin`), which the picture draws in place of what the slot holds when the sheet
is drawn. A scene sheet also follows its audio modifiers on
the way, so they hear the mix instead of staying at silence. Its envelope starts at
silence and takes one 50 ms step before the first picture, so a modifier whose attack
is much longer than that reads lower on the first picture or two than the same item
on program, whose envelope has already been running. It only collects: once the last picture is due it
hands every sample to the snapshot thread as one job, which draws each at its own time,
scales it to a tile with an area average (not nearest-neighbour, so thin lines and text
stay) and tiles them on a dark background. So a slow GPU delays the answer, never a
picture, and each tile's `at_ms` is the time it shows, counted from the call's own
read of the clock. A picture keeps its render snapshot alive until the sheet is drawn.
At most four sheets are taken at once across the engine (`frames::MAX_SHEETS`); a fifth
is refused at once with `action_failed`. No adapter fails a sheet as it fails
`video.snapshot`, with `action_failed` naming the driver. A scene deleted while its sheet is taken ends
it with `not_found`, and an engine dropped meanwhile with `internal`.

`scene.switch_and_watch` checks the sheet's limits, then runs the `scene.switch` it
carries through `Engine::execute`, so the switch is logged, audited and emitted as a
`scene.switch`; once it succeeds the sheet starts, after the switch has published the
new render snapshot. Its `at_ms` count from the time the switch started its transition
(`State::switched_at`), not from the sheet's own start, so however late a loaded
machine starts the sheet, each picture's `at_ms` is how far into the transition it is;
a switch to the scene already on program counts from the sheet's start. A failed
switch takes no sheet. A running transition is drawn at each picture's time, so the
sheet shows it as the output does.

<a id="shared-values"></a>
## Shared values
<!-- @section
covers = ["crates/jstream-core/src/values.rs"]
-->

The engine holds the shared values (`values.rs`, `SharedValues`,
[ADR-0102](../../docs/adr/0102-page-api-for-browser-sources.md) decision 7) in its state
beside the studio, under the collection lock: never saved, never `rev`, never an undo
step. `values.set` checks the name and size with the protocol's
shared checks and the 256-name limit, changes nothing on a refusal, and emits
`values.changed` only when the value really changed. It is not in the activity or audit
log, as `live.set` isn't: it carries data and may come many times a second.
The engine sets the `tempo.*` values itself from the every-input tempo, a MIDI clock or
a DAW's clock over JTunnel, `tempo.bar` counting the quarter notes of the DAW's time
signature (ADR-0304; see *JTunnel receiver* in [Contents](#contents-sources)). Filters don't read them: the render thread reads the
clock's beat itself each frame (ADR-0148, see [Snapshots](#snapshots)). `values.list` reads them by name, and the page feed reads them all (`SharedValues::map`,
*Page API* under [Snapshots](#snapshots)).

<a id="preview-streams"></a>
## Preview streams
<!-- @section
covers = ["crates/jstream-core/src/preview/**"]
depends_on = ["crates/jstream-protocol/README.md#binary-streams"]
-->

`preview.subscribe` ([jstream-protocol › Design](../jstream-protocol/README.md#design))
sends the program mix, as `video.snapshot` draws it, to the session that asked. The
session first opens its binary channel with `Control::binary` (the server does this
after `hello`; MCP never does, so its subscriptions fail with `action_failed`), a queue
of 8 frames that reopening ends. A session holds at most 16 streams, by the channel
number the client chose, and they end with `preview.unsubscribe` or the session.

A stream with a `scene_id` shows that scene instead (0.46), whether or not it is on
program: what the UI's projector windows and multiview draw. `publish_render`, after it
has planned and published the program mix, plans each scene a live stream shows
(`PreviewHub::scenes`) into a shot of its own (`snapshot::plan_scene`: the scene as the
program scene, with no transition and no video mix) and keeps them, each
replaced only when what it draws changed (`RenderSnapshot::following`), for the preview
thread alone: the render thread never sees them, so a scene stream costs an output
nothing, and the displays and windows a scene shows are captured by the preview thread
(below). It looks its sources up with `LiveSources::look_quiet`, which doesn't count as
reaching them, so a scene stream never makes a source shown again or heard (ADR-0028),
and the plans' next frame changes join the program's wake. `preview.subscribe` and a
`preview.unsubscribe` of a scene stream re-plan at once, as does the end of a session
that had one; until its scene is planned the
stream waits. A scene the collection doesn't have is `not_found`, and when a scene with
streams is deleted the re-plan ends them with the end frame "the scene was deleted"
(`PreviewHub::end_scene`).

A stream with a `source` shows a source the collection doesn't hold (0.49): the
Properties dialog's picture of the display, window or webcam being picked, before the
source exists or its new settings are saved (`preview/draft.rs`). `preview.subscribe`
reads the kinds, the canvas and the base rate under the lock and plans the draft once,
after it (the source built at the base rate, as the collection's are, so a draft webcam
asks its device for the format a source of it in the collection would), on a
collection of its own: the one source, checked as `source.create` checks it (a refused
setting is `invalid_argument` naming `source.settings.<param>`), and one scene whose
item covers the canvas. Only a kind whose source captures something can be drawn this
way, so any other is `invalid_argument` naming `source.kind`, as is a request with a
`scene_id` too (naming `source`). The draft's snapshot lives on its stream and is never
re-planned: it keeps the canvas size it was planned at, and a client subscribes again
for other settings. The preview thread captures what it shows like a scene's, beside
the program's and the scenes' captures, and a draft stream doesn't count as showing the
program; nothing reaches the engine's collection, plan or sources, so a draft is
never shown on program, heard or listed.

A stream with a `source_id` shows one of the collection's sources alone (0.56): a
projector of the source. `publish_render` plans each source a live stream shows
(`PreviewHub::sources`) after the scenes, with `snapshot::plan_source`: on a copy of the
collection, one scene of its own whose one item (each under an ID the collection
doesn't hold, numbered when it holds the plain one) places the source over the whole canvas, planned as `plan_scene` plans a scene, so the
source's own filters draw and no item's do. The copy is kept per source with the
revision and live values it was made at (`SourceCopies`, `source_copies`), and made
again only once the revision has moved on or the live values drawn over the collection
changed (`refresh_shown` calls `SourceCopies::values_changed`), so a drag shows on the
source's stream before it is committed: the collection changes only through edits,
which move the revision, so a re-plan with neither (a new frame, an installed asset, a
timed wake) copies nothing, and loading a collection file forgets every copy. A source no longer previewed lets its
copy go at the next re-plan. The cost is memory: each previewed source keeps a whole
copy of the collection (its state and kind descriptors, not the undo history) while a
stream shows it, so the copies grow with the collection times the sources previewed. Its shots are kept beside the scenes'
(`source_shots`), replaced only when what they draw changed, and read by the preview
thread alone, which captures what they show as it does a draft's. Like a scene stream
it looks its source up quietly, so it never makes the source shown or heard, and a
subscription or unsubscription re-plans at once. A source the collection doesn't have
is `not_found`, a request with `scene_id` or `source` too (or both) is
`invalid_argument` naming `source_id`, checked before the two of them, and a deleted source's streams end with "the source was deleted"
(`PreviewHub::end_source`).

The codec is picked when the client subscribes: the first of its `codecs` the engine
can encode, H.264 when `codecs.list()` names an H.264 encoder (only with backends), and
JPEG and PNG always. One `jstream-preview` thread per engine, started by the first stream and
gone once none is left, serves them all. It owns a compositor, on the engine's GPU
context when it has one, so it draws browser pages
([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §5), else on a device of
its own (`Compositor::open`, hardware adapter first with the software one as the
fallback), or the CPU stand-in under `with_cpu_compositor`, and keeps each stream's
encoder and pacing to itself, so the stream its session holds is only flags. On each
pass it loads the published render snapshot, `rev`, the live values on the render
parameter channel and the media clock's time (a brief collection lock, never held while
drawing), and for each stream that is due draws the shot with the live values over it,
as the render thread does, at the stream's size and that time, reads it back and
encodes it. A stream is due at most `fps` times a second, and only when the snapshot or
the live values changed, a transition is running in it (its picture changes with time), it
one of the displays or windows it shows took a new frame,
a keyframe was asked for, or 2 s passed since its last keyframe; one whose queue is full isn't drawn. H.264 runs on a `jstream-encode`
`VideoSession` that avoids hardware when the hub draws the stream itself (a source, a
draft, or no program stage), VBR at about half a bit per pixel per frame (at most 32 Mbit/s in software and 64 Mbit/s
on a hardware encoder, so 1080p keeps that rate at 30 and at 60 fps and text in an
editing view stays sharp, #1203; `preview_kbps`, a session `Prefer` opened in software
above the software cap opens again with `Avoid`), with a keyframe every 2 s, reopened when the picture size changes; its
packets go out with the `rev` of the picture they encode. If it can't be opened the
stream falls back to JPEG (quality 95) when the client accepts JPEG, and ends with an end frame
otherwise, as it does when more than 30 draws in a row fail, or after a panic on the thread. When a
frame finds the queue full, the stream's frames are dropped up to the next keyframe,
which the hub then forces (`KeyframeGate`).

**Program and scene streams on the program stage**
([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §6). A stream of the
program or of a scene, in H.264, JPEG or PNG, isn't drawn by the hub: once the engine has backends, the hub takes the
program stage (`Engine::preview_stage`: the running one, or one it opens with no output,
under the start lock but never waiting for a start, asking again 200 ms later while an
output is starting and 5 s later after a stage that failed to open) and holds it while
such a stream is open. It opens the stream's encoder session, or joins the one another
stream of the same picture already has: streams of the same scene, or of the program,
at the same size and rate share one session (`SharedEncode`, listed on the stage in
`Program::preview_encodes`), so three views of one scene are drawn, read back and
encoded once. Each stream sends the packets on from its own subscription, which
starts on a keyframe the session is asked for when it joins, with its own times and
its own queue; a keyframe one of them asks for goes to all of them. The session
closes when its last stream lets go, and each stream's sender ends within 20 ms of its
stream closing (`send_packets`). In `profile.get` each stream reports the shared
encoder's frames and time, as outputs on one session do
(`streams_of_the_same_picture_share_one_encoder_session`). The session opens as
above, but on a hardware encoder for up to four pictures at a time
(`PREVIEW_HARDWARE_SESSIONS`, #1691): a software H.264 encoder can cost a
whole core for one canvas. `open_staged_h264` asks for hardware `Prefer` while the stage's
`HardwareSlot` has a session free and keeps it while the session it got is a hardware one;
a picture past the four, and any when `Prefer` opens software or fails to open, as
VA-API's does without a software fallback, is opened with `Avoid`. Outputs come first
([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md) §3): the slot
is the stage's (`Program::preview_hardware`), and an output whose own open wanted a
hardware encoder and got none, an error or a software one, takes every preview
hardware session back (`HardwareSlot::reclaim` in `Program::encoders`). The streams
holding them see that on the hub's next pass (`Staged::gives_way`), close their sessions
and open again with `Avoid`, sharing as before and starting on a keyframe; the output
waits for that, at most 2 s (`PREVIEW_RECLAIM_WAIT`), and opens again, and no stream
takes a hardware session until it has. An output that got its hardware encoder the
first time leaves the previews' alone, so on an encoder with sessions to spare all
stay on hardware. `output.status` counts the previews' hardware sessions in
`encoder_sessions` and `hardware_sessions`.
`staged_previews_encode_on_hardware_up_to_the_cap`,
`a_refused_hardware_encoder_falls_back_to_software`,
`an_output_takes_the_hardware_session_back_from_a_preview`,
`a_reclaim_of_a_free_or_stuck_slot_returns_at_once_or_at_its_wait`. And for NV12
input at an even picture size, `staged_format`, so the render thread converts the
picture on the GPU and reads back the planes, as it does for an output's session, and
the encoder converts nothing; RGBA8 at an odd one,
`a_staged_preview_encodes_nv12_at_an_even_size`) and hands its
input to the stage (`Program::attach_preview`). A hardware open at an even size is made
on the stage's GPU context, as an output's session is (`VideoSession::open_on`, with a
claim on the context from `Program::claim_context` so the render thread can't leave it
between the open and the attach): where the platform's encoder takes GPU frames there
(AMF direct on an AMD GPU, [ADR-0217](../../docs/adr/0217-direct-nvenc-and-amf-encoders-on-the-gpu-path.md)),
the stream's tap is a GPU one with its encode targets allocated ahead, so the render
thread converts the picture into them and reads nothing back for it, and the
encoder copies nothing from the CPU (#1831: on a Radeon 780M the Media Foundation
encoder fed CPU frames cost about 16% of a core at 1080p60, against about 2% for AMF
direct). A software encoder, an odd size, a stage without a context, or a platform
whose encoder takes no GPU frames stays on CPU frames, as before; a session moved by
`preview.show` claims the context again for its new tap
(`a_staged_preview_encodes_from_gpu_encode_targets`). While such a tap is fed, the
render thread stays on the context as it does for an output's GPU session
(`Frames::feeds_gpu`), so a run of composite errors fails the stage rather than moving
it to a device of its own. The stage's render thread then draws
the program at the stream's picture size, on every `base / fps`th base tick (at least
every tick), on the stage's compositor, with the stage's captures. The encoder is opened
at the rate that gives, never above the base rate, so a 60 fps ask of a 30 fps stage
encodes 30. `preview.subscribe` already caps every stream at the collection's base
rate when it opens, so a hub-drawn stream doesn't pace faster than the program either. At the stage's own size it is the
program's frame itself, drawn once for every consumer. At a smaller size of the same
shape, beside a larger picture of the program the stage draws anyway (an output's, or a
camera's), the scene is not drawn again: the stream's picture is that frame scaled down
on the GPU (`Downscaler`, each texel the box average of the texels it covers, in linear
light), due only on that frame's ticks (`MixFrame::scaled_from`, *Runtime*). On CPU frames the render thread
reads it back without waiting and pushes it to the session; on GPU frames it pushes the
encode target it converted the picture into. A `jstream-preview-send` thread per stream
sends each packet as it comes, timed from the stream's first one, with the collection's
`rev` at that moment. The hub only opens the session again when the picture size
changes (logging at info each stream the stage starts drawing, with its channel, scene,
codec and size, so a wrong picture can be matched to its stream: #1562), passes keyframe
requests on, and lets go of it when the stream closes. So the
preview shows what goes out, and costs no second composite, no second device and no
second capture of the program's displays. Outputs that start while the preview holds the
stage share it, as they share each other's. A stage only the hub holds is let go of
once the canvas differs from the size it opened at, and reopened at the new one.

**Moving a stream** (`preview.show`, 0.188). A stream of the program or a scene changes
the scene it shows on its channel: `SessionPreviews::show` sets the stream's scene and
its keyframe flag, wakes the hub, and re-plans when what the streams show changed, as a
subscription does (a channel not open, or a source's or draft's stream, is
`invalid_argument` naming `channel`; a scene the collection doesn't have, `not_found`).
The hub moves it on its first pass once the new scene is planned, sending the old one
until then. A staged H.264 stream that has its `SharedEncode` alone (its `streams`
count, the `Staged`s holding it, is 1; not the `Arc`'s strong count, which anything
reading the open sessions raises for a moment, #1807), when no open session already
encodes the new picture, keeps that session (`Staged::show`,
`SharedEncode::show`): the tap the render thread feeds it is cut (`VideoTap::cut`, set
before the new tap is sent, so no tick pushes both; `Frames::prune` hands a cut tap to
the collector even if its mix isn't due), a tap of the new picture is attached in its
place, and the session is asked for a keyframe, so the encoder, a hardware session it
holds, the sender and the stream's times carry on. Otherwise it opens again on the new
picture, joining its session if one is open; a JPEG or PNG stream always does. The
hub's own streams draw the new scene as a keyframe.
`preview_show_moves_a_stream_to_another_scene_on_its_encoder`,
`preview_show_moves_a_hub_stream_to_another_scene`, `preview_show_is_checked`,
`a_cut_preview_tap_goes_and_its_new_tap_stays`. `preview.request_keyframe` sets a stream's
keyframe flag and wakes the hub (`preview_keyframe_asks_for_a_keyframe_at_once`); the
audit log leaves it out, as it does `preview.report`.

**Editor views** (`preview.set_view`, 0.208,
[ADR-0267](../../docs/adr/0267-an-editor-views-a-3d-scene-apart-from-its-camera.md)).
`SessionPreviews::set_view` keeps the view on the stream with the scene it was set for
(`PreviewStream::view`), so a view never shows another scene, and `show` clears it; a
channel not open, or a stream of the program, a source or a draft, is `invalid_argument`
naming `channel`, and a camera `SceneCamera::validate` refuses names `view`. A stream
with a view isn't `stageable`: the hub draws it, with its scene's snapshot and
`LiveParams::with_view`, a copy of the channel's live values naming the scene and the
view, kept in its `Work` (`Work::values`) while neither changes so a still view isn't
drawn again. `moved_camera` draws the view, for the pass of the scene it names, in place
of the scene's camera and before its glide, camera motion, live aim, 3D group and
autofocus, and the compositor doesn't note that pass with `DrawMeter::drew_camera`, so
`scene.drawn_camera` keeps the scene's own. Once the view goes the stream is staged
again (`an_editors_view_is_drawn_by_the_preview_thread`,
`preview_set_view_is_checked`, `an_editors_view_draws_its_scene_as_it_is`); the audit
log leaves it out, as an editor's view moves many times a second.

A scene stream's session is handed over the same way, with its scene: a **monitored
scene**. The engine publishes the scenes it plans for streams (`RenderHub::publish_scenes`,
after the program's plan) and the render thread adopts them with the program's snapshot,
handing the replaced ones to the collector. It draws each monitored scene from the
scene's own snapshot, before any output stage (`View::monitored`), at the stream's
picture size of the scene's canvas, once per due tick for every stream of that scene at
that size, and with the scene's captures as well as the program's. Monitored scenes
draw after every mix, so the program never waits for one: one not begun within the
tick's period (`MixFrame::deadline`) is skipped, its layers kept, nothing pushed, and
counted in the program drawer's `preview_skipped`, not in `render_ticks`: no output
missed it (#1690). A scene not planned yet waits; one
deleted ends its stream as before. A monitored scene, and the program at a size only
preview streams take, also give way while the GPU is behind and an output has a
picture to draw, so an open preview costs a stream no frame: its own rate falls, to
about two pictures a second at the least ([Runtime](#runtime)).

The **warm scenes'** captures (ADR-0117 §7) run beside the program's, so a switch to
one, or a transition toward it, finds its webcam open and its display already
capturing. The engine plans them (`WarmCaptures`, with a look-up that answers only
captures, so it reaches no source) only when the collection's `rev`, its placed
keyframes, the warm scenes or an installed source changed, and publishes the set
(`RenderHub::publish_warm`) after each plan, after `studio.set_preview` and after the
upcoming scene changes (`State::set_upcoming`). The render
thread adopts it with the program's snapshot, hands the replaced one to the collector,
and adds it to the captures it runs (`Watched::of`). The same plan notes every source
the warm scenes draw, and the live sources keep those from resting (#1071): one resting
when its scene turns warm is told it is drawn and painted again on the sources' thread,
and one whose scene stops being warm rests then, unless a mix drew it. One that no mix
looked at and the program didn't reach is cued instead (`Source::cue`, once until it
is looked at again): a `restart_on_show` media file goes to its start and holds its
first frame, which the sources' thread takes once decoded, so the switch to its scene
shows that frame in its first plan and plays on with no seek. A source `source.seek`
sought since the program last reached it isn't cued: it plays on from the seek. A
preview that looks at a cued source first lets it play on from there (`Source::uncue`). A warm scene is not
composited unless it is monitored. The 3D models the warm scenes' sources show are
published beside the captures (`RenderHub::publish_warm_models`, a `WarmModels` map the
plan replaces only when a model changed;
[ADR-0177](../../docs/adr/0177-models-upload-off-the-render-thread.md) decision 5):
the render thread's draw uploads and keeps them (`Chains::keep_models`), so a switch
to a warm scene uploads nothing
(`a_warm_scenes_model_is_published_for_the_program_stage`). The limit's estimate
doesn't count them. Their still images are published the same way
(`RenderHub::publish_warm_stills`, a `WarmStills` list that `LiveSources::warm_stills`
replaces only when a still changed, each the frame a plan of its scene draws; a source
with a stored frame is left out; ADR-0212): the render thread uploads each one its cache
holds no texture of after its draws (`snapshot::keep_warm_stills`, see *Snapshots*), so
a switch to a warm scene draws its stills on its first frame, even on a program stage
that opened since they were last drawn
(`a_warm_scenes_still_is_published_as_the_frame_the_program_draws`). The limit counts
each one as it counts any source's frame. The set is also published after `studio.set_warm`
changes the budget, and after each plan when an edit kept a scene warm or bound one.
The GPU-memory limit (ADR-0150) is applied to what was planned on every update, since
the sizes it reads change without a new plan (`WarmCaptures::trim`): each source a
warm scene draws is estimated at one RGBA8 frame of its size (its stored frame's, else
its live instance's, else the last size seen, else the canvas), counted once, and at
nothing when a mix looked at it in the latest plan (`LiveSources::reached`). The
scenes are walked in the warm order; the first that would take the total past the
limit is left cold with every one after it, and neither the Preview scene nor the
upcoming scene ever is. A cold
scene's captures aren't published and its sources may rest. `profile.get`'s `warm`
reports each scene's estimate and whether it is cold (`WarmCaptures::report`, read
under the collection lock after the profile is built).

A **webcam or capture card kept open** runs with the warm scenes' captures whatever is
shown, from the moment the collection opens: the same plan gathers the capture of each
video device a `webcam` source keeps open (`keep_open`, on by default;
`jstream_sources::webcam_keeps_open`) into the published set (`held_devices`), past the
warm budget and the GPU limit, so the first time the source is shown its device is
already open and delivering frames. Opening a device is the slow part of that first
show: the backend lists the device's formats, opens it and starts it, and the device
sends its first frame, all off the render thread but before any picture. The capture
thread logs how long the listing and the open took (`listed_ms`, `opened_ms`) and the
render thread how long the first frame took after the start was asked for
(`first_frame_ms`). Each device is held once, as the sources showing it share its one
capture; a device its sources ask for in different formats is not held, so a capture
held in one format never switches the shared device (#1265) away from the format a shown
source asked for. A device
that is missing or that another application holds fails to start and is tried again
every `RETRY_MS`, as any warm capture is. Turning `keep_open` off (live) closes a device
that nothing shows at the next plan (`a_webcam_kept_open_is_captured_before_it_is_shown`,
`a_device_is_held_once_and_not_in_two_formats`).

A JPEG or PNG stream gets a picture queue instead of an encoder session
(`Program::attach_pictures`, `picture_queue`): the render thread queues each frame read
back in it, as the mix's own buffer shared and not a copy (*Runtime*), at most two
waiting (one beyond is dropped), and its
`jstream-preview-send` thread encodes and sends a picture when it differs from the last
one sent (a repeated frame is the same buffer, so that costs no compare), a keyframe was asked for (the request is that thread's to take, never the
hub's), or 2 s passed, and only while the stream's queue has room. A staged stream's
`pts_us` go on from the hub's own across stages and sizes (`StreamClock`): its first
picture on a stage is timed by how long the stream has been open, later ones by their
media time past that one's, always after the last time the stream sent (never the same, so a decoder never gets two pictures at one time), whether
the hub, this stage's sender or an earlier one sent it (`Work::last_pts`, shared). The hub doesn't wait for that thread when it closes the stream:
it sees the close within its 100 ms wait, sends nothing more and ends, and the render
thread then lets go of the queue. A JPEG or PNG stream the stage can't take is drawn by
the hub from then on, with one warning, until the client subscribes again. Source and draft streams, an engine
without backends, and a stage that can't be had yet still draw on the hub's compositor
as described above, and the hub captures a scene's displays only while it draws a stream
of that scene itself.

The hub captures the displays, windows, webcams and capture cards the program mix and
each streamed scene show itself, so they show with no output running: once the engine has backends, it
runs the program stage's `RenderCaptures` (`runtime/captures.rs`) on a
`jstream-capture` thread of its own, started the first time a stream shows one and
stopped when the `jstream-preview` thread ends (its last stream gone), on the CPU path:
GPU capture frames come from the stage's capture backend on the context, and the hub
has none. The program's captures run only
while a stream the hub draws itself shows the program. A stream showing a capture
is due when one of the captures it shows took a new frame since its last picture
(`CaptureFrame::version`), so a still desktop costs no redraw. While an output runs, its stage
captures the same display again. The sizes these captures see go nowhere; `source.sizes`
reports the program stage's. A webcam or capture card opens once, so the two share it:
the engine wraps the backends' `VideoDevices` in `SharedVideoDevices`
(`runtime/devices.rs`), whose open of a device already open returns another reader of
the same stream. An open asking another format the device lists switches it in place,
for every reader (#1265): the stream closes and opens again in the new format, on the
CPU path when the device is there (even when the GPU view asks), its counters carried
on; when the new format doesn't open, it opens again in the old one on the CPU path
(not for MJPEG, which needs a decoder that open lacks), and when that fails too every
reader reports it lost. A format the device doesn't list never closes it; the open
shares it in the format it has. Each reader takes every frame that
arrives after it joined, once; the newest frame waits in the device's slot until every
reader has taken it or a newer one replaces it, and the last reader moves it out while
the others copy it, outside the lock. A read takes the device's lock with `try_lock`
and reads nothing when the other reader holds it, so the render thread never waits on
the preview thread; the frame is still there on its next tick. The device closes with
its last reader, and once it is lost every reader reports it and the next open opens it
afresh. Each reader's `stats` count from when it joined, so an output that joins a
webcam the preview opened reports only its own frames and drops in `stats.tick`. A
reader's skips are the frames it didn't get: those the device's stream replaced, and
those another reader took and a newer frame replaced before this one read. The
program stage on the GPU context opens through a second view of the same devices
(`VideoDevices::on_context`), which opens a device that isn't open yet on the
platform's GPU path, shares one open on the GPU path, and refuses one open on the CPU
path, which the program then shares through the CPU view, on CPU frames. The preview can't read GPU frames, so when it joins a
device open on the GPU path, the device is closed there and opened again on the CPU
backend in the same format, under its lock: the program's reader reads on, its
counters carried over, missing only the frames of the move, and the device stays on
the CPU path until it closes. One that doesn't open again is lost (`DeviceLost`) for
both, so each capture stops and opens it afresh later. While
the program stage reads a device the preview also shows, the reader that is not last
copies each frame; a run on a capture card at 1080p60 has not measured that copy. `video.snapshot` still draws every capture as nothing. A `scene.switch` republishes the render
snapshot, so the preview shows the transition onto the new program scene, then the
scene, with the same `rev` (the switch changes none). Not yet: video mixes other than
program, sources on their own, and the post-master stage, which come with the video mixes and the master chain.

Each H.264 session a stream opens, the hub's own or the program stage's, is metered in
`profile.get`'s `streams` (protocol 0.92) while it is open: the subscription hands the
stream the profiler's `StreamRegistry`, and the stream counts each picture its binary
queue took or refused (`SentCounts`), so its `frames_out` and `dropped` are what reached
the client's queue and what its keyframe gate dropped, beside the encoder's own drops.
Each stream's profile names the video encoder encoding it now and whether it is a
hardware one (`encoder`, `hardware`, protocol 0.185; `streams::encoder_of` reads
`StatsHandle::codec`, which follows a first-frame fallback), an output's too.
JPEG and PNG streams are not metered.

<a id="device-cameras"></a>
## Device cameras
<!-- @section
covers = ["crates/jstream-core/src/cameras.rs"]
depends_on = ["crates/jstream-protocol/README.md#binary-streams"]
-->

A `remote_camera` source shows a phone's or tablet's camera
([ADR-0283](../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)).
`Cameras` (`cameras.rs`, one per engine, on `Shared`) holds a feed for each such source a
device has sent to: its newest picture, its sound and which session feeds it.

- **Attach.** `camera.attach { source_id, audio_channels }` checks the source is a
  `remote_camera` and answers a fresh channel number and the `CameraFormat` its
  settings ask for (`jstream_sources::remote_camera_format`); with its `microphone` off,
  the feed takes no sound. One session feeds a source at a time: another session's
  attach takes it over, and the one it displaced gets `camera.detached` with the reason.
  `camera.detach`, the session's end, and the source's deletion (`Cameras::forget`)
  detach it.
- **Frames.** The session's binary frames (`Control::send_binary`, which the server
  calls for each binary WebSocket message) go to `Cameras::ingest`, which refuses any
  kind but `camera_video` and `camera_audio`, any picture codec but H.264, and a payload
  over `MAX_CAMERA_FRAME_BYTES`, and drops, without an error, a frame on a channel the
  session doesn't feed now (one taken over, say). A picture goes to the feed's
  `jstream-camera` decoder thread through a queue of 8; before the first keyframe, and
  after the queue fills, pictures are dropped until a keyframe, and a full queue emits
  `camera.keyframe` so the page sends one.
- **Decode.** The thread opens `Codecs::received_video_decoder` on the first keyframe
  and decodes each picture to NV12, stamped with the media clock's time when it
  decoded, and keeps the newest. A decode error drops the decoder and asks for a
  keyframe. A platform with no such decoder (Linux, for now) fails the source's capture
  with that problem, which `source.sizes` reports.
- **Picture.** The render thread opens the source's `CaptureSpec::Remote` on the capture
  path (`runtime/captures.rs`), which reads the feed's newest picture as a capture
  stream: nothing until a device first sends, then the last picture, kept when the
  device stops.
- **Sound.** Each `camera_audio` frame is 10 ms of 48 kHz 16-bit PCM pushed to the
  feed's `CameraSound`, stamped on the media clock as it arrives. The engine adds each
  `remote_camera` source's sound to the live sources' audio (`State::own_audio`), so it
  mixes as the source's own, with a strip in the mixer.
- **Camera controls**
  ([ADR-0289](../../docs/adr/0289-a-phone-cameras-controls-are-a-setting-of-its-source.md)).
  `camera.attach`'s answer carries the source's `camera_controls` setting
  (`jstream_sources::remote_camera_controls`), which the feed records as given. The
  feeding session's `camera.report_controls` (checked: at most 32 controls, each named
  once as a setting names one, `min` at most `max`, `step` at least 1) is kept on the
  feed and emitted as `camera.controls_changed` when it changed; `camera.controls`
  reads it. After every applied batch, undo and redo (`State::changed`),
  `Cameras::sync_controls` compares each fed source's setting with what its feed was
  last given and returns a `camera.apply_controls` for each that differs, which the
  engine emits. A feed that ends, or is taken over, with controls reported emits
  `camera.controls_changed` with none.

<a id="events"></a>
## Events
<!-- @section
covers = ["crates/jstream-core/src/events.rs"]
depends_on = ["crates/jstream-protocol/README.md#events"]
-->

Each `events()` call opens an independent subscription with an unbounded queue, so no
event is dropped ([jstream-control open question 1](../jstream-control/README.md#design)
covers backpressure). `jstream-server` drains its connections' subscriptions as events
arrive, however slowly a client reads, and bounds what it holds per connection itself
([jstream-server › Design](../jstream-server/README.md#design)). A batch emits
`state.changed {rev, client_id, request_id}`, and an output action emits one
`output.state_changed` per step. A gesture emits `live.changed`, at most 30 a second,
and `live.ended` when it ends (see *Live values*). Every subscription of every
session receives every event emitted after it opened, in the engine's order;
`state.changed` events therefore arrive in `rev` order with no gap. Subscribers are
woken after the engine's lock is released. A stream ends, after what it buffered, when
its session is dropped or when the engine goes away (its last handle and session);
an ended stream stays ended. Clients never see the internal show scene, so an event that
names it (`scene.keyframe_changed`, `timeline.changed`) or one of its timelines
(`timeline.cue_fired`) reaches no subscriber: `Subscribers::follow` keeps the show scene
and its timelines as each change and each plan leaves them, and `emit` drops such an
event. A change to its items is a change of the collection like any other, so its
`state.changed` is sent (the revision moved).

<a id="drop-counts"></a>
## Drop counts (`stats.tick`)
<!-- @section
covers = ["crates/jstream-core/src/drops.rs"]
-->

[R-RT-004](../../docs/RULES.md#R-RT-004) says overload drops are counted and reported in
`stats.tick`. The stages already count. The engine does not count a second time.
The `output.start` or preview stream (see [Preview streams](#preview-streams)) that
opens the program stage registers its sources (capture,
render, mixer inputs, mix bus) and starts a sampler thread, `jstream-stats`, that
calls [`Engine::emit_stats_tick`](src/engine.rs) about once a second. Each encoder
session registers its two sources (input and subscriber drops) when it opens, and each
output its own (muxer, stop drain, publish link) when it starts, so a tick sums every running
output. The sampler is not a real-time thread. Removing a source latches its last
totals so the next tick does not shrink. When the last output stops, the program
stage joins the sampler and emits one final tick, so the run's last drops are
reported when it stops (before `stopped`, or after `failed`). `seq` starts at 1.
Registering two sources for the same drop adds it twice.

A source reports running totals. The tick is the sum, so a client subtracts the previous
tick.

A mixer input's source also reports its own counters (`DropSource::audio_input`), so
`profile.get`'s `mixer` sums the inputs' underruns and drops, removed inputs' latched
with the rest (protocol 0.92).

What each stage contributes:

| Stage | Read from | Fields |
|---|---|---|
| Capture mailbox | the frames a stream replaced ([`CaptureStats::frames_skipped`](../jstream-platform/src/capture.rs)) beside a read that took no new frame (`Pace` in [`runtime/captures.rs`](src/runtime/captures.rs)), a device's once across its captures, published by the render thread | `capture_frames` |
| Render loop | ticks skipped to catch up with the media clock, and frames an output's or a virtual camera's readback missed, published by the render thread; a picture only preview streams take counts in `profile.get`'s `preview_skipped` instead, as no output missed it (#1690) | `render_ticks` |
| Mixer input | overrun and late frames, each input while it records | `audio_frames` |
| Mix bus | frames skipped when the mixer falls behind the clock | `audio_frames` |
| Encode ring | frames dropped for the GPU encoder sessions because a queued or encoding frame still holds every encode target, or because the GPU has not finished the conversions of two earlier ticks, one per such session, published by the render thread | `encode_frames` |
| Video encode session | input drops (`dropped_queue_full` + `dropped_encoder_busy`) | `encode_frames` |
| Audio encode session | the same input drops | `encode_blocks` |
| Encode subscriber queue | `subscriber_drops` | `output_packets` |
| Muxer | a packet the FLV tagger rejects | `output_packets` |
| Stop drain | packets still queued when a stop's drain deadline passes, or when a send fails while stopping, dropped by the output thread, or by the stop when it leaves that thread behind | `output_packets` |
| Publish link | tags the publish target dropped while its link was down (`LivePublish::dropped`; for RTMP, `ReconnectStats::dropped`), published by the output thread | `output_packets` |

A render tick that falls a whole period or more behind the clock is not drawn late:
the loop skips to the current tick, stamps the frame with it and counts the skipped
ticks in `render_ticks`, so video stays on the clock that stamps audio
([R-RT-004](../../docs/RULES.md#R-RT-004)). Both render-thread counters count base
ticks (1/30 s by default, 1/60 s when the collection opts into it), whatever the video mixes' rates: `render_ticks` counts every skipped
base tick, including ones on which no mix was due. The ticks a mix's first draw runs
over are the exception when nothing but preview pictures was drawn beside it on that
tick: no output had been owed a frame, so none was dropped, and the next tick is drawn
at the clock ([Runtime](#runtime), `Frames::only_primed`). The capture mailbox is read only on
ticks that draw, and a frame a capture replaced between two reads counts in
`capture_frames` only when a read beside it took no new frame, so the canvas repeated a
frame it could have shown. A capture faster than the canvas (a 60 fps webcam on a 30 fps
canvas), or than mixes that all have a divisor above 1, replaces frames no tick could
show, and those are not drops (#1555). Captures of one device in different formats read
the same frames, so a drop of the device counts once. There is no separate output queue in front of the network. Underruns, device gaps and
encoder gap-fill silence are not drops: the mixer plays silence for them, and the late
or overwritten frames are already in `audio_frames`. A late plugin block is the same
kind of audio drop ([ADR-0035](../../docs/adr/0035-clap-plugins-out-of-process.md));
the mixer does not count it yet, and when it does that total belongs in `audio_frames`.
The capture cell is a [`DropSnapshot`](src/drops.rs) (atomics only,
[R-RT-003](../../docs/RULES.md#R-RT-003)). Encode sessions and mixer handles are shared,
and their sources load the counters those handles expose. `drops` runs on the sampler
thread and must not call back into the engine. The fake capture generates a frame when
it is read, so it does not simulate mailbox skips.

<a id="engine-load"></a>
## Engine load (`stats.tick`'s `load`)
<!-- @section
covers = ["crates/jstream-core/src/load.rs"]
-->

Each tick also carries the engine's load (protocol 0.48; `load.rs`): the milliseconds
since the engine started, the program frames drawn so far, the process's CPU time and
the logical CPUs. The render thread counts each tick it composites into the
[`RenderHub`](src/runtime/render.rs) (one relaxed atomic add, R-RT-003), across every
run of the program stage, so the total only grows and stops while no output runs. A
skipped tick is not a frame. The CPU time comes from the
[`ProcessCpu`](../jstream-platform/src/process.rs) the host hands
[`Engine::set_process_cpu`](src/engine.rs); the sampler reads it before it takes the
collection lock. Without one, `cpu_ms` is left out. The GPU share (protocol 0.216)
comes the same way from the [`ProcessGpu`](../jstream-platform/src/process.rs) the host
hands [`Engine::set_process_gpu`](src/engine.rs), capped at 1000 thousandths; it is no
total but the reader's share since its previous reading, so each tick's covers the
interval since the last tick. Without one (every host but Windows today),
`gpu_permille` is left out.

While no output runs there is no sampler, so a host that wants ticks while idle calls
[`Engine::start_stats_heartbeat`](src/engine.rs): a `jstream-stats-idle` thread that
holds the engine weakly and emits a tick about once a second while no program stage's
`jstream-stats` thread runs, ending once the last engine handle is gone. The daemon and
the desktop app start it; tests and an embedding host call `emit_stats_tick` as before.

<a id="output-stats"></a>
## Output stats (`stats.tick`'s `outputs`)
<!-- @section
covers = ["crates/jstream-core/src/output_stats.rs"]
-->

Each tick also lists every running output's live stats (protocol 0.57;
`output_stats.rs`). The output thread counts each packet the muxer takes while the
publish link is `active` into its `SentCounters` (two relaxed atomic adds: the bytes, and a
frame for video), so a link that is down sends nothing and its tags count as the
link's drops instead. A link that came back but isn't stable yet is still
`reconnecting`: its packets reach the server, but they aren't counted as sent either.
A video frame handed over while the link isn't `active` also adds to a third counter,
which only the health reads (#994), so a flapping server stays `poor`. The link state
is the one the output thread's previous pass read, so a pass's packets count by the
link before it changed, in both directions: every packet of the pass in which the link
drops, video and audio, counts as sent, and the video frame of the pass in which it
becomes `active` again counts as lost, though it reached the server. `output.start` registers an `OutputMeter` for the run once it is
armed, with its uptime counted from when the engine received the `output.start`
(before the start waits for an earlier one, opens the destination and starts the
program stage), whose read gathers those counts with the output's drops: its video encode
session's queue-full and busy drops counted from when the meter was armed (a shared
session may have dropped frames for an earlier output), and the video subscriber's
losses, for `dropped_frames`; the audio subscriber's losses, the output thread's own
drops and the publish link's, for `dropped_packets`. The meters are on their own lock,
which the stats thread takes after the drop ledger and before the collection lock, and
never with it. Each meter keeps the samples of the last ten seconds: `kbps` is the
bytes since the newest sample at least four seconds old (`RATE_WINDOW`, or the oldest
kept while the run is younger) over the time between them, so a keyframe's burst
doesn't swing a steady stream's rate (#1693), and `health` compares the
newest sample with the one at the window's start (`waiting` until a video frame was
sent, `good` with nothing new lost, `poor` with 2% or more of the video frames lost,
`fair` otherwise). Lost video frames there are the `dropped_frames` and the frames
handed over while the link isn't `active`, so an outage keeps the output `poor` until it leaves the window, not
just while it reconnects. Under the collection lock the engine then makes an output that is
`reconnecting` `poor`. The stop drops the meter with the output's drop guard, so the
next tick leaves the output out. A virtual camera output has no meter yet.

<a id="audio-routing"></a>
## Audio routing (`meters.tick`)
<!-- @section
covers = ["crates/jstream-core/src/audio.rs", "crates/jstream-core/src/activity.rs", "crates/jstream-core/src/filters.rs"]
depends_on = ["crates/jstream-protocol/README.md#audio"]
-->

[ADR-0028](../../docs/adr/0028-audio-model-v2.md)'s mixer lives in the program stage,
so the collection's audio reaches it only while an output runs. When the program
stage opens, it hands the engine its mixer's controls (`MixerControl`, the master's
`BusControl`) and the master meters, and the engine routes the collection into it
(`audio.rs`); when the stage stops, it detaches them again. Each attach is numbered,
so a stage that stops after another has opened detaches only its own. After every
applied batch, undo and redo, and on attach and collection load, `AudioRouting::sync`
brings the mixer in line with the collection under the collection lock:
- each bus other than the master gets a mixer bus (`MixerControl::add_bus`), and a
  mixer bus whose collection bus is gone is removed; a bus the mixer refuses to add or
  remove is retried on the next sync (a refused add is logged). The mixer has a slot
  for every bus a collection can hold: `audio.rs` asserts at compile time that
  `jstream_audio::MAX_BUSES` equals `jstream_protocol::MAX_BUSES`;
- every bus's fader and mute, the master's on `Mixer::bus`;
- for each source with a mixer input, its fader and a send into each mixer bus as the
  collection's sends say, removing the others. A `muted` source keeps its sends at
  silence, so its post-fader meter still reads, as ADR-0028's mute requires, and its
  input is silenced as a key (`set_key_silenced`), so a compressor keyed on it ducks
  nothing while it is muted. A source
  whose audio is off has no input, since the program stage closes it; until it has,
  the routing mutes it and leaves it out of `meters.tick`. The
  inputs are the ones the program stage's audio sources thread lists in `Routed` as it
  opens and closes them (see *Audio sources*); it removes them from the mixer itself.
  An input it opened since the last sync is routed on the next `meters.tick` at the
  latest, and stays muted until then. Every control is a few atomics, so a sync never
  waits on the mixer thread ([R-RT-003](../../docs/RULES.md#R-RT-003)), and the
  `Routed` lock is the last one taken. The program stage's microphone and desktop
  inputs are not sources and keep sending to the master at unity.
- each such input's activity gain (`activity.rs`, ADR-0028's "shown"): 1 for a source
  that follows `always`; for a `when_shown` one, `min(1, Σ w)` over the roots that
  reach it through visible items (at the keyframe a placed scene is switched to,
  [Keyframe tracks](#keyframe-tracks)) and nested scene sources whose audio is on, into
  scenes whose `include_audio` option is on
  ([ADR-0089](../../docs/adr/0089-scene-options-and-nested-audio.md)). The roots are the
  program scene (weight 1, whatever its own `include_audio`), the internal show scene
  (weight 1), whose overlays are drawn over program and so are heard as program is
  (ADR-0210 decision 12), and every nested scene
  source whose audio is on, whose scene's `include_audio` is on, and that follows
  `always` (weight 1 each). The mixer applies it after the input's fader and
  meter, scaling every send, and ramps to it over one block, so a cut never clicks
  and the meter still reads a source that is off program. `scene.switch` and a batch
  that moves program sync too, after program is reconciled;
- the bus scopes (#362): every bus a source's settings refer to (a `waveform` or
  `spectrum` drawing it), or an item's or keyframe override's `audio` motion modifier,
  a channel's `audio` input or a value binding's hears (`heard_by_motion`, ADR-0100 and
  ADR-0206), keeps a scope in the engine's `AudioScopes`, and the others
  are dropped (`AudioScopes::retain`). The live sources do this before they queue the
  edit's builds, and the sync again: a source drawing a new bus then finds its scope,
  and one still being built from settings from before the edit can't make a dropped
  scope again (#701). The list of mixer buses that feed them (the
  master's `BusControl` for `master`, else the bus's own; a bus the mixer doesn't hold
  yet is left out) goes to the mixer thread as an immutable `ScopeTaps` list through
  `arc-swap`, stored only when it changed. The mixer thread loads it without a lock
  after each block, pushes `Mixer::bus_block` of each into its scope, and hands a list
  it replaces, and its last one when it stops, to the collector, since it may hold a
  scope's last reference ([R-RT-003](../../docs/RULES.md#R-RT-003)). The program
  stage makes the list and hands it to the engine with the mixer's controls;
- the monitors: every bus with a monitor, on the mixer bus the routing holds for it,
  goes to the program stage's audio sources thread, which plays it (see *Bus
  monitors*);
- the source scopes (#459): every source a `waveform` or `spectrum` draws through its
  `audio_source` (`jstream_sources::drawn_source`), or an `audio` motion modifier,
  channel input or value binding hears through its own, keeps a scope too
  (`AudioScopes::retain_sources`), listed in the same `ScopeTaps` after the buses. It
  is fed from the source's mixer input (`Mixer::input_block`: after its filters,
  fader, mute and activity gain, before its sends, the point ADR-0028 gives a
  sidechain key, so what the audience hears from that source) while the source is
  unmuted, its audio on and its input open, and silence otherwise (the mixer thread
  pushes a block of zeros, kept from its start), so a muted, off or not yet playing
  source draws silence at once. A source's mute silences its sends, not its input, so
  the routing turns it into silence here. The graph refuses a source that produces no
  audio, a `scene` source among them (it has no channel of its own), and a drawn
  source's delete until `delete.plan` clears the reference;
- the master stage's audio chain on the mixer's master chain (`MixerControl::master`),
  which runs on every bus that feeds an output, and each running output tap's chain
  (below), with `filters::Chain::apply`: a filter whose kind and position are
  unchanged is updated in place, anything else rebuilds the chain. A filter the mixer
  refuses to add is bypassed, and new settings it refuses leave the filter on its old
  ones until the next routing sync tries again; each refusal is logged at `warn`. A
  CLAP filter on either goes on its host's block once the program stage's thread lists
  it ready (see *Audio sources*), bypassed until then, and a new tap for an output
  that already has one queues the old tap's removal first, so a block never feeds two
  taps; while the mixer hasn't taken that removal, the new tap's CLAP filters wait.
  A master CLAP filter runs one host per bus that feeds an output
  ([ADR-0086](../../docs/adr/0086-master-clap-filter-one-host-per-output-bus.md)): the
  master bus's copy on the filter's own host, and each other bus a running tap reads
  on hosts of that bus's own, which the routing names to the same thread
  (`RoutedChains::buses`) and puts on that bus's copy with
  `FilterControl::set_bus_host` once both the bus's host and the master bus's filter
  are ready and the master chain has no removal pending. Until then, and once the bus
  feeds no output, the copy passes the bus's dry signal at the filter's latency. A host
  whose latency differs from the master bus's is refused, logged once per block, and
  the copy stays dry. Every host gets the filter's settings; each keeps its own state.

An output whose audio chain holds a filter, even a disabled one
([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)), or that
carries a bus other than the master (`output.set_audio_buses`, protocol 0.59), gets an
output tap on its bus when it starts (`Engine::add_output_tap`), and its own audio
encode fed from the tap's blocks, stamped earlier by its chain's latency. The graph
refuses to move a running output to another bus, so the bus its tap reads can't be
deleted while it runs. Its video
still shares a session as *Encoder profiles* says. The other outputs on its video
session (the same video mix and encoder profile) share one audio encode of the master
bus, opened when the first of them starts; each video session has its own. The tap is
removed when the output stops; a chain added to a running output takes effect at its
next start, while edits to an existing tap's chain apply
live.

The `jstream-stats` sampler also emits `meters.tick` on each of its 100 ms wakes: a
reading of every routed source's meter (if its audio is on) and every bus's, peak (held since the last
reading) and RMS, linear per channel. The master adds its true peak and BS.1770
loudness, which the mixer thread measures on every block it mixes (`MasterMetering`,
whose meters are built before the thread starts, since the loudness meter allocates,
and never allocate after) and publishes through atomics (`MasterMeters`). An
`audio.reset_loudness` sets a flag the mixer thread reads before its next block, which
restarts the integrated loudness. With no program stage running, no `meters.tick` is
emitted and `audio.reset_loudness` does nothing. A page granted a bus reads the buses'
meters too (`page_levels`), without restarting the held peaks, so `meters.tick` still
sees every peak.

<a id="outputs"></a>
## Outputs
<!-- @section
covers = ["crates/jstream-core/src/outputs.rs", "crates/jstream-core/src/cast.rs", "crates/jstream-core/src/youtube.rs", "crates/jstream-core/src/runtime/pipeline.rs", "crates/jstream-core/src/runtime/publish.rs", "crates/jstream-core/src/runtime/sink.rs", "crates/jstream-core/src/runtime/vcam.rs"]
depends_on = ["crates/jstream-protocol/README.md#outputs"]
-->

An output's configuration is collection state (`output.create`, `output.set_target`,
`output.set_path`, `output.delete`, kept by `jstream-graph`); a running output keeps the
target or file it started with, and a changed one applies from its next start; whether
it runs is runtime state, which never changes `rev`. After each applied batch the runtime states follow the collection: a
created output starts `stopped`, and a deleted one is forgotten. The graph refuses to
delete a running output or move one to another bus (`invalid_argument`), so the batch
passes it the running set.
A host can also declare an output with `Engine::with_output(id)`, outside the
collection: it starts `stopped`, has no target and stays known whatever the collection
holds. A live host reads a collection output's target with `output_kind` when its
publish opener runs, as `jstream-daemon` does on Windows
([jstream-daemon › Design](../../apps/jstream-daemon/README.md#design)). A recording output
(`OutputKind::Record`) never calls the opener or takes a one-shot target. A folder
recording output (`folder`, [ADR-0262](../../docs/adr/0262-a-recording-output-records-into-a-folder.md))
names its file when its start opens, outside the engine's locks (`src/recordings.rs`
and `jstream_outputs::record::new_recording_in`): it makes the folder, then takes the
first free `JStream_<date>_<time>.mp4` there in the machine's local time, with `_2`,
`_3`, … when the name or its `.part` name is taken, and logs the path at `info`. An
empty folder is the engine's own, which the host names with `with_recordings_folder`;
an engine without one, or a folder that is not absolute on this machine, fails the
start with `action_failed` before the output goes `starting`, and a folder that can't
be made or written fails it after. The running pipeline keeps the file it records to
(`Running::recording`, by its finished name), so `output.status` reports it as
`recording_file` while the output runs and the `active` `output.state_changed` names it
too; a `record` output's status also carries the engine's own folder,
`recordings_folder`, when the host named one (protocol 0.201).

**Why an output failed.** Every path that settles `failed` with a cause goes through
`fail_output`, which keeps the cause in `Outputs` (`Outputs::fail`, cut to
`MAX_OUTPUT_FAILURE_CHARS` with `…`) and puts it in the `failed` `output.state_changed`'s
`reason`: the pipeline's fatal error for a running output (`publish_failed`: a publish
error, a recording's write failure, a cast its device ended), and the error a failed
start returns as `action_failed` (`abandon_start`). `output.status` repeats it while the
output stays `failed`; any other state clears it. A teardown that unwinds settles
`failed` with no reason (protocol 0.217,
[ADR-0296](../../docs/adr/0296-an-output-failure-reason-is-marked-as-remote-text-by-its-description.md)).

**Stream keys.** `with_key_store` injects the OS credential store
(`jstream_platform::StreamKeyStore`). `output.set_key` checks that the output is in the
collection (`not_found`), then the key's shape (`invalid_argument`, field `key`: empty,
over 1024 bytes, or with whitespace, control or non-ASCII characters), then stores it
under the output ID with no engine lock held. `output.clear_key` removes it and succeeds
when there is none, even for an output no longer in the collection. With no store, or when
the store refuses, both fail with `action_failed`. A key is bound to its server (#343):
under the collection lock, an applied batch, undo or redo marks every output it deleted
or whose `OutputKind::key_server` it changed in `State::stale_keys`; once the lock is
released the engine removes those keys from the store and unmarks each one removed.
`output.start` refuses a marked output with `action_failed`, so a start that begins
after the batch never reads the old key for the new server. A start that checked the
key just before the batch is covered by `Engine::output_kind`: until the start settles
it answers the kind the start checked (kept in its `Pending`), so a host's opener reads
that server, never the new one with the old key. For the same reason `output.set_key`
fails with `action_failed` while that output's start is opening: a key sent for the new
server then can't be read with the old one. A store that refuses
leaves the output marked (the batch still succeeds, and a warning is logged) until an
`output.set_key` or `output.clear_key` succeeds. The key is write-only
([R-SEC-001](../../docs/RULES.md#R-SEC-001)): every reason is fixed text, nothing logs
the call's arguments, and no response, event or query carries it. The crate-root test
`secrets_are_redacted` sets a key and checks the reply, `state.get`, `output.list`,
`output.status`, the events, every span and event the engine traces, and the audit
entries.

**Encoder profiles.** An output's `encoder_profile` (collection state, set with
`output.set_encoder`) picks the encoding its next start opens, or the protocol's
`EncoderProfile::DEFAULT` when it has none. A recording output with none takes the
encoding the last recording started with instead (ADR-0262), which
`with_last_recording_file` keeps in the host's file: each recording that becomes
active saves its encoding there when it changed, and the engine reads it at startup. Running outputs share an encoder session
when they have the same key: the video mix (or none, for the program at the canvas
size and base rate), its resolution and rate, and the profile ID and its settings, all
as they were at start. An output with its own video chain (`Output::has_video_chain`:
a filter on it, even a disabled one) adds its ID to the key, so its session and its
drawn frame are its own and it shares with no one, which `output.status` reports as
`dedicated`. A chain added to a running output that started without one takes effect at
its next start; edits to a chain it started with apply live. So `encoder.update`, `output.set_encoder`, a mix's new
resolution or rate, or `output.set_video_mix` on a running output changes nothing until
it restarts, and an
output started after the update opens a session of its own rather than joining one
with stale settings. `output.status` reports, per running output, the profile, the
other outputs on the same session, whether its video encoder is a hardware one
(read from `VideoSession::codec`, so a hardware encoder that fell back to software at
its first frame reports software) and whether the session is `dedicated` to it, plus
the video sessions and hardware sessions open
([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)); it does not
guess a hardware cap. Instead, while any running output holds a hardware video
session, a new video session opens with `require` in place of `prefer` (`avoid` stays
software), so a refusal can't fall back to software. That refusal fails the start with
`hardware_session_limit`, naming the outputs that hold hardware sessions and keeping the
encoder's message (0.44, `StartError`; ADR-0080 §3, #443). This holds only for a codec
the platform lists a hardware encoder for, or when it can't list them: a held session
can't be what refuses a codec the machine has no hardware encoder for (HEVC or AV1 on
many GPUs), so that session opens with its own preference, `prefer` falls back, and a
failure stays `action_failed` with what the machine lacks. An output that is stopping,
or failed and is being joined, still holds its hardware session until that join ends
(`Gate::drain`, then `drained`), so a start in that window counts it and names it
among the holders, rather than falling back on a cap that is still full while another
output keeps the program stage up (#834). The codec list is read only while a hardware
session is held. An output that joins an
open session opens nothing, so it is never refused. With no hardware session open,
`prefer` still falls back to software when hardware refuses (ADR-0031). Before either
answer stands, a new video session that wanted a hardware encoder and got none, a
refusal or a software one, takes back the hardware sessions preview streams hold, if
any do, and opens once more ([Preview streams](#preview-streams)); `output.status`
counts those preview sessions with the outputs' until then. A new video
session that `prefer` opens in software, because the machine lists no hardware encoder
for the codec or the listed one refused the session at configure, logs a warning
naming the output it opens for, the encoder and why (`why_software`; #443 case 1), so
the fallback is never silent; `output.status` reports `hardware` false. A hardware
encoder that takes the session and then refuses its first frame no longer falls back
either (its fallback is `prefer`'s only), but that comes after `output.start` has
answered: the output settles `failed` with the encoder's reason, not this code. With
no hardware session held, a `prefer` hardware encoder that refuses its first frame
falls back to software on the platform (#443 case 3). Each output on that session
then logs a warning naming itself and both encoders when its output thread gets its
first video packet (`warn_fallback`, reading `Subscription::codec`; #965), beside the
platform's warning with the refusal.

**Video mixes.** The render thread keeps one frame per video mix the running sessions
are fed from, each at its session's size, and counts base ticks (1/30 s by default, 1/60 s when the collection opts into it, ADR-0119). On a tick it
composites only the mixes due on it (every `fps_divisor`th tick, counted from the last
one it drew, so a tick an overrun skips delays a mix but can't starve it), all in one
GPU frame, and pushes each due frame to that mix's sessions; a tick with nothing due
draws nothing. A mix's session is opened at the mix's resolution with a frame period
of `fps_divisor` base ticks, so its timestamps and keyframe interval follow its rate.
A running output follows its mix's `input` live: the frame is drawn from the scene the
render snapshot gives the mix on that tick, so a changed input (or a `scene.switch`,
for a `program` mix) shows from the next frame. A mix deleted while an output still
renders it (pointed elsewhere, then deleted, while running) draws the program until
the output restarts. The render thread keeps every display and window that the
program or any mix shows captured (`Shot::captures`), not only those of the mixes due
on a tick, so a mix's captures are already running when it next draws.

**YouTube.** `with_youtube(YoutubeSetup)` gives the engine a Google OAuth client
(JStream's built-in one, empty for now, or a developer's override; without one
YouTube's API features are off), the HTTPS
transport and an `OAuthTokenStore` (`youtube.rs`,
[ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md)). JStream holds one
account: its refresh token sits under the fixed account ID `TOKEN_ACCOUNT`
(`youtube`), which names no person, so no email ends up in a credential's name. A
token found there at setup signs the engine in.
- `youtube.sign_in` binds `jstream-youtube`'s loopback redirect, asks
  `OAuthClient::authorize` for `Scope::Manage` alone (one consent screen, ADR-0041 §4, kept by ADR-0058),
  answers the consent URL and emits `signing_in`. A thread waits for the redirect (up
  to `SIGN_IN_TIMEOUT`, 5 minutes), exchanges the code, stores the refresh token and
  emits `signed_in`; a declined or timed-out sign-in goes back to the state before it.
  A second `sign_in` while one waits answers the same URL, and a finished sign-in that
  replaces an account revokes the replaced account's token (best effort).
  `youtube.sign_out` waits for a Live API call in flight, clears the store (its
  failure is `action_failed` and changes nothing), abandons a waiting sign-in, emits
  `signed_out`, then revokes the token at Google, logging a failure. An abandoned sign-in's thread doesn't exchange a code that arrives later,
  and revokes the token of one already exchanged.
- Each Live API call runs on the one `LiveClient` under its own mutex, so YouTube
  calls run one at a time; a rotated refresh token is stored before the client's mutex
  is released, so a sign-out or sign-in waiting for it never leaves an older token
  behind. A refresh
  Google refuses (`SignInRequired`) drops the client and the stored token and emits
  `signed_out`. `jstream-youtube` errors become `action_failed`, prefixed "YouTube's
  API quota is used up" for quota reasons (ADR-0041 §5, kept by ADR-0058); none carries a token.
- **Quota** (ADR-0041 §5). Each call is charged to the day's estimate before it is
  sent, at YouTube's published unit costs: 1 for a read (a list, the ingest's two
  reads, a health or audience read) and 50 for a write (`create_broadcast`,
  `transition_broadcast`, `bind_broadcast`, which is 101 when it creates the stream
  first). The day is assumed to have `DAILY_QUOTA` (10,000) units, or what
  `YoutubeSetup::with_daily_quota` says. The estimate starts again at midnight
  Pacific Time, which the engine takes as UTC−8 all year, so in daylight time its day
  starts an hour after YouTube's. A call YouTube refuses for quota marks the day
  exhausted.
- An output whose target is `youtube { broadcast_id }` needs a signed-in client, which
  `output.start` checks before `starting` (`action_failed` otherwise, no event). In
  the start's open step, outside the locks, the engine reads the broadcast's bound
  stream and that stream's `rtmps://` ingest address and key, then connects to it
  with `connect_rtmp`; the host's publish target and opener are not used. A broadcast
  with no bound stream fails the start with a reason naming `youtube.bind_broadcast`.
  The key goes only to the connection ([R-SEC-001](../../docs/RULES.md#R-SEC-001)),
  and to the setup's secret hook when the host gives one, for its crash reports'
  redaction (#353).
- Once such an output is `active`, its own `jstream-youtube-health` thread reads the
  stream's health every `HEALTH_INTERVAL` (15 s, one quota unit each) and emits
  `youtube.health_changed` on the first reading and whenever the status, rating or
  issues change. The same thread reads the broadcast's audience (`videos.list`, one
  unit) every `STATS_INTERVAL` (60 s), every `STATS_SLOWDOWN` (5) intervals while
  less than a fifth of the day's quota is left, and not at all below a tenth (or with a
  daily quota of 0), and
  emits `youtube.stats` on the first reading and whenever the viewers, likes or views
  change; the last reading is what the `youtube.stats` query lists. While signed out,
  or once the day is exhausted, it skips both reads, so the actions keep what quota is
  left. It ends when the output stops, fails or the engine goes away, and its
  reading goes with it.
  Issue text is cut to 512 characters with control characters replaced.
  The engine does not poll chat yet, so ADR-0041 §3's chat rate and §5's slowing of
  chat polling after stats come with that.

**Placeholder.** With no backends, the actions only move a state machine, as
`jstream-control`'s mock does. The protocol defines an action's response as "accepted"
and reports progress as events, so that is what the engine does:
- `output.start` on a `stopped` or `failed` output emits `starting` then `active` and
  answers `{"kind":"action"}`; `output.stop` on any other state emits `stopping` then
  `stopped`.
- Starting a running output, or stopping one that isn't, fails with `action_failed`
  (an accepted action that can't be carried out); an unknown output with `not_found`.

The placeholder stays so clients that already drive start/stop/status against the mock
keep working when the host has not injected media.

**Pipeline.** `with_backends` plus a publish target makes `output.start` launch
threads instead. The target is either one-shot, set with `with_publish` and consumed
by the next start, or an opener (`OpenPublish`, set with `with_publish_opener`) that
every start calls when no one-shot target is waiting. A live host uses the opener
with `connect_rtmp`: each start connects anew, so the output can start again after a
stop or a failure, and no session sits idle before the start. The opener runs after
`starting`, outside the collection lock and the pipeline gate, before any device
opens; its error fails the start like a launch failure (`failed`, then
`action_failed` with `opening the publish target: <reason>`), and the opener is kept.
An opener builds its own errors with `PublishError::new`.
Its error text must not carry a stream key
([R-SEC-001](../../docs/RULES.md#R-SEC-001)); `connect_rtmp`'s does not. Starts run one at a time (a second waits for the first to settle; a stop never
waits for a start). The call checks the output is idle,
takes the publish target, records an in-flight generation, emits `starting`, and
drops the collection lock before it opens devices or joins anything. When no other
output is running and no preview stream holds the program stage, it opens the stage and waits,
up to 10 s, for the render thread to open its compositor (on the platform's GPU
context, or without one on a hardware adapter first and the software adapter as the
fallback; see [Runtime](#runtime)); that bound only
keeps a stuck adapter from blocking the call, and the GPU tests raise it because
lavapipe can open slower than that on a loaded CI runner. When others are running it shares
theirs. It then gets the encoder session for its key (opening one if no running
output has it), opens its sink, subscribes to the session and starts its output
thread, and returns once that thread has started the sink. Success emits `active`.
Failure emits `failed` and `action_failed` (`hardware_session_limit` when a new
hardware session is refused, as above), and drops a one-shot publish target so
the host sets another before retrying (an opener is kept); the other outputs keep
running. `output.stop` on an `active` output emits `stopping`, drops its pipeline
outside the lock (the program stage and an encoder session stop with the last output
on them, the stage only once no preview stream holds it either) (its drop sets the stop flag and joins the threads; the output
thread's drain, and the wait for it, are bounded, see the RTMP paragraph below), then emits
`stopped`. `output.stop` during the in-flight start cancels that generation, emits
`stopping`, waits until the start has dropped whatever it opened, then emits
`stopped`. The start then answers `action_failed` and does not emit `active`. The
publish target (one-shot or opened) is dropped on that path too.

**Recording.** When the collection's output is a `Record { path, container: mp4 }`,
the start sends the encoded packets to a file instead of a publish target
(`runtime/sink.rs`): the output thread muxes fragmented MP4 with
`jstream-outputs`' `Recorder`, which writes `<path>.part`, syncs each fragment (one
per keyframe, every two seconds) and renames the file to `path` when the output
stops. The file is opened in `launch`, after the devices and encoders and before the
threads, so a path that can't be recorded to (one not absolute on this machine, an existing
file or `.part`, a missing directory) fails the start with `action_failed` and `opening the recording: <reason>`.
Until the start has succeeded, the recording is provisional: a start that fails
after opening the file removes the `.part` file, so it doesn't block the next start.
The init segment is written with the first video keyframe, whose parameter sets give
its `avcC` the encoder's own decoder configuration.
Once `active`, the `.part` file is kept whatever happens: a write error (a full disk
among them) settles `failed` and leaves it readable up to its last fragment, and a
failed rename at stop is logged with the `.part` path. A packet the muxer rejects is
dropped and counted in `output_packets`. Disk writes run on the output thread and
may block; the encoder subscriber queues absorb that and drop when full, without
holding up a stream on the same session.

**Video codecs.** The encoder profile's video codec picks the encoder and the FLV
track (`video_codec` in `runtime/pipeline.rs`, `runtime/sink.rs`). H.264 goes in legacy
FLV tags and HEVC and AV1 in enhanced RTMP tags, named by FourCC. A recording takes all
three, in MP4 under `avc1`, `hvc1` or `av01`. For every codec the muxers take the decoder
configuration (the AVC sequence header, the enhanced `SequenceStart`, MP4's `avcC`,
`hvcC` or `av1C`) from the first keyframe, which every real encoder sends with
its parameter sets in-band. A configuration made up ahead of it would not match the
stream: a stand-in Baseline 3.0 SPS with no frame size made Windows refuse the
recordings and YouTube drop the publish. Only the fake encoder sends a bare first
H.264 keyframe; until the muxer has a decoder configuration, such a keyframe gets
stand-in parameter sets in front (`with_parameter_sets`). A later one goes out as it
is, since a stand-in SPS would replace the encoder's own, which shares its id. The
protocol's `VideoCodec` names H.264, HEVC and AV1 (the last two since 0.41), and each
maps to the platform codec of the same name. The open decides
whether a video encoder is there. When it fails (`video_open_failure`), a missing
component keeps the platform's own error and its remedy: a VA-API driver package, or
the OpenH264 download ([ADR-0060](../../docs/adr/0060-linux-platform-support.md) §6).
Otherwise `check_video_encoder` reads the platform's `codecs.list()`, and if no
encoder there fits the profile, the start fails naming what the machine lacks:
`this machine has no AV1 encoder`, or no hardware one for `hardware: require`, or no
software one for `avoid`, and the open's own error goes to the log at `warn`, so a list
that disagrees with the open still shows the real cause. When the list explains
nothing, or can't be read, the open's own error stands. A profile's codec is collection
state, valid on any machine, so this is only consulted at a failed start, never at the
edit, and an encoder the list leaves out still opens.

**Virtual camera.** `with_backends` takes the backends' `VcamSink` out and keeps it for
the engine's life. When the collection's output is `VirtualCam`, the start takes that
sink and joins the program stage like any output (opening it when no other output
runs), but with no encoder session (`launch_vcam`, `runtime/vcam.rs`). With no sink it
fails with `action_failed` before `starting`: `this engine has no virtual camera`, or
`the virtual camera is in use by another output` when another `VirtualCam` output has
it. It starts the camera at the canvas size the collection has then, as BGRA8 at
1/30 s (a refusal fails the start with `starting the virtual camera: <reason>`), hands
the render thread a tap, and starts the output's camera thread, `jstream-vcam`. The
tap and that thread share only the output's stop flag and two bounded channels, never
a lock ([R-RT-003](../../docs/RULES.md#R-RT-003)). On each camera tick (every base tick
at 30 fps, every second base tick at 60) the tap copies the
program frame (RGBA) into a buffer the camera thread handed back and sends it (a
camera with its own video chain is fed a program frame of its own, drawn through that
chain, which the render thread holds for it as it holds the shared one),
without blocking: with a frame still waiting, it drops this one and counts it in
`output_stats`' output drops. The camera thread converts each frame to BGRA at the
canvas size (as is when the program frame is the canvas size, otherwise fitted inside
it, centred, by nearest neighbour, with black bars: when the canvas changed after the
program stage opened, or has an odd edge, which the stage rounds down to even), publishes it and hands the
buffer back. It runs beside streams and recordings on the same program frame, and
`output_stats` counts no encoder input for it. A publish error fails that output
alone, through its own failure line; the others keep running. Once the camera thread
ends (a stop, or a failed publish) it stops the camera and returns the sink to the
engine, as a start that fails does, so the next start finds it. A stop sets the flag
and waits for that as it waits for any output thread (`STOP_DRAIN` plus the grace);
the render thread never waits on it, and the tap leaves on its next tick, to the
collector. A canvas resize applies from the next start. The daemon's backends don't
carry `WindowsVcam` yet; that wiring is the daemon's.

**Cast.** A `cast` output ([ADR-0282](../../docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md))
plays the program on a Google Cast device on the local network (`src/cast.rs`). The
`cast.devices` query answers what the latest scan found, and starts a scan on its own
thread (`jstream-cast-scan`, 3 s of mDNS answers through `jstream_outputs::cast::discover`)
when none started in the last 10 s, so the engine asks the network only while a client
reads the list ([ADR-0281](../../docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md)
§6); `cast.devices_changed` goes out when the scan ends. `output.start` refuses a cast
whose profile isn't H.264 with `action_failed` (ADR-0282 §3), and a cast with no profile
of its own encodes with `cast::DEFAULT_PROFILE`, H.264 at a constant 8 Mbps with a
keyframe every 2 s (ADR-0292). The start's open step, outside the engine's locks, finds the device by its ID
within 3 s, starts the media server on the local address toward it and opens the
control channel (`jstream_outputs::cast`); a device that doesn't answer, or a channel
that doesn't open, fails the start with `action_failed`. The output thread muxes into
the shared live HLS window (`CastSink`, `runtime/sink.rs`): a segment per video keyframe,
and once it holds a full playlist (four) the device is told to load the stream. A cast that ends on the
device's side (`jstream_cast::session::EndReason`) fails the output with the reason
`cast::end_reason` words, as a failed publish does; a stop ends the playlist, stops the
receiver app and closes the server. `output.status` reports a cast as `cleartext`, since
the device fetches the stream over plain HTTP. The scan and the opener are functions
the engine holds, which the tests replace with fakes (`tests/cpu_pipeline/cast.rs`).

Once the pipeline is `active`, a fatal error on any pipeline thread is sent on a
channel: a `send_tag` or `poll` failure, a recording write failure, an encoder stream that ends before the
pipeline was told to stop (the encoder failed, or its session closed), and the
render and mixer failures below. A render or mixer failure goes to every output on
the program stage; an output's own failure (its sink, its encoder session) only to the
outputs it reaches.
A watcher the control thread started settles `failed`, emits `output.state_changed`,
and drops the output's pipeline; the last output to go stops the render and mixer
threads. The watcher holds weak
pointers between messages, so it does not keep the engine alive: dropping
the last engine handle and its sessions joins the pipeline. `output_stats` is then
empty. `failed` counts as idle, and a later start needs a new one-shot target or an opener. That
start waits until a failed program stage has finished joining, so the new devices do
not overlap the old teardown; it never joins a program stage that has failed. A stage that
has not failed is not waited on, even while a failed output's teardown still holds it: an
output's own failure (a publish error, say) leaves the stage up until that output's
pipeline lets go of it last, and a start in that window shares it. The same holds when a
start fails after `launch` returned threads (a failure reported before `active`, or
the watcher not starting): `failed` is emitted, and the next start waits until that
pipeline has joined. A stop's join that takes the program stage down also holds off
a start of another output; one that leaves it running does not. The
wait also ends if that teardown panics, so a later start is not left waiting on a
join that already unwound. If the teardown panics during `output.stop`, the output
settles `failed` instead of staying `stopping`, and the panic reaches the caller. A
`finish` or send error, or an encoder stream ending, while a stop is tearing the
session down is not a second failure.

A lost connection is not fatal. After each pass the output thread reads the publish
target's `LivePublish::link_state` (`Active` unless the target can lose its link,
which `RecordingPublish` cannot) and sends a message on the same channel when it
changes: `Active` to `Reconnecting`, and back. The watcher settles and emits
`reconnecting`, then `active`, only while the output is still its pipeline's and in
the state the change starts from, so a stop that has already taken the pipeline wins.
A change reported before the start settles is emitted right after `active`. While
the link is down, the pipeline keeps running and the output thread keeps sending: the
target drops each tag and counts it (`LivePublish::dropped`, in `output_packets`)
instead of waiting, and the attempt runs on a thread of its own. After a session drops
again soon after reconnecting, the next one stays `reconnecting` for its first 30 s
while its tags are sent, so a server that keeps accepting and dropping the stream
doesn't read as live. Giving up
(`RtmpError::ReconnectGaveUp`) fails the next `send_tag` or `poll`, which settles
`failed` from `reconnecting` as from `active`. `output.stop` while reconnecting
emits `stopping` and `stopped` as from `active`.

The render thread reads the capture mailbox of each capture the render snapshot places
(see [Runtime](#runtime)), composites the program mix of the render snapshot (see
*Snapshots*) at 30 frames per second, repeats a capture's last frame when its mailbox
is empty, and hands each mix's composite to the encoder sessions it feeds in the kind
each takes: converted to NV12 in one of the platform's encode targets for a session on
the GPU path, read back for the others, in NV12 when every consumer of the mix is a
session opened in NV12 and in RGBA8 otherwise (see [Runtime](#runtime)). Without the
platform's GPU context it opens its compositor on a hardware adapter when the machine
has one, and on the software adapter otherwise (`OpenOptions::hardware`): on WARP a
720p program ran at about 10 fps (#433). It draws at the canvas size the collection has when the
program stage opens, rounded down to even sizes for NV12 (`output_size`), so every
output encodes at the canvas, not the display (#433); a canvas change while outputs
run takes effect when the stage next opens. Each capture keeps its own size, and the
compositor scales it to its item's placement. Which device it composites on, and how
the capture reaches it, is chosen when the program stage opens (see [Runtime](#runtime)). On the GPU path it
keeps each capture's newest `GpuFrame` until a newer one replaces it, and the cache attaches the
frame's hold only to the frame that draws it, so a held capture slot is the frame on
screen and nothing more. On the CPU path it keeps each capture's newest frame as it
arrived (packed RGBA or BGRA, or NV12, which Windows' capture delivers), checking only
that its rows are long enough, hands the frame it replaces back to its stream
(`CaptureStream::recycle`, through a shared device's reader unless another reader holds
the device), so a webcam's capture thread fills that memory again, and the compositor uploads it with
`ResourceCache::upload_frame` (or `upload_frame_drawn`, at the size its items draw it,
when only items draw it: see [Snapshots](#snapshots)), which converts it on the GPU with its frame's matrix and
range ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §2), opaque: alpha
is 1 on every pixel, as the GPU path reads a capture's (#451). The render thread copies
the bytes into a buffer and converts no pixel; only what the program mix shows is
captured, so a program without a `display` or `window` source uploads nothing. Each tick first calls `RenderReader::adopt`, which
compares one pointer with the published snapshot and, when a new one arrived, adopts
it: it stores its generation in the hub's reader slot (one `SeqCst` store) and hands
the snapshot it held to the program stage's `jstream-collector` thread. Then it does the
same with the live values on the parameter channel, which the tick draws over the
snapshot (see *Live values*); replaced ones go to the collector too. The GPU images the
cache frees go there too, and so does the input of an encoder session that has
finished (the session may already be gone, leaving that input the last reference to
its shared state and channel), and so does a virtual camera's tap that leaves (once
its camera thread has ended it holds the last reference to the channels and the stop
flag), so nothing the render thread lets go of is freed on it
([R-RT-003](../../docs/RULES.md#R-RT-003)). The mixer thread hands a finished audio
input to the same collector. The thread clears the stopped marker
before its first load (`SeqCst`, then a fence), and publishes it again when it stops
or a fatal error stops its drawing, so `RenderHub::caught_up` treats it as caught up
([ARCH › Threads](../../docs/ARCHITECTURE.md#threading), "Live-value handover"). The collector ends when the render and mixer
threads have dropped their senders, and the program stage (`Program`) joins it right
after them. While the stage has no encoder session and no virtual camera it draws nothing but still adopts
each new snapshot, so it never holds a gesture up. The compositor
and its cache drop on the render thread when it exits, after the tick loop, or when it
leaves the GPU path, and its video chains with them, so after a fallback a stateful
filter (a video delay) starts empty, as on `video.snapshot`'s compositor. What it rides out
and what is fatal ([R-RT-006](../../docs/RULES.md#R-RT-006)):
- **Recoverable:** a capture error or a missing frame repeats that capture's last
  frame (a missing source frame,
  [ARCH › Threads](../../docs/ARCHITECTURE.md#threading)), and a capture that doesn't
  start or whose target is lost is started again 2 s later; a
  composite error repeats the last composited frame, up to 30 in a row. On the
  platform's GPU context, the 10th in a row leaves the GPU path once instead, for CPU
  capture on a device of the thread's own, and the last frames repeat while that opens
  (see [Runtime](#runtime)); while a session takes the context's GPU encode targets
  there is no fallback, and the errors run on to the 31st. A lost GPU device switches at once, to a new device or
  off the context, the same way (#349).
- **Fatal, reported:** a 31st composite error in a row (counted again after a
  fallback), a fallback from the GPU path whose compositor does not open, panics or
  isn't done in time, a lost context device while a session takes its GPU encode
  targets, an encode ring that cannot be allocated or has no context, the third lost
  device within 60 s, a panic
  inside a tick (the
  compositor's state is unknown after it), and a frame time that overflows. The
  thread then keeps pushing the last frame until the pipeline stops, so the stream
  does not freeze before the teardown. A virtual camera's publish error is not
  the render thread's: it fails only that output, which leaves the stage.
- The render and mixer threads both catch a panic at their boundary. A fatal error
  becomes `output.state_changed` `failed`, the error event this protocol has. A
  mixer panic, a rejected mix block
  or a mixer poll error is fatal: the encoder would get no more audio.

The render thread keeps each capture's latest CPU frame as it was delivered, with no
copy of its own, and reuses its composite targets, each mix's readback ring, and its GPU
textures through the cache. Each tick allocates, for every mix it draws, the small
handle of the frame it shows and of each encoder session's frame on the CPU path fed
from that mix (the frame's pixels are the mix's own buffer, shared with the session,
which holds it until it has encoded or dropped the frame; see *Runtime*), and the item
list `compose` fills for that mix; a session on the GPU path gets a handle to an encode
target, and the NV12 pass binds each target once. Then once per tick it allocates the
cache key of each capture that names a
display or window (a copy of its `target`), the frame-fence callback, the premultiplied
copy of a CPU capture that changed, and on the GPU path an import (a bind group) the
first time each of the platform's capture textures is shown. A virtual camera's tap
reuses the buffers its camera thread hands back, so it allocates only until they
circulate; the camera thread allocates the BGRA frame it publishes, one per frame, off
the render thread. The mixer likewise copies each block
into the buffer `AudioInput::push` keeps. Not measured. The mixer thread
polls the audio sources' inputs into 48 kHz stereo blocks. Encode
sessions turn those into H.264 and AAC. The output thread writes FLV tags to the
publish target. Drops on a full encoder queue are counted in `output_stats`. The
test records tags in memory. `connect_rtmp` is the live publisher. When its URL is
plain `rtmp://` to another machine (`jstream_protocol::rtmp_url_sends_key_in_cleartext`,
the rule `output.status` reports as `cleartext`), it logs a warning naming the host,
never the path, since the key then crosses the network unencrypted (#353). `RtmpPublish`
wraps `jstream-outputs`' `ReconnectingPublisher` with its default `ReconnectPolicy`
(backoff from 1 s up to 30 s, giving up after a 5-minute outage). It opens the first
session itself, on the caller's thread, so a refused first connect is still its
error and is not retried; only a session lost after that reconnects. Every session,
the first and each reconnect attempt (built with
`rtmp_connector` on the same URL and key), reads with a 10 s timeout through the
handshake and the publish exchange (the publisher retries only interrupted reads, so
a shorter timeout fails on a slow server), then drops the read timeout to 1 ms so
`poll` does not block the output thread. Writes keep a 10 s timeout while the output
runs, so a stalled write takes that long to count as a lost link.

A stop bounds its drain. The stop fixes a deadline 2 s (`STOP_DRAIN`) after it
begins and raises the stop flag; the output thread, once it sees the flag, sends what
the encoders queued until then and tells the target that deadline
(`LivePublish::stop_by`; the default does nothing). Once it passes, or a send fails
while stopping, the thread drops the packets still queued, counts them in
`output_packets`, and calls `finish`. It checks the deadline before each of a pass's
video and audio sends, so a slow target keeps it past the deadline by one send at
most. A failure while stopping is logged, not
reported: the output is already on its way to `stopped`. The stop does not count on
the target honoring the deadline (#138): it waits for a publishing output thread
only until the deadline plus 500 ms (`OUTPUT_GRACE`), then returns without it and
closes that thread's line to the publish watcher, so a send blocked in a target that
ignores `stop_by` cannot hold `output.stop` either. The thread is detached and ends
once that send returns. Before the stop removes the output's drop source, it drops
and counts the packets still queued for that thread itself (the two share the
encoder subscriptions, each locked only to receive, never over a send), so the
final `stats.tick` has them (#385). Each count takes the packets it counts off the
queue, so none is counted twice. A lock held by whichever side is counting, and by
the stop over its latch, keeps a count the thread makes either wholly in the final
tick or wholly out of it. Only what is queued after the stop's count, and the tag the
blocked send holds, are not in the final tick.
A recording's output thread is always joined, so its file is renamed into place
when the stop returns. `RtmpPublish` honors the deadline: every socket write's
timeout is cut to the time left (`Transport::set_write_deadline`), so a peer that
reads a trickle cannot stretch one large tag past it, a lost link is not
reconnected, and past the deadline sends fail and `finish` drops the connection
without the `FCUnpublish` … `deleteStream` goodbye. So a peer that has stopped
reading holds `output.stop` for about 2 s, not 10 s per blocked write.
`connect_rtmp`'s unit tests drive fake servers on loopback: a slow one, one that
hangs up mid-stream, one that stops reading while the deadline runs out, and one
that reads only a trickle of a 12 MiB tag. One more drives no server: it captures
the log while `connect_rtmp` refuses an empty key, and checks that a plain `rtmp://`
URL to another machine logs one warning naming the host and nothing from the path,
and that `rtmps://` and loopback log none.

<a id="wasm-plugins"></a>
## WASM plugins
<!-- @section
covers = ["crates/jstream-core/src/plugins/**"]
depends_on = ["crates/jstream-protocol/README.md#plugins"]
-->

The engine runs WASM automation plugins on `jstream-plugin-wasm`'s host, in process
(ADR-0075), under ADR-0069's limits and grants. With a plugin folder, it saves them
(ADR-0076).

- **Package.** `plugin.install`'s `path` is an absolute directory on the engine's machine
  holding `plugin.wasm` and, optionally, `manifest.json`, a JSON object. Its `name`, a
  string, is the plugin's own text: `plugin.state_changed` carries it as `remote_name`,
  made plain as a CLAP plugin's name is (`kinds::plugin_text`: control and bidirectional
  formatting characters become spaces, trimmed, cut to 128 characters), and none when
  nothing is left. A name read from `plugins.json` is made plain the same way.
  What it asks for (`Request`) is its `classes` (capability classes), `hosts` (as
  `scheme://host:port`) and `folders` (true for folders a person picks), each optional.
  Other manifest fields are ignored. Like the ABI, the layout is version 0.
- **Install.** It fails with `invalid_argument` for a grant whose `problem` names a field
  (`grant.hosts.0`), that names a folder this OS doesn't read as absolute
  (`grant.folders.0`), or that gives more than the manifest asks for (a class, host or
  folders on `grant.classes.N`, `grant.hosts.N` or `grant.folders.0`; `read` is every
  plugin's), and on `path` for a relative path, a directory without a readable
  `plugin.wasm`, a manifest that isn't a JSON object, has a `name` that isn't a string,
  or asks for an unknown class, a host `problem` refuses or a `folders` that isn't true
  or false, or a module that isn't a plugin (not WASM, an import besides the ABI's, no
  `memory` export). It
  fails with `already_exists` for an ID in use, and `action_failed` when the module's
  `start` function traps or runs past its limits; a failed install leaves no plugin.
  Otherwise the plugin is enabled when the call returns, and `plugin.state_changed`
  (`enabled`) says so. The first install makes the host, whose epoch ticker runs from
  then on.
- **Threads.** Each run of a plugin has a `jstream-plugin` thread that loads the module,
  within the host's load deadline while the install or enable waits, and then runs it.
  A plugin that exports `on_event` gets every engine event, in order, through a
  subscription of its own: a `jstream-plugin-events` thread moves each into the host's
  queue (at most 1,000, then `events.dropped`) and nudges the plugin's thread, which hands
  them over one invocation at a time. One that doesn't export it gets none. Events that
  arrive while it loads wait in the queue until its entry is running and
  `plugin.state_changed` (`enabled`) is out, so a plugin that faults on its first event
  is disabled like any other, after it was enabled. Both threads
  hold the engine weakly, so installed plugins don't keep it alive: when it ends, its
  event streams close and the threads end.
- **Session.** A plugin's calls go through a session of its own, registered as the client
  `plugin:<id>`, which the audit log names. The host grants it every command and answers
  a refusal with `forbidden` (`Refusals::Forbidden`); the session checks each call against
  the plugin's grant (`PluginGrant::check`: its classes, a hotkey's bound action, and the
  hosts and folders a source's or filter's settings reach) and answers `forbidden`
  without reaching the engine for one outside it. So a call outside the grant counts
  against the cap of 50 commands a second, which the host checks first. A call past the
  cap is `forbidden` too, and neither stops the plugin. `plugin.grant` replaces the grant
  the running plugin's next call is checked against, refusing one that gives more than
  the manifest asks for as an install does. Ending a run ends the session, as a
  disconnect does.
- **Disabling.** A plugin that traps, runs out of fuel, runs past its deadline or grows
  its memory or table past the cap while handling an event is disabled: its subscription
  closes, its instance drops, a warning is logged, `plugins.json` is saved, and then
  `plugin.state_changed` carries `disabled` with `cpu_limit` (fuel or the deadline), `memory_limit` (a cap; the host
  makes growing past one a trap, `Error::MemoryLimit`) or `trap` (anything else). The
  engine never re-enables it. Since the save comes before the event, no save from that
  run lands after a client that saw the event has rewritten the file (#1123).
  `plugin.enable` reads the package again and loads it as an
  install does, answering `action_failed` if that fails, which leaves it disabled; for a
  running plugin it succeeds and changes nothing. `plugin.grant` and `plugin.enable` fail
  with `not_found` for a plugin that isn't installed.
- **Removing.** `plugin.uninstall` takes the plugin's entry out of the registry, cuts its
  grant to `read` at once (its session shares the grant, so a call it is still making
  can't edit), closes a running one's subscription and drops its handles, saves
  `plugins.json` without it,
  and then sends `plugin.uninstalled`, saving first as a disable does. Its thread ends
  once the invocation it is in returns, and its session with it; a fault after that
  finds no entry to disable, and a run under the same ID installed again has another
  run number. A plugin still `Starting` is refused with `action_failed`, since the
  install or enable loading it would find its entry gone, or a new one under the same
  ID. Its package is left on disk. It fails with `not_found` for a plugin that isn't
  installed, as an engine without the `wasm-plugins` feature answers.
- **Updates.** Each load of a package (`plugin.enable`, and the start of a saved plugin)
  compares what its manifest asks for with what it asked for when a person last granted
  the plugin, at install or with `plugin.grant`. One that asks for more stays disabled
  as `needs_grant` (`plugin.state_changed` says so when the reason changes), and
  `plugin.enable` answers `action_failed` naming what is new; a `plugin.grant`
  acknowledges what `plugin.list` last showed its client (`Entry::seen`, forgotten when
  the session ends, never saved), or what it asks for now from a client that never
  listed it, and the plugin can be enabled after it. An update another client's
  `plugin.enable` loaded since that list isn't acknowledged, so one that asks for more
  still waits as `needs_grant`
  ([ADR-0090](../../docs/adr/0090-a-grant-acknowledges-the-request-its-client-saw.md)). One that
  asks for less has its grant narrowed to match. A running plugin keeps the module it
  loaded.
- **Saving.** `open_plugin_dir(dir)` creates `dir` if missing and reads its
  `plugins.json` (`PLUGINS_FILE`, version 0): each plugin's ID, package, grant, name,
  request, what it asked for when last granted, and its disabled reason, if any. The
  host calls it once the engine is built, after `with_backends`: a plugin it loads keeps
  a handle to the engine as it is then, and one opened earlier would act on an engine
  without its media host. A second call is logged and ignored. A saved grant is checked
  as `plugin.grant` checks one, and a plugin whose grant fails it (an edited file) loses
  the grant and waits as `needs_grant`. Each saved as enabled is loaded as
  `plugin.enable` loads it, and one that no longer loads stays disabled as `trap` (or
  `needs_grant`), with the cause in the log. From then on
  the file is replaced atomically (`collection::write_atomically`, user-only) after every
  install, failed install, grant, enable and disable; a failed save is logged at
  `error`, and the next change saves again. A file that can't be read, or of a version
  it doesn't know, is logged at `error` and left as it is, and nothing is loaded or saved
  that run. Without a plugin folder, the installed plugins last for the run.
- **Listing.** `plugin.list` (`automation::list`) answers from the registry with no
  collection lock held: each plugin's state and reason, its manifest's name, its
  package path, what its manifest asks for as last read (`Request`, as `PluginRequest`)
  and its grant. It notes that request as what the calling client was shown. A plugin
  being installed, or started with the saved plugins, is listed as enabled; one being
  enabled keeps the reason it was disabled for until it loads (`Run::Starting` holds
  it). Built without `wasm-plugins`, the engine lists none, from
  the collection's query match (`plugin_list_is_empty_until_a_plugin_is_installed`).
- **Not yet:** a private data folder per plugin, deferred until the file imports a plugin
  would need to use it are designed (ADR-0076).

<a id="locking"></a>
## Locking
<!-- @section
covers = ["crates/jstream-core/src/engine.rs", "crates/jstream-core/src/session.rs"]
-->

`std::sync::Mutex` locks, always taken in one order: a session's identity lock (held
by `hello` while it registers the client), then the start lock (held by
`output.start` for the whole start, so starts run one at a time; nothing else takes
it), then the engine's collection lock, then the pipeline gate, then a subscription
queue's. The program stage's encoder session registry and failure fan-out are leaf
locks, taken with no engine lock held; the render and mixer threads take neither. The
drop ledger is its own mutex, and so is the audit sink's handle, which is only cloned
under it (see *Audit log*). The audio sources' wanted set is a leaf mutex the control
side takes under the collection lock; the program stage's `jstream-audio-sources`
thread takes it alone, and otherwise only its own inputs mutex and, under that, the
drop ledger's, never the collection lock (see *Audio sources*). The JTunnel receiver's
slot in it is a leaf mutex of its own, held only to set or clone the receiver; the
receiver's thread takes no engine lock, getting opens and closes over a channel (it
takes only its own senders list's leaf mutex, which `jtunnel.senders` also takes alone,
and reports a change to the list over a one-slot channel that it never waits on; the
`jstream-jtunnel-events` thread takes the collection lock to emit
`jtunnel.senders_changed`, and `start_jtunnel` and `stop_jtunnel` take it alone, after
setting the slot, to emit the same, and `start_jtunnel` then again to name the senders'
params); each sender's names (ADR-0181) are a leaf mutex, which `Receiver::set_names`
takes under the collection lock and the receiver's thread alone; its senders'
MIDI states are looked up (under `MidiInputs`' leaf lock) as it starts, with no engine
lock held; `midi.last_controls` takes that leaf lock under the collection lock to read
the inputs' latest control changes. Folder recordings' state (`Shared::recordings`,
ADR-0262: the engine's own recordings folder and the last recording's encoding) is a
leaf lock: `output.start` takes it alone for the fallback encoding, then under the
collection and gate locks to resolve an empty folder, and alone again to note the
encoding once the recording is active, writing the file after releasing it.
`output.status` fills `recording_file` and `recordings_folder` after the query has
released the collection lock, taking the gate, then the collection lock, then the
recordings lock, each alone. The live data (`Shared::data`, ADR-0171) is a leaf lock of its own: the
receiver's thread takes it alone to put a state message and set the watches on its key,
`data.list` and `data.get` take it alone, outside the collection lock, a `grid`
source's painter takes it under its own drawing lock to read its keys (on the paint
thread, or in a plan's one catch-up paint under the collection lock, so it is always
last), and a plan takes it briefly, last, to find or make the watch each `data` motion
modifier names (ADR-0171 decision 3), taking nothing inside it; a frame then reads the
watch's cell, one atomic. The `jstream-tempo` thread reads the MIDI state without a lock and takes
the collection lock only to publish a tempo value that changed. The camera controls'
changes go to the `jstream-camera-controls` thread over a channel, sent under the
collection lock; that thread takes no engine lock while it sets them on the device. The CLAP scan's locks
(`ClapScans`: one held for a whole scan, so scans run one at a time, and leaf locks on
its hosts, reason and last scan) are taken with no engine lock held; a scan takes the
collection lock under its scan lock only to add the kinds it found. A quality probe's
tap lock (`ProbeTap`) is a leaf: the probe takes it with no engine lock held, and the
render thread only tries it. The PTZ heads work
the same way as the camera controls (ADR-0146): actions and shots go to each `jstream-ptz` thread over a channel,
sent under the collection lock, and a head's status is a leaf mutex its thread takes
alone and `ptz.list`, `profile.get` and the value tick's PTZ aims (`follow_axes`, for a
head's answered pose, ADR-0209) take under the collection lock; the thread holds no engine lock
while it sends or waits for a reply. A PTZ controller endpoint's thread is a client:
each message it translates is a call on its session, which takes the collection lock
as any call does, and it holds no lock while it waits on its socket. The engine's list
of running endpoints (`Shared::ptz_controllers`) is a leaf mutex, taken alone to add
them and by `profile.get` to read their counters, which are atomics. The Cast devices'
state (`Shared::casting`, ADR-0282) is leaf locks: `cast.devices` takes its scan state
alone, outside the collection lock, and under it the scan function's slot to clone it;
the `jstream-cast-scan` thread takes the scan state alone to store what it found, then,
after releasing it, the collection lock alone to emit `cast.devices_changed`. A cast's
start clones the opener under the collection lock and opens it after the locks are
released, as any start's open step.
The device cameras (`Shared::cameras`, ADR-0283) come after the collection lock: their
feed map's mutex, then a feed's attachment's, then a session's channel map's, each a
leaf below the one before. `camera.attach` reads the source under the collection lock and
attaches after releasing it, a source's deletion forgets its feed under it, and the
mixer's audio sync reads each feed's sound under it. A camera frame from a session
takes only the camera locks, and the `jstream-camera` decoder thread only its feed's
picture lock; each releases them before it emits `camera.detached` or
`camera.keyframe`, which takes the collection lock to send. `camera.report_controls` and
a detach take the camera locks the same way, released before `camera.controls_changed`.
After an edit, `Cameras::sync_controls` takes the feed map's mutex, then each feed's
attachment's in turn, under the collection lock, and the engine emits what it returns
there, as every edit's events are.
The collection file's lock comes before the collection lock: a save, or a change kept
in the recovery file, holds it, takes the collection lock only to serialize, and writes
with it released. An effect-pack update
that moved filters through their renames (#1353) saves once the collection lock is
released, while the packs' lock is still held, so the packs' lock comes before the
file's; a save never takes the packs' lock.
The warm budget's file lock (`Shared::warm_file`) comes before the collection lock:
`studio.set_warm` holds it, takes the collection lock only to set the budget and
republish the warm scenes, and writes `warm-scenes.json` with it released, so two sets
land on disk in order; nothing takes it under another engine lock. The 3D rendering
switches' file lock (`Shared::rendering_file`) is taken the same way by
`studio.set_rendering`, never with the warm budget's. A held rendering change
(`Shared::rendering_held`, the switches the held changes leave) is compared and queued
under a lock taken before the collection lock and the queue's; a change applying never
takes it, and counts itself down with an atomic, so a job the queue drops at once can
apply under it.
The sampler and `output.start` take it only to read or register sources, and they
release it before taking the collection lock. A source must not call back into the
engine while that mutex is held. An output's two encoder subscriptions each sit
behind a mutex its output thread takes only to receive or read their counters, never
over a send. Whoever drops and counts what is still queued there (that thread, or the
stop that has stopped waiting for it) first takes the output's abandon lock, then the
video and the audio subscription's; the stop latches the output's drop source, taking
the drop ledger, under it. A stopping program stage detaches its mixer from the
audio routing under the collection lock, which is why it is never dropped while that
lock is held, as its final `stats.tick` already requires. The master's meters are
atomics the mixer thread writes and the sampler reads, with no lock. The media clock's
hold (`HeldClock`, ADR-0172) is a leaf mutex, with nothing taken under it: a reader
holds it only for the moment it reads (the sources' thread under its queue lock), and
`clock.hold`, `clock.step` and `clock.release` take it under the collection lock. The control side's follower of the program (`Shared::hearing`, ADR-0173) is a leaf mutex that `video.snapshot` and the preview source take under the collection lock, reading only atomics under it. The `jstream-sources`
thread builds sources and paints the painted ones (*Live sources*) holding no engine
lock, then takes the collection lock only to install a build or re-plan, which asks
each live source for a frame it already has, apart from one catch-up paint of a painter
a plan reaches after the thread skipped it (*Live sources*). Bringing `source.sizes` up
to date, after a plan and on each stats tick, asks each running source for its
`failure` under the collection lock too; that takes only the source's own leaf locks
(a media file's playhead and player state, a page's load failure), never an engine lock. A painter's frame slot has
a leaf mutex its writers take, the plan under the collection lock and that thread alone;
no draw takes it, and the render thread reads the slot with no lock at all. The snapshot compositor belongs to the snapshot
thread, which takes no engine lock; the queue to it is taken only after the
collection lock is released, by priming too (*Snapshots*), which asks the GPU context whether it lends before it takes the collection lock to plan the scenes. A warm scene's prime (`flush_warm`, ADR-0288) is planned under the collection lock and queued after releasing it; its answer runs on the snapshot thread once the queue's lock is let go, and takes the collection lock alone to mark the scene primed and queue what that asks for. The engine's GPU context (`SharedGpu`, `runtime/gpu.rs`)
has locks of its own, never taken under the collection lock: it opens a device holding
only its own, and tells the engine of a replaced context after releasing them, which
then takes the collection lock to hand it to the browser engine. The preview thread takes its own state lock, and the
collection lock alone and only to load the render snapshot, `rev` and the live values, never while
drawing or encoding; a session's preview streams and binary channel are leaf locks, and so is the profiler's
`ViewMeters` lock, which `preview.report` takes after releasing the collection lock it
read the client's name under. The render snapshot is published under the collection
lock (which makes the control side its one writer) and loaded by the render thread
with no lock at all, as are the live values on the parameter channel. `video.snapshot`
reads both under the collection lock and the snapshot thread only receives them. The
`jstream-live` thread takes the collection lock only to send due `live.changed` events,
release committed values, fire due timeline cues (each runs as its action's call
would under that lock, [Timelines](#timelines)), advance the running show and move
its audio tracks' faders ([Shows](#shows)), and waits without it (on the lock's `Shared::ticker` condvar,
which releases it). The
`jstream-values` thread does the same: it takes the collection lock for each tick, reads
the MIDI state and the live data's watches (atomics) under it, measures the audio
scopes its `audio` inputs hear (each scope's ring is lock-free to read, and the heard map
is the live sources' snapshot, taken with no lock), and sleeps without it; a
binding it starts to follow looks up its MIDI input under `MidiInputs`' leaf lock, or
takes the live data's lock briefly, last, to find or make its watch, as a plan does. A
`jstream-values` tick also plays the timelines whose wait is over and those a trigger
fired, moves the lanes, and runs the MIDI action bindings and data triggers that fired,
each as its call would, all under the same collection lock; the note and control logs it
reads are lock-free, and a data trigger takes the live data's leaf lock briefly, last, to
read its key's message (ADR-0202). A
channel's level is one atomic (`ChannelCell`); the cell map's lock is a leaf, taken
briefly to find or make a cell, by a plan, a binding or the channel driver. A channel
action takes the collection lock, then the channel driver's state under it. The WASM plugins' registry lock
and the host's lock are taken with no other engine lock held, and released before a
plugin loads, before an event is emitted and before a subscription closes; under the
registry lock, an entry's grant lock is a leaf, which a plugin's session also takes
alone. The plugin file's lock comes before the registry lock: a save holds it while it
reads the plugins and writes `plugins.json`, and nothing takes it under the registry
lock. The collection file's mutex comes before every other engine lock: a save or a
change taken in holds it while it takes the collection lock to serialize, and
`collection.open`, `collection.new`, `collection.revert` and `collection.save_as` hold it
for the whole call, the stops of the outputs an open
stops included, which take only the locks `output.stop` takes; the recent list's mutex
is taken alone or after it, and the stream-key scope's mutex is a leaf, set under the
collection lock when the file changes and read alone. A plugin's thread holds no engine lock while the plugin runs, so the plugin's
calls take the collection lock as any session's do. The live sources' `SourceMeters`
(a source's paints, looks and builds, and the plans) are two leaf mutexes the planner
takes under the collection lock and `jstream-sources` and the profiler take alone; the
`Profiler`'s history, thread-reader, stream and mixer locks are never taken with the
collection lock (the mixer thread takes none: its meter is atomics)
(*Profile* in [Purpose](#purpose)). A stream's poll takes only its queue's lock. No lock
is held across an `await`, and a snapshot's reply slot is not held across a wake.
`output.start`
drops the collection lock before `Compositor::open`. The pipeline gate is not held
across device open, that wait, or a join. `output.stop` waits for an in-flight
start on the gate's condition variable without holding the collection lock. The
publish watcher keeps weak pointers between messages; it takes the collection lock
only to settle `reconnecting`, `active` or `failed`, and joins a failed pipeline
outside it. A later
start waits on that same condition variable, still without the collection lock,
until the join finishes. The render, mixer, encode and output threads do not take the
collection lock; session counters the host reads
sit on their own mutex. A poisoned lock is recovered rather than propagated:
`Graph::apply` changes a working copy and replaces the state only on success, and the
engine's other changes are single inserts or assignments, so the data stays
consistent. Nothing is logged while a lock is held. The YouTube side has two more
mutexes, the sign-in state and then the `LiveClient`, taken in that order, after the
start lock and never under the collection lock; the client's is held across its
blocking Live API calls, so a start waiting on it holds only the start lock. The
running outputs' polls and then their audience readings have a mutex each, taken in
that order, and the quota estimate's is a leaf, taken under the client's to charge a
call and never while taking another.

<a id="logging"></a>
## Logging
<!-- @section
covers = ["crates/jstream-core/src/engine.rs", "crates/jstream-core/src/session.rs"]
-->

Spans and events go through `tracing` ([R-RS-005](../../docs/RULES.md#R-RS-005)); the
crate installs no subscriber, the host app does. Each session has an `info` span
`session`, which records `client_id` once `hello` succeeds; its `hello`, its calls and
its drop are entered in it, and a session created inside another span (the server's
`connection`) nests under that one. Each call runs in an `info` span `command` with the
command's name (`batch`, or the action's or query's name), `client_id` and the session's
`request_id`. The outcome is logged after the engine's lock is released: `info` for an
output action (with `output_id`, and the error code when it fails), `debug` for
everything else (the new `rev`, or the error code). A refused `hello`, with the client's
name and protocol version, and a call before `hello` are `debug`. Only names, IDs,
revisions and error codes are logged, never a call's arguments
([R-SEC-001](../../docs/RULES.md#R-SEC-001)). A timeline's cues are not calls, so they
log nothing: `timeline.cue_fired` reports each, with its error. A running show's effects aren't calls either and log nothing; `show.changed` reports what the show did. A CLAP scan, at start
or from `plugin.clap_rescan`, logs a `warn` for each file it couldn't read (its path and
the host's error) and an `info` with how many effects it found. A `tempo.*` value the
shared values refuse is a `debug`, and a `jstream-tempo` thread that can't start a
`warn`, as is a `jstream-jtunnel-events` thread that can't start (`jtunnel.senders` still
answers; only its event is missing), a `jstream-cast-scan` thread that can't start or a
scan whose socket fails (`cast.devices` then lists no new devices), and a cast that
opens logs an `info` with the device's name and address. A `jstream-values` thread that can't start is a
`warn`; the value bindings, channels, MIDI action bindings and data triggers then wait for the next
batch or channel action to start it. An action a MIDI binding or a data trigger runs logs as any call
does, its failure at `debug` with the error code (ADR-0207). A source that can't be
started logs a `warn` with its ID, kind and error, which names the file by the path its
setting holds, as `source.sizes` reports it; a model that leaves part of its file out
logs a `warn` with its path and what it leaves out (`jstream-sources`), and a browser page
that didn't load a `warn` with CEF's error code, the HTTP status and the sentence
`source.sizes` reports, once each time the reason changes and never with its URL
(`jstream-browser`). A video filter's file that
fails to load logs a `warn` with its root, path and reason, the sentence `filter.assets`
reports. A device starting or stopping to feed a phone camera is an `info` with the
source's ID (and the channel when it starts); a `jstream-camera` decoder thread that
can't start is a `warn`, as is a decoder that won't open for its pictures, and a
picture that doesn't decode is a `debug`. Frames are never logged.

<a id="audit-log"></a>
## Audit log
<!-- @section
covers = ["crates/jstream-core/src/audit.rs", "crates/jstream-core/src/activity_log.rs", "crates/jstream-core/src/private_file.rs"]
-->

Every agent action goes to the audit log
([ADR-0006](../../docs/adr/0006-mcp-full-access.md),
[ARCH › MCP](../../docs/ARCHITECTURE.md#mcp)). `Engine::execute` records one
`AuditEntry` for each batch, undo, redo and action, failed ones included, and none for queries:
the time, `client_id`, the client's name from its latest `hello` (`client_name`, cut
to 128 bytes; `client_id`s restart at `client_1` with the engine, so the name is what
says which agent acted across restarts), the session's `request_id`, the call (`batch`,
`history.undo`, `history.redo` or the action's name), a batch's edits by name in order, an action's `output_id` or `scene_id` (`scene.switch`, `studio.set_preview`, `scene.warm`, `scene.cool`), the `rev` before and
after, the result (`ok` or the error code), and `replayed` for a batch, undo or redo whose
idempotency key had already been applied. It holds no argument of any call: no names,
settings, URLs or keys, so `output.set_key` records only that action on that output
([R-SEC-001](../../docs/RULES.md#R-SEC-001)). The `rev` before is read just before the
call; an applied batch, undo or redo reports its own `rev` minus one, so another client's batch
landing in between does not skew it, and a failed call or an action reports the same
`rev` twice. The `request_id` is the in-process session's (`req_N`); for a WebSocket
client the server maps its own wire ID to it, so the entry can't yet be matched to the
ID the client sent. The engine keeps each client's name for its lifetime, as it keeps
the IDs.

Every entry also carries a `summary`, one English sentence written from the
collection under the same lock as the `rev` before, so a deleted object keeps its name
and a gain or opacity setter says what it changed from ("Mic gain −1.5 → −3.0 dB")
while a mute or visibility setter says which way it set it ("Muted “Mic”"); a batch is led by its delete, if any, else its first edit, "and N
more changes" ([ADR-0083](../../docs/adr/0083-activity-log-over-the-protocol.md)). The
sentence names objects and gives numeric, on/off and enum values only, never settings,
targets or keys, and is not written to `audit.jsonl`; the in-memory copy keeps at most
256 characters of it. The engine keeps the last 100
entries with their sentences in memory (`activity_log.rs`), whether or not the host gave
a sink, and answers `activity.list` from them; a restarted engine starts empty. An edit
or action the sentence table doesn't name reads as its command name. A controller
binding reads by its trigger ("Bound MIDI note 36 on channel 10 from Pads to scene
switch"), a clear naming one action by it ("Unbound scene switch from F8", ADR-0208),
a channel by its name ("Set channel “Lights” to 50% over 0.8 s",
"Switched channel “Power” off"), and a `source.seek` by its source and its point in
tenths of a second, cut rather than rounded ("Played “Clip” from 83.4 s"). A
`source.mute` or `bus.mute` says which way it sets the mute, read before it runs
("Muted “Mic”", "Unmuted bus “Music”",
[ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)). An action a MIDI
binding runs gets no entry, as a timeline's cue gets none: it runs on the
`jstream-values` thread, not as a call, and the `binding.set` that bound it has one.
A timeline's cues
get no entry of their own: the `timeline.play` or `timeline.seek` that started it has
one, and `timeline.cue_fired` reports each cue
([ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)).

Live values are logged once per gesture, never per `live.set`
([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)): `live.set` and `live.cancel`
get no entry of their own. A committed gesture's entry is its batch's. A gesture that
ends without a commit gets one entry: `call` `live.cancel` with the cancelling
request's `request_id`, or `live.ended` with no `request_id` when it expired with its
session, plus `gesture_id`, `outcome` (`cancelled` or `expired`) and, in `edits`, the
setters it held a value for, one per parameter, without the values. Its `rev` before
and after are the same.

A timeline that a `starts` or `stops` trigger or the end of a `delay_ms` plays or stops
(ADR-0184) gets no entry of its own either: the call or edit that set it up has one, and
`timeline.changed` reports the play.

`values.set` gets no entry either, nor an `activity.list` line: a shared value is data
for pages, not a change to the studio, and may be set many times a second (ADR-0102
decision 7, [Shared values](#shared-values)). Nor does `preview.report`: it carries
a client view's counts once a second, and only `profile.get` reads them
([ADR-0132](../../docs/adr/0132-bench-gates-views-and-quality-probe.md)). Nor does
`preview.request_keyframe`, a client's decoder catching up, which changes nothing in the studio,
nor `preview.set_view`, an editor's view of a scene, which changes nothing in the studio
either and may move many times a second
([ADR-0267](../../docs/adr/0267-an-editor-views-a-3d-scene-apart-from-its-camera.md)).

`AuditSink` is a trait because the host chooses the sink (a file in the data
directory, memory in tests, its own view in a UI), the same kind of host-injection
seam as `DropSource`.

The sink is behind its own mutex, taken only to clone the handle, and `record` is
called after the call completes, with no engine lock held. A sink must not block:
`AuditFile` (`audit.rs`) sends entries over a bounded channel (1024 entries) to its
writer thread, and when that is full counts what it drops; the next line written is
`{"time":…,"dropped":n}`. The writer appends one JSON line per entry to `audit.jsonl`
in the directory the host names (the data directory,
[ARCH › Persistence](../../docs/ARCHITECTURE.md#persistence)), creating it user-only:
mode `0600` on Unix, a protected DACL for SYSTEM and the user on Windows
(`jstream_platform_windows::create_private_file`, #547). On Windows an existing
`audit.jsonl` whose owner or DACL lets other users in is refused with `PermissionDenied`,
so opening the `AuditFile` fails and names why.
When a line would take it past 8 MiB (or the limit given to `with_limit`) it is
renamed to `audit.1.jsonl`, replacing the previous one, so the log stays under about
twice the limit. A write error is logged at `warn` and loses the entry; it never fails
the call. Dropping the `AuditFile` writes what is queued and joins the thread. Times
are UTC, RFC 3339 to the millisecond, formatted without a date crate.

`jstream-daemon` injects an `AuditFile` in its log directory
([jstream-daemon › Design](../../apps/jstream-daemon/README.md#design)).

<a id="collection-file"></a>
## Collection file
<!-- @section
covers = ["crates/jstream-core/src/collection.rs", "crates/jstream-core/src/private_file.rs"]
-->

`Engine::with_collection_file(path)` loads the collection from `path`
(`jstream-graph`'s `Graph::with_collection_json`, checked against the engine's kinds)
and replaces the engine's collection and `rev` with it; the outputs' runtime state
follows, so a loaded output is `stopped`. With no file at `path` it saves the current
collection there at once, with `Graph::with_sample_labels`'s four labels when it has
none and `Graph::with_default_recording`'s `recording` output when it has no recording
output (ADR-0262), still at its `rev`, and keeps that as the engine's collection, so the file and the
engine agree and an unwritable path fails at startup rather than at the first change.
A file that doesn't read or load is refused with `CollectionFileError` (`Read`, `Load`
or `Create`, each naming the path but never the contents) and left as it is. A loaded
collection's channels, bindings and triggers are followed at once (the `jstream-values`
thread starts with it), as an opened one's are. It is
configured before `connect`, like the other builders.

The file is written only when someone saves it
([ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)):
`collection.save` (`Engine::save_collection_file`), `collection.save_as`,
`collection.new`, and the start above that creates a missing file. After each applied
batch, undo or redo, `Engine::execute` takes the change in (`Engine::autosave`) before the
call returns: it takes the collection file's mutex, then the collection lock only long
enough to serialize the graph, and works with only the file's mutex held, so one whose
`rev` it has already seen does nothing. `CollectionFile::changed` hashes the JSON with its
top-level `rev` left out (`collection::content`) and compares it with the file's: a
different collection is *unsaved*, the same one (an undo back to it) saved again. The show
scene marker (ADR-0210) is in the file but is no revision, so `Engine::set_show_scene`
takes it in whatever the `rev` (`Shared::save_marker`, #1748). When the unsaved flag
changes, every client gets `collection.unsaved_changed`, and `collection.info` reports it
with `recovered`. `Engine::collection_unsaved` answers it for a host.

**Recovery file.** With a folder named (`Engine::with_recovery_folder`, before
`with_collection_file`), an unsaved collection is also written to
`<folder>/<key scope>.json`, the scope being the project path's hash
(`collection::recovery_path`), once per different content; a save, a revert, a change
back to the saved collection or `Engine::discard_unsaved` (a host's quit without saving)
removes it. Loading a project (`CollectionFile::open` at start, `CollectionFile::load` for
`collection.open`) reads its recovery file too and, when it loads and differs from the
file, uses it as the collection, unsaved and *recovered*, at the later of the two `rev`s;
one that doesn't load is logged and left, and one equal to the file is removed. A failed
write of the recovery file is logged at `error` and leaves the call's result as it is.

Every write is atomic: a
temporary `.<name>.<pid>.tmp` beside the file, flushed to disk, renamed over it, and on
Unix the directory flushed too. The temporary file is user-only (mode `0600` on Unix, a
protected DACL for SYSTEM and the user on Windows, which the rename keeps), so a file
that only inherited its folder's ACL is replaced by a private one at the first save; it
is not checked on load. A failed `collection.save` is `action_failed` with the path and
the OS error, removes the temporary file, and leaves the changes unsaved. Undo
history, idempotency keys and the program and preview scenes are not saved (see *Program scene*).

`jstream-daemon`'s `--collection` option turns this on
([jstream-daemon › Design](../../apps/jstream-daemon/README.md#design)).

**Projects** ([ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md),
`projects.rs`). With a collection file named, `collection.open`, `collection.new`,
`collection.revert` (the open file again) and `collection.save_as` switch the open
project, and `collection.info` reports it; without one they answer `unsupported`. Each
holds the collection file's mutex for the whole call. An open, a new or a revert is
refused while the project is unsaved, unless `discard_unsaved` (always, for a revert)
drops the changes. An open reads and loads the file into a graph with the engine's kinds,
restoring its recovery file unless it is the project already open; a revert never
restores one. A new loads an empty one with the sample labels, the default `recording`
output and the default microphone and desktop audio sources (ADR-0276), and writes it to
its path before anything stops (`CollectionFile::create_new`, which never replaces a
file). An open writes nothing, so a file that can't be read, loaded or written leaves
everything as it was. Then pending
stale stream keys are removed under the old scope, every running output stops through `output.stop` (with its events and audit
entry), and, under the collection lock, `replace_collection` swaps the graph: `rev` one
past the old one unless the file's is later, open gestures cancelled, timelines stopped,
every client's undo history and idempotency keys cleared, the first scene on program,
sources rebuilt with the new folder behind `collection` assets, then what follows any
batch (`state.changed`) and `studio.changed`. A switch that fails after that removes the
file a new made. A save as refuses a path where anything is, copies each output's stream
key to the new path's scope, rewrites asset references for the new folder
(`move_collection_assets`), and makes the file with `create_new` under the collection
lock, so no batch lands between the copy and the switch; a rewrite is a new `rev` and
clears undo, and a save as that fails removes the copied keys. The new file holds the
unsaved changes, so the old project's recovery file is removed, as it is after a
switch. Each ends with `collection.file_changed`
and puts the file first in the recent list (`with_recent_collections`, at most ten, kept
in a JSON file the host names; `recent_collections` reads it for a host's startup).

**Moving a host's default project**
([ADR-0163](../../docs/adr/0163-projects-and-screenshots-in-the-persons-folders.md) §2).
`Engine::move_collection_file(to)` is a save as the engine makes itself, as the client
`engine`: it refuses a path where anything is, copies the keys and rewrites the asset
references as any save as does. Then it removes each output's key under the old path's
scope and renames the old file with `MOVED_SUFFIX` (`.moved`) appended, logging a failure
of either, since the move has happened. `rename_recent_collection` names the new path in
a recent list file where the old one stood, keeping the order, for a host that moves its
default project before its engine has the list. The desktop app does both once, on an
engine of its own, before its engine starts.

**Stream-key scopes.** An output's key is stored under `<scope>/<output_id>`
(`Engine::stream_key_name`, which hosts' publish openers read too), where the scope is
`projects::key_scope`, a hash of the collection file's path with its folder resolved
through links, kept on the engine's own lock and set whenever the file changes. Nothing
in the file names it. Without a collection file, keys stay under the bare output ID. The
collection loaded at startup keeps the keys stored before projects: once the engine has
both it and a key store, each bare key is copied to its scoped name, unless one is there,
and then removed; a store failure leaves that key where it was and is logged.

<a id="not-yet"></a>
## Not yet
<!-- @section
-->

- **Live audio values** (faders and sends) and kind parameters marked `live`
  (see *Live values*).
- An `app` asset folder for live sources.
- Reporting an audio source that is unavailable to clients (it is only logged), and
  listing the devices and applications an audio source can record in
  `kind.describe`: an `Enum` of them would make a collection naming an unplugged
  device fail validation, so it needs a query, which takes a protocol queue slot.
- Reporting a source that failed to build to clients (it is only logged), and
  updating a source in place for a change to a `live` setting instead of rebuilding
  it.
- An event when the kinds change (clients re-read `kind.list`).
- Activity gains that fade with a transition (audio follows a switch at once, so
  every weight is 0 or 1), and meters for every bus's true peak and loudness.
- The audio and outputs snapshots, the mixer's parameter channel and its part in the
  live-value handover. `output.start` is a cut of
  [ARCH › Threads](../../docs/ARCHITECTURE.md#threading): the video mixes with their
  captured displays and windows, an encode target or a CPU readback into the encoder,
  and the platform fakes in the test. Other sources show frames the host injects with
  `set_source_frame`.
- Keeping a window source on its window across restarts (its target ID names a window
  handle, which a new session of the app doesn't keep).

<a id="runtime"></a>
## Runtime
<!-- @section
covers = ["crates/jstream-core/src/runtime/**", "crates/jstream-core/src/resolution.rs"]
depends_on = ["docs/ARCHITECTURE.md#threading", "docs/RULES.md#R-RT-006"]
-->

The output pipeline (`src/runtime/`) is the part of
[ARCH › Threads, clock and sync](../../docs/ARCHITECTURE.md#threading) that is built.
`output.start`, once the host has injected platform backends and a publish target
(a recording output or a virtual camera needs none), starts it and emits `output.state_changed` from the
control thread. The program is the canvas size the collection has when the stage
opens (#433). On each base tick (1/30 s by default, 1/60 s when the collection opts into it) the render thread adopts the render snapshot,
reads the capture mailboxes of every display and window the program or a mix shows,
and composites each video mix due on that tick (see
*Video mixes* in Design) from the render snapshot (see *Snapshots* in Design) at its
encoder's size, the program at the canvas size: the mix's scene and the scenes it
nests, or a running transition sampled at the tick's media time, with every `display`
and `window` source that has no stored frame showing its capture. With no scene it
draws the primary display's capture scaled to fill the canvas, fitted to the frame. A
capture whose mailbox is empty repeats its last frame. Before the tick's mixes are
drawn, the loop's `reactive::Follower` measures what the shot's audio motion
modifiers hear and advances their envelopes once (ADR-0100). `RenderHub::following` says whether a render thread adopts snapshots, so follows them; while none does, the control side's pictures follow the program themselves (ADR-0173).

**Encode path** (ARCH › GPU pipeline, steps 4 to 6). A video session opens on the
platform's context when there is one and the render thread hasn't left it (`VideoSession::open_on`,
`Program::encoders`, through `GpuGate`): it takes GPU frames when
the codecs can encode the context's encode targets (`Codecs::on_context`), and CPU
frames otherwise, which is logged. The render thread learns which with the session's
input. A staged H.264 preview's session opens the same way, with a claim from
`Program::claim_context`, and its tap is then a GPU one too (`Program::attach_preview`,
#1831; *Preview streams*). For each mix with a session on the GPU path it allocates a ring of
`encode_target`s at the mix's size once, and converts each of the mix's composites
into the next one the ring alone holds (besides the last frame converted, kept to
repeat it): a target is written again only once every frame queued from it has been
read or dropped. When frames still hold every target (the encoder has fallen behind),
the tick's frame is dropped for that mix's GPU sessions and counted in
`encode_frames`, never written over a held one. The conversion (`Nv12Converter`,
BT.709 in the target's range) is a submit of its own that stages the target's fence.
A target is a native NV12 texture or a two-plane frame (`GpuFrame::planar`, on a
backend with no NV12 format), and `Nv12Target::gpu_frame` picks the planes to write.
Nothing else would hold these composites back: an encoder lets go of a target once its
copy is queued, and a full session queue drops a frame already drawn. So the draw
counts each tick's conversions out, and back in when wgpu reports their submit done
(`EncodeFlights`, on the draw's poll each tick), and while the GPU has not finished
those of two earlier ticks (`FRAMES_IN_FLIGHT`,
[ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §1) the tick converts
nothing: the frame is dropped for the GPU sessions and counted in `encode_frames`, and
a mix nothing else reads skips its composite, as a mix whose ring has no free target
does. A GPU slower than the frame rate then encodes at the rate it can draw, a frame
or two behind, where before every tick queued behind the last and each frame reached
the encoder later than the one before
(`a_gpu_that_is_behind_is_handed_no_more_encode_targets`).

Before a frame is given up that way, 3D models give up pixels
([ADR-0197](../../docs/adr/0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md)).
`resolution::Governor` runs once a tick in the program's draw, after the poll: it takes
the GPU time of the latest timed frame that came back (`DrawMeter::take_gpu_frame`, the
units of one frame of every four added up), whether the conversions are behind and
whether a model was drawn into a layer of its own since the last tick
(`Chains::model_drawn`; a model the shared scene pass draws is drawn at its scene's size,
so it gives nothing to gain), and
sets `Chains::model_percent` to one of 100, 85, 75, 67 and 50. It steps down at once
when the GPU is behind while the last frame timed at this size took over 88% of the
frame's budget (so a hitch that frames with room show is not the models', and one step
down waits for a frame at the new size, ADR-0236), and when three timed frames in a row took over 88% of the frame's
budget; it steps up when the time the larger size is expected to take (the frame's time
divided by what the step down to this size saved, the first frame timed after it over the
last before it; until one has been timed, the worst case, all of the frame's time
growing with the model's pixels) has stayed under 78% for 5 seconds, a wait that doubles,
up to 80 seconds, each time a step up is undone within 15; and it decides nothing for 10
ticks after a change, while the frames in flight are the old size, and nothing for its
first 3 seconds, whose frames upload and compile, nor for the 3 seconds after an output
draws its first frame (`Governor::output_started`,
[ADR-0236](../../docs/adr/0236-a-hitch-steps-the-model-size-down-no-further.md)), whose making keeps the GPU behind for a
moment that fewer pixels would not shorten. A device that can't
time its frames steps on the first signal alone. It steps down only while a model is
drawn, since fewer pixels gain nothing without one, and each change logs one line
([ADR-0200](../../docs/adr/0200-the-size-3d-models-are-drawn-at-is-a-rendering-switch.md)).
The rendering switches' `model_resolution` (`Shot::model_resolution`, read each tick)
decides who chooses: 0 leaves it to the governor, and a percentage holds that size
(any whole one from 50 to 100 since 0.194; one between two steps makes the steps above it
and it the governor's sizes), from which the governor goes on, at the next step up, when
the choice is handed back. While it chooses it goes no
smaller than `min_model_resolution` (`Shot::min_model_resolution`, given each tick with
`Governor::set_floor`): it chooses among the steps above the floor and the floor itself,
so a floor between two steps (90) is the last step down and 100 keeps models whole
([ADR-0241](../../docs/adr/0241-a-floor-for-the-model-size-and-any-whole-percentage.md)). A
floor raised past the size drawn lifts it to the floor at once, and a fixed size below
the floor is drawn as set. Before its first step down in size the program's governor
(`Governor::with_economy`) takes one step into economy at full size
([ADR-0245](../../docs/adr/0245-the-gpu-short-of-time-draws-3d-extras-cheaper-before-fewer-pixels.md)):
a rung of the same ladder, full size again, every smaller size staying in it, stepped
into and out of by the same rules, economy last on the way up; what it saved is learned
from the frame timed after it, taken until then to be at most half
(`ECONOMY_WORST`). A floor of 100 still lets it take that step, and a fixed size is
never in economy, unless the GPU-time guard holds it (*Runtime*, ADR-0247). While it lasts `Chains::economy` is set: the frame's models are drawn
with one sample a pixel, and each scene's view depth carries it to its depth-aware
filters (`ViewDepth::economy`), where `ambient_occlusion` takes Low's samples and
`volumetric_fog` marches as Low does (`economy_comes_before_the_first_step_down_and_goes_last`,
`in_economy_models_are_drawn_with_one_sample`). Every frame draws its models with the
switches' `model_antialiasing` samples otherwise (`Compositor::set_model_antialiasing`,
set with the blending space as the frame starts), and a probe's capture draws them with
one, setting the frame's back after it
([ADR-0242](../../docs/adr/0242-3d-models-are-drawn-multisampled.md)). The switches'
`model_post_antialiasing` is set the same way, economy or not
(`Compositor::set_model_post_antialiasing`), `temporal` with the switches'
`model_temporal_history`, and under `temporal` a model in its own layer, which it
doesn't smooth, is drawn with 4 samples at least, economy aside
(`model_samples`, [ADR-0284](../../docs/adr/0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)), and a probe's capture and a floor's mirror
([ADR-0310](../../docs/adr/0310-a-floor-mirror-is-drawn-single-sampled-and-only-when-the-floor-is-seen.md))
turn it off and draw with one sample while they
draw ([ADR-0265](../../docs/adr/0265-post-process-anti-aliasing-of-3d-models.md)). A drawer whose meter has no budget
(not the program's) never lowers it itself. The size goes to the meter each tick
(`DrawMeter::model_percent`), and `profile.get` reports it as the drawer's
`model_resolution`, with the frames of the window drawn below 100 as
`model_frames_reduced` (`resolution.rs`'s tests).
It pushes that target, stamped with the tick's time, to every such session. Sessions
on the CPU path get the mix read back, as do JPEG and PNG preview streams'
picture queues (*Preview streams*), and virtual cameras the program; a mix with a
session on the GPU path is read back too while a quality probe is armed on that
session, whose reference frames are those readbacks (ADR-0145), and a readback made
only for the probe that falls behind is no dropped frame, so it is never counted in
the drops (`MixFrame::probe_only`); a mix none of them is fed is not read back.
Outputs' sessions open in NV12, so when every consumer of a mix is one of them (no
camera, no picture queue, no session opened in RGBA8 such as a preview's H.264 at an odd size, no
armed probe, nothing held, and an even size) the mix is converted by `Nv12Converter`
into planes and read back as NV12 (ADR-0117 §4), and the CPU draw converts its frame
with `rgb_to_nv12`; otherwise it is read back as RGBA8, which an NV12 session converts
on its encode thread. A frame read back in one format is not handed to a consumer that
needs the other, so one attached as the format changes waits a tick or two. Each
readback is counted
(`OutputStats::readbacks`, one per mix read back). The readback never waits for the
GPU ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §4): the draw
records it into the mix's `ReadbackRing` of three map-read buffers, kept with the
compositor, and collects whichever earlier ones have mapped, polling without a wait.
The copy out of a mapped buffer is the draw's `jstream-readback` thread's (`Copier`),
whose frame the draw swaps into the mix's, so the render thread copies no pixels; should
the OS refuse that thread, the render thread copies, as before. The frame a mix shows is
then shared with its readers, not copied for each: an encoder session's frame is planes
over the buffer (`push_shared_frame`) and a picture stream's picture is the buffer itself,
so the render thread still copies no pixels however many take the mix (a virtual camera
and an armed probe still take a copy of their own). A buffer a reader holds is not read
into again; the mix keeps up to eight such buffers and takes one back once only it holds
it (`MixFrame::retire`), so a steady run allocates nothing, and past eight the oldest goes
to the collector. A
frame read back goes out a few ticks after it was drawn, with the time it was drawn
for, so it stays on the audio's clock; a tick whose frame is still on its way pushes
nothing, a tick that drew nothing (a failed draw, a fallback opening, a broken stage)
repeats the last frame at the tick, and no push goes back in time
(`MixFrame::push_time`). A readback's latency varies, so two can land on one tick: an
encoder session gets both, the older first (`MixFrame::earlier`), and a picture stream
or virtual camera only the newest. When all three buffers are still on their way the GPU is
behind: a mix that only feeds readbacks skips that tick's composite (its layers kept,
as a mix not due keeps them) and pushes nothing, so the queue doesn't grow. Those
ticks and frames that land behind a repeat are counted in `render_ticks`, unless only
preview streams take the picture: those, and a monitored scene a preview stream shows
(*Preview*), drawn after every mix, skipped when the tick's period ran out before it
began, are counted in the program drawer's `preview_skipped` instead, so the drops a
client shows are only those an output or a virtual camera missed (#1690). A picture only this machine sees gives way to the outputs' before any of that:
a monitored scene, or the program at a size only preview streams take
(`MixFrame::local`, from `VideoTap::local`, never a frame an output's session or a
virtual camera also takes). The draw counts each tick it drew anything out and back in
as it does the conversions, and while the GPU has not finished the tick before, a tick
that has an output's picture to draw skips the local ones (their layers kept, nothing
pushed, counted in `preview_skipped`), so a preview's work never queues ahead of a
stream's frame and the preview's rate falls instead. After `LOCAL_YIELD_TICKS` (15) due
ticks in a row a local picture is drawn anyway, so a preview under a GPU that never
catches up still shows about two pictures a second at 30
(`a_local_picture_gives_way_while_the_gpu_is_behind`,
`only_preview_streams_make_a_picture_local`). A picture of a mix that only preview
streams take is not drawn at all when the tick draws a larger picture of the same mix and
output chain at the same shape (to within a pixel): `Frames::schedule` names that frame
as its `MixFrame::scaled_from` (`scale_source`, the largest such) and makes it due only on
that frame's ticks, and the draw scales it from that frame's output with `Downscaler`
(`jstream-render`) right after drawing it, before anything draws into that output again,
then reads it back or converts it as it would its own composite. It is handled after
the mixes and before the monitored scenes, claims no layers of its own, and misses
(counted in `preview_skipped`) a tick its source gives way or isn't drawn on, so the
scene is never drawn a second time for a preview
(`a_preview_smaller_than_the_program_is_scaled_from_it`,
`a_scaled_picture_is_read_back_from_the_frame_it_is_scaled_from`). A monitored scene,
and a picture an output or a camera takes, are still drawn at their own size. A mix's first draw makes what every later
one uses (pipelines, layers, uploads, its encode targets), so it can run over many
ticks: it is drawn with no readback, and nothing of it is pushed
(`MixFrame::priming`), so a session's first frame is one the next follows on time.
When a tick drew first draws and otherwise only local pictures, the next is drawn on
the next grid tick after it and the ticks it ran over are not counted as skipped, since no output was
owed them; a running preview just misses them (`Frames::only_primed`,
`a_mixes_first_draw_is_not_read_back`, `a_first_draw_beside_a_preview_alone_counts_no_skip`).
A session on the GPU path has its ring of encode targets allocated by the thread that
opens it (`encode_targets`; a preview's in `Program::attach_preview`), not on the render thread's first tick for it, where a
platform's shared textures would lengthen that tick; the tap hands them over and they
become the mix's ring when it has none yet, and are otherwise freed by the collector
(`Frames::add`, `targets_allocated_ahead_become_the_new_mixs_ring`). A refusal leaves
the ring to the render thread, which reports it as before. Each first draw is logged once at `info` with its size and how long its tick took. Every tick falls on the frame grid, multiples
of the base frame period on the media clock (`on_frame_grid`); the first, once a session
arrives, waits for the next grid tick rather than being drawn at once, so a stream's first
two frames are a whole period apart like the rest (#1851), where the live sources' thread plans for them (*Live sources*). Between ticks the render thread sleeps until
the next is due, at most 4 ms at a time, rather than waking every millisecond; it and
the mixer thread take the host's `ThreadPriority` as they start. A mix that stops being drawn hands
its ring to the collector; the rest drop before the compositor and the context. A
target the platform refuses is fatal: the session could not be fed. After a tick's last
submit the draw ends the compositor's tick (`Compositor::end_tick`), which lets go of the
targets it keeps for drawing models that no draw has used for a few seconds
([jstream-render › Resources kept across frames](../jstream-render/README.md#design)),
then ends the cache's frame. On a tick whose end may log the GPU memory line it first
hands the compositor the cache's bytes (`note_cache_bytes`), which the line reports,
and when that line is logged it logs `gpu memory held by the stage` beside it: the
cache's bytes by kind of key (`snapshot::HeldBreakdown`, `kind=textures+attached` in
MiB, retired images apart), and the running filters' count and scratch bytes
(`Chains::filter_bytes`).

**Capture path** (ARCH › GPU pipeline, step 6). Opening the program stage asks the
platform's `GpuInterop` for its device. With one, the render thread's compositor opens on that
`GpuContext`, and the capture backend is asked for a copy of itself on the context
(`Capture::on_context`); a capture started from that copy delivers `GpuFrame`s, which
the render thread samples where they are, with no CPU copy, and counts
(`OutputStats::gpu_captures`). The video-device backend is asked the same
(`VideoDevices::on_context`): a webcam or capture card opens in its uncompressed format on
that copy, and on the CPU backend in the same format when the copy refuses it; MJPEG
always opens on the CPU backend, which decodes it there. A device opens once, shared
with the preview (`runtime/devices.rs`), and the preview reads only CPU frames: when it
joins a device open on the GPU path, the device is closed there and opened again on the
CPU backend in the same format, in place, so the program's capture reads on. A device
the preview has open already, on the CPU path, is refused by the GPU view and shared
through the CPU backend, on CPU frames. Each fallback is logged and keeps the output running on
CPU frames: no device (the fakes, CI, a machine without interop; the compositor then
opens its own device, hardware adapter first with the software one as the fallback), a
backend with no GPU path or one that refuses the context, and a GPU capture that does not start (that capture then runs on
CPU frames). The device is the engine's one context
([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §5): the engine wraps
the platform's interop in `SharedGpu` (`runtime/gpu.rs`), which opens the device once
and lends a clone of the same `GpuContext` to every stage, the preview hub's compositor,
the snapshot thread's and the browser engine. It opens a new one only when the one it
lent is lost (`jstream_render::context_lost`, the watch the context's compositors
share), and tells the engine, which hands the new one to the browser engine; a failed
open is not kept. The preview's and the snapshot thread's compositors on it keep
their own uncaptured wgpu errors (`keeping_own_errors`, #1268), so neither fails the
stage's frames nor takes the stage's errors. `browser` pages paint on it, so the render thread samples them there
too (*Live sources* in Design); the stage lends it to the live sources as it starts and
hands them the engine's context again when it stops, and on a failed open.

The GPU path can also break mid-run: every GPU frame fails to import (a format the
compositor can't take), or the context's device goes away. After 10 composite errors in
a row on the context, a third of a second, the render thread leaves it once. A
`jstream-gpu-fallback` thread hands browser pages the engine's context as it is then, a
new one if this one was lost (that takes the collection lock), and opens the compositor on a device of its own, while the
render thread keeps repeating the last frames and adopting snapshots. Then the render
thread lets go of the frames it holds on the context's device, has the `jstream-capture` thread drop its GPU
backends and start every display and window capture again on the CPU path (a start asked
for before is stopped when it comes back), and takes the new compositor. A webcam or
capture card on the GPU path is stopped and started again on the CPU path, the stop
first, so the device is closed before it opens again. One on the CPU path keeps running
and keeps its frame, and one still starting takes the stream it asked for: most devices
open only once (#734). If that stream is on the GPU path, it is stopped and started
again on the CPU path. Until the re-planned snapshot
arrives, the pages' frames, carrying the context's key, draw nothing on it. The fallback
is logged as a warning and counted (`OutputStats::gpu_fallbacks`). The output fails at
once if the compositor can't open on its own device, the fallback panics, or it isn't
done within the open bound `output.start` uses (10 s): a hung adapter fails the output
instead of freezing it (#577). A fallback thread that times out is left to finish on
its own and drops what it opened; none of it uses the context. Errors that go on after the fallback are counted again from zero
and fail the output as they would on the CPU path. The context itself stays until the
render loop ends.

**A lost device** (#349; a driver reset after a hang, Windows' TDR, a removed GPU) is
one event, not a run of errors. `gpu_draw` asks `Compositor::lost` at the start of
every tick, since calls on a destroyed device can all succeed and a tick that waited
for one to fail could draw on it for good (#1457), and turns a draw that failed on a
lost device into `DrawError::Lost`, as it does a tick that skips a mix's
composite on a full readback ring while the device is lost, since a lost device's maps
may never finish (DX12) and no draw would fail. It also starts each draw with
`Compositor::lost_already`, which reads what wgpu's callback reported without polling: on
lavapipe a destroyed device's submits can go quietly and its maps fail at once, so no
draw fails and the frames stop with no loss counted (#1370). Then the render thread starts the same
switch at once, without counting to 10. On the context, it is the fallback above, so
the captures move to the CPU path. On the render thread's own device, it is a new
device (`open(None)` again, hardware adapter first), and the captures stay where they
are. Meanwhile the output repeats its last frames and stays
`active`. Encoders on the CPU path take the readback, so they don't reopen; a session
on the GPU encode path rules out leaving the context, as below. A virtual camera gets the repeated frame, not its
test pattern. Each loss is logged as a warning and counted
(`OutputStats::gpu_device_losses`; leaving the context also counts in
`gpu_fallbacks`). The third loss within 60 s fails the output instead ("the GPU was
lost ... and the compositor could not reopen"), as does a switch that fails as above.
The render thread then sends a `DeviceLoss` over a channel to `jstream-device-losses`
(`Engine::device_loss_watch`), with the cause, whether it is switching, and the
effect-pack kinds the held shot draws (`Shot::pack_kinds`): the frames submitted just
before the loss drew the same, unless the shot changed in the frame or two a loss takes
to surface. That thread blames and quarantines them ([Design](#design), *Effect
packs*), which takes the packs' and the collection's locks, writes the quarantine file
and publishes a render snapshot without them, and then sends `gpu.device_lost`; the
render thread does none of it. It doesn't adopt the new device until the engine has
handled the loss (`LossHandled`, set once the snapshot is published, or when the loss
is dropped unhandled), and adopts that snapshot first, so a shader that hangs at once
isn't drawn again.

The GPU-time guard (#349, `runtime/pass_guard.rs`) turns a pack kind off before it
hangs the device. The program stage's meter carries a `PassGuard`
(`DrawMeter::guard_passes`; a preview's doesn't), and while it does, the draw asks its
compositor to time each pack kind's pass with timestamp queries
(`Compositor::time_passes`, where the GPU has them). At the start of each tick it hands
the guard the times that came back, a tick or two late and without waiting
(`Compositor::gpu_times`). A kind whose longest pass in a tick ran over half the frame
budget in 30 ticks running (a tick within the limit starts the count again, one with
no time back for it leaves it) goes to `jstream-device-losses` as `GpuEvent::Slow`,
beside the losses (`GpuEvent::Lost`). The engine quarantines it there, as above, and
sends `gpu.effect_slow`; its passes draw until the new snapshot is adopted. The
built-in 3D extras (`ambient_occlusion`, `volumetric_fog`, `screen_space_reflections`)
are timed and counted the same way, under their own kinds; one reported (a kind ID with
no `/`, `PassGuard::take_built_in`) is not sent to the engine but makes the governor
hold economy for the rest of the stage's run, whatever the load or a fixed size
(`Governor::hold_economy`,
[ADR-0247](../../docs/adr/0247-a-3d-extra-that-runs-too-long-holds-the-extras-at-their-cheapest.md),
`a_built_in_kind_is_taken_apart_from_a_packs`, `a_held_economy_stays_whatever_the_load_and_size`).
A GPU without timestamp queries times nothing, and only a device loss guards it.
Each tick then takes the units' GPU times that came back and, one tick in four, times
its own (`DrawMeter::begin_gpu`, closed with `end_gpu` once the tick has drawn), for
`profile.get`'s `gpu_ms` (the Profile paragraph in [Contents](#contents-media)).

A session on the GPU encode path rules the fallback out: its encode targets are the
context's, which a compositor on its own device can't write. If one runs when the
errors reach that count, there is no fallback and the errors run on: the outputs fail
at the 31st in a row, as they did before the fallback existed. If one runs when the
context's device is lost, the outputs fail at once, since nothing can draw into its
targets. Once the render thread has left the context (a fallback, or a lost context
device), it says so to the program stage, which from then on opens each new video
session without the context: on the CPU path, taking the readback like any other, so a
recording started after a fallback encodes and fails nothing (#699). A session that
opens on the GPU path claims the context first, and holds the claim until the render
thread has its tap. A fallback for composite errors that falls due meanwhile waits for
the tap, which then rules it out as above: the session no longer arrives with no encode
targets, and the errors run on to the 31st, as with any session on the GPU path. The
two sides meet at one gate (`GpuGate`): the fallback shuts it and then looks for
claims, and a session claims it and then looks whether it is shut, so one always sees
the other (#733). A lost context device shuts it whatever the claims, so a claimed
session whose tap arrives after the loss fails the stage, as one already attached does.
The claim is taken before the encoder opens, so it also holds a fallback off while an
encoder that ends up on the CPU path is opening.

The render loop drops the held frames, the compositor and the capture streams before
the context, at a fallback and at the end, so the platform's state goes first as
`GpuContext` requires. A pipeline thread being stopped is a `debug` line, and one that
takes 250 ms or more to stop an `info` line naming it and how long it took, so a slow
exit's log says which thread it waited on (#1564).

**Captures** (`runtime/captures.rs`). Opening the program stage starts no capture. Each tick the
render thread compares what the snapshot captures (`Shot::captures`, one key per
source, so two sources showing the same target run two captures; see *Snapshots* in
Design) with what it runs: it asks the pipeline's `jstream-capture` thread to start
each new one, with `Capture::start_with` and the source's `CaptureOptions::for_source`
(the defaults for the primary display that fills an output with no scene). A source
whose `show_cursor` is on asks for the pointer as `CursorCapture::Drawn`, drawn in by
the OS; off, as `Hidden`, left out (WGC's `IsCursorCaptureEnabled`). The engine never
draws the pointer itself. A changed
`show_cursor` is a new key, so that source's capture starts again. The render thread
hands that thread the stream of each one no longer shown, which it drops, so starting and
stopping a capture (OS calls that can block) never run on the render thread. Both go
through channels it never waits on, and it takes the started streams with `try_recv`
([R-RT-002](../../docs/RULES.md#R-RT-002),
[R-RT-003](../../docs/RULES.md#R-RT-003)). After reading the mailboxes it sends each
capture's frame size, only when it changes (the first frame, a resize, and none once the
capture is no longer wanted), on another such channel (`SizeChange`), so a steady size
sends and allocates nothing. A capture restarting after a failure or a move off the GPU
path keeps the size it had until a frame says otherwise. A follow camera
([ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md)) asks a running
capture where the pointer is (`Captures::pointer`, the stream's `CaptureStream::pointer`,
a few OS calls that return at once on Windows and macOS, `None` elsewhere) as it draws;
nothing keeps or sends it. The primary display is looked up when its
capture starts, and so is the active Spout sender for a `spout` source with an empty
`target` (else the first one listed; none running is a failed start, retried). A webcam or capture card is opened on the backends' `VideoDevices`
(shared with the preview thread's captures, `SharedVideoDevices`, which passes a
camera control's read and set straight to the backend; see *Preview streams*
in Design), in the format `device_format` picks from those it lists: on the backend's
GPU view (`VideoDevices::on_context`) when there is one and it takes that uncompressed
format, else on the CPU path; MJPEG always on the CPU path (see *Capture path*). A
capture asking a format other than the one its device is open in switches the shared
device to it for every reader (#1265; see *Preview streams*). The
candidates are frames that arrive
uncompressed as RGBA, BGRA or NV12 (YUY2 is delivered as NV12), the largest of at most
1920x1080 (else the smallest). Then, while the source leaves the rate to the engine, the
rate that suits the program's base rate (`DeviceFormatWant::canvas_fps`, from the source
`Context`'s frame rate, so a change of base rate builds the source again): the base rate
itself (29.97 counts as 30), else its smallest whole multiple, else the slowest rate above
it, else the fastest below it. A device faster than the canvas only captures frames the
program never shows: a 120 fps capture card on a 30 fps canvas cost about a third more
CPU than at 30. Then NV12, which needs no conversion, over RGBA or BGRA, then YUY2, then
MJPEG. An empty `device` is the first device
listed, looked up when it starts. A `remote_camera` source's capture
(`CaptureSpec::Remote`, ADR-0283) is the stream of its device camera's newest decoded
NV12 picture (`Cameras::capture`, [Device cameras](#device-cameras)), on the CPU path,
started once however many sources show it, like a display or a window; it fails to
start where the platform can't decode received video. MJPEG is a candidate when the device offers it and the
platform's codecs make a decoder (`Codecs::capture_decoder`, Media Foundation's on
Windows): one decoder per stream, passed to `VideoDevices::open`. Without a decoder (the default, and Linux and macOS
for now), only uncompressed formats are chosen, so a device that offers only MJPEG
doesn't start. Its paired audio input is recorded by the audio sources' thread (see
*Audio sources* in Design), not here. A
capture that doesn't start, or whose stream reports `DeviceLost` (a
closed window, an unplugged display or webcam), keeps its last frame and is started again 2 s
later on the media clock. Opening a webcam or capture card logs, at `info`, how long
listing its formats and opening it took (`listed_ms`, `opened_ms`), and its first frame
how long it took since the start was asked for (`first_frame_ms`), so a slow first show
can be traced to its step. The frames a stream replaced count in `capture_frames` only
beside a read that took no new frame (see [Drop counts](#drop-counts)). At the end of the render loop the captures are stopped and the
`jstream-capture` thread joined, before the context is dropped.

The mixer thread builds its mixer, polls the media clock and pushes 48 kHz stereo
blocks mixed from the audio sources' inputs, the pages' audio and the media files' sound (see *Audio
sources* in Design), meters each master block's true peak and loudness, and also pushes
each block into the engine's program audio scope for the `waveform` and `spectrum`
sources, and each drawn bus's and source's block into its scope (lock-free rings: no
lock, no allocation; the list of scopes comes through `arc-swap`, see *Audio routing*
in Design), and each bus monitor's block into its feed (the routes come over a
channel, see *Bus monitors* in Design). Once the stage is up, the engine routes the
collection's buses, faders and sends into its mixer until it stops (see *Audio
routing* in Design). Every running output shares that one program stage (capture,
render, mixer, audio inputs); the first `output.start` builds it, unless an H.264
preview stream of the program already has, and it stops once the last output and
the last such stream have let go of it. Starts are serialized, and the preview opens
the stage under the same lock. Encode threads are the
ones inside the encoder sessions: outputs with the same video mix and encoder profile
share one video session (an output with its own video chain would get its own); those of them with no audio chain that carry the master bus share one audio session of
it; an output with an audio chain, or one carrying another bus, has an audio session of
its own that the mixer thread feeds from the output's tap. The render and mixer threads take a new
session's inputs from a channel, never a lock, and hand a finished session's input to
the collector rather than drop it. While the stage has no session and no virtual
camera, or no mix is due on a tick, it draws nothing but still adopts the latest render
snapshot. A virtual camera is fed the program at the canvas size on every camera
tick, which is every base tick at 30 fps and every second one at 60. The program is still drawn on every base tick
while a camera runs, even if no session is on it; its video mix doesn't
apply yet. Every pipeline thread starts under the
`tracing` dispatcher of the call that starts it (`spawn`), so its events go where that
call's do: the global subscriber in a host, a test's own in a test. Each output but a
virtual camera has its own output thread that muxes; a virtual camera's thread converts and
publishes what the render thread sends it through a tap, which the render thread takes
from a channel like a session's input and hands to the collector when it leaves. An output leaving a session others still use takes what is queued for
it and goes; the last one drains the encoders. The output thread muxes FLV and sends
tags to the publish target, or, for a recording output, muxes fragmented MP4 and
writes it to the file, syncing each fragment (writes may block on the disk; the
encoder queues absorb that and drop when full). The `output.start` that opens the
program stage also starts `jstream-stats`, which is not a real-time thread: it emits
`stats.tick` about once a second from the stage counters, and once more when the last
output stops, and `meters.tick` about ten times a second. The stage also starts
`jstream-capture-sizes`, not a real-time thread either: it records each capture size the
render thread sends under the collection lock and announces the sources it changes
(`source.size_changed`, *Source sizes* in [Design](#design)), and when the render thread
lets go of its captures it forgets them all and ends. `Program`'s drop joins it after
the render thread. It also joins `jstream-device-losses`, which hands each lost device
the render thread sends to the engine (the lost-device paragraph above). The render loop counts each tick it composites into the render hub
(`stats.tick`'s `program_frames`), and publishes capture drops and the frames an encode ring
or a GPU that is behind drops (`encode_frames`), and a tick that falls a
whole period behind the clock skips to the current tick and counts the skipped ones in
`render_ticks`. Each frame it draws is timed into its `DrawMeter` (the skipped ticks
too; a tick that fails part-way is discarded), which allocates nothing in a steady
frame and publishes one snapshot of its totals about once a second, and the cameras its
frame drew its scenes through when they change (at most 20 times a second, and 4 while
they don't), the meter's only allocations, handing what they replace to the collector
(*Profile* in [Contents: media](#contents-media)). The render thread uploads no 3D model: its draw's `Chains` asks the
`jstream-models` thread for each (`Chains::upload_models_aside`, see *Snapshots*;
[ADR-0177](../../docs/adr/0177-models-upload-off-the-render-thread.md)). After its draws it
uploads the warm scenes' stills its cache holds no texture of, from held pixels only
(`snapshot::keep_warm_stills`, see *Snapshots*; ADR-0212). None of those threads lock the collection: the render thread reads the
render snapshot and then the live values on the parameter channel, which it draws over
it, and what the render and mixer threads let go of (replaced snapshots and live
values, the warm scenes' replaced lists of captures, models and stills, GPU images, replaced profile totals, finished sessions' inputs, the frame buffers and encode targets of a
mix no session needs any more, replaced lists of bus and source scopes) goes to the program stage's
`jstream-collector` thread. `output.stop` during `starting` cancels that start and
emits `stopped` only after the start has dropped its threads. The render and mixer
threads catch a panic at their boundary ([R-RT-006](../../docs/RULES.md#R-RT-006)); a
capture error or a missing frame repeats the last one, and a render panic repeats the
last frame until teardown. A fatal error on the render, mixer or output thread (a
publish or recording write failure, an encoder stream that ends before stop, a render
or mixer panic) is a channel message to a watcher the control thread started; the
watcher emits `failed` and stops the pipeline. A program-stage failure reaches every
running output. Frame hand-off is the encoder session queues. The audio and outputs
snapshots are still rows of the ARCH thread table, not this cut. The mixer also has its own collector, which frees input rings, their counters and
their own blocks, removed buses' state, and removed filter chains and filters. The program stage's
`jstream-audio-sources` thread opens and closes the audio sources' inputs as the
collection changes (see *Audio sources* in Design); it takes no engine lock and is
joined, and every input closed, after the mixer thread stops. A media file's input is
fed by that source's `jstream-media-audio` thread, which `jstream-sources` starts when
the input opens and joins when it closes.
