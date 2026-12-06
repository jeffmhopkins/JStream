# Architecture

This is the map of JStream: its shape, the principles that hold it together, where each
part lives and how data moves through it. It describes what is unlikely to change often.
Detail lives beside the code: the README of each crate, and the rustdoc on its items. If
this document and the code disagree, fix one of them in the same pull request
([R-DOC-004](RULES.md#R-DOC-004)). Why things are the way they are is in
`docs/DECISIONS.md`.

<a id="shape"></a>
## Shape of the system

```
   clients: depend only on jstream-control and jstream-protocol (R-ARCH-003)
   ┌──────────────────────────────────────────────────────────────────────────────┐
   │ jstream-ui (Leptos, WASM)   jstream-mcp (MCP tools)   jstream-cli   others   │
   └───────────────┬──────────────────────────────────────────────────────────────┘
                   │  Control trait: in-process, or over an authenticated WebSocket
                   ▼
┌───────────────────────────── jstream-core :: Engine ─────────────────────────────┐
│ command bus → state (rev N) → events      per-client undo · audit log · persist  │
│                                                                                  │
│ VIDEO  sources → render (wgpu: geometry, crop, effects, 3D) → video mixes ─┐     │
│ AUDIO  sources → resample → mixer (sends → buses → filters)  → buses      ─┤     │
│                                                                            ▼     │
│        master and output chains → shared encoder sessions → packet streams       │
│        outputs: RTMP(S) · recording · virtual camera · cast                      │
└──────────────────────────────────────────────────────────────────────────────────┘
                   ▲ platform traits (capture, audio I/O, codecs, virtual camera,
                   │ clock, GPU interop, credential stores); backends injected by the host
     ┌─────────────┴──────────────┬────────────────────────┬───────────────────────┐
     │ jstream-platform-windows   │ jstream-platform-macos │ jstream-platform-linux│
     └────────────────────────────┴────────────────────────┴───────────────────────┘
```

The engine is a library. Hosts are thin binaries under `apps/` that pick a platform crate,
build an `Engine` and put interfaces in front of it:

| Host | What it is |
|---|---|
| `jstream-desktop` | The desktop app. A Tauri shell runs the engine in-process; its webview UI talks to it over the same authenticated localhost WebSocket a remote client uses, so there is one code path |
| `jstream-daemon` | The headless engine. Serves the WebSocket API, MCP over HTTP and the web UI's files |
| `jstream-cli` | A remote client of a running engine, and a stdio MCP proxy to it. Never links the engine |

Two more binaries are not hosts but helper processes the engine starts:
`jstream-browser-helper` runs CEF for browser sources in a sandbox, and
`jstream-plugin-host` runs one CLAP plugin instance. Neither speaks the control protocol.
Each host also starts its own executable again as a media-file host, one per open media
file, so the OS's parsers never run in the process that holds the keys and the token, and
each host confines itself with the platform's sandbox before it reads its file.

<a id="principles"></a>
## Core principles

1. **One API.** Every capability is part of `jstream-protocol`. The UI, agents, the CLI and
   third parties all use it, and nothing has a private side door
   ([R-ARCH-001](RULES.md#R-ARCH-001)).
2. **Library first, thin hosts.** Interfaces (server, MCP, CLI, UI) never link the engine;
   the apps wire them together ([R-ARCH-003](RULES.md#R-ARCH-003)).
3. **Strict layers.** A crate depends only on crates in strictly lower layers
   ([R-ARCH-002](RULES.md#R-ARCH-002)); `cargo xtask lint-deps` checks it.
4. **Outputs are decoupled from scenes.** Outputs consume *video mixes* and *audio
   buses*, never scenes directly.
5. **Edits are separate from actions.** State edits are typed, undoable and batchable;
   actions (go live, switch scene) are side effects and are neither.
6. **Real-time paths are protected.** The audio and render threads never allocate, lock
   or wait on I/O ([R-RT-001](RULES.md#R-RT-001), [R-RT-002](RULES.md#R-RT-002)).
7. **Platform code is quarantined.** `unsafe` lives only in the crates that declare it
   ([R-UNSAFE-001](RULES.md#R-UNSAFE-001)), marked in the [crate map](#crate-map).
8. **Headless and deterministic.** The whole engine runs with a software GPU adapter, a
   fake clock and fake devices, so it is tested without hardware.
9. **Authenticated by default.** Every control listener requires a token and checks
   `Host`, and `Origin` when one is present ([R-SEC-002](RULES.md#R-SEC-002)).
10. **End-product agnostic.** JStream is a general compositor. Nothing in the product is
    specific to one show or scene.

<a id="repo-layout"></a>
## Repository layout

```
Cargo.toml             workspace: members, shared dependencies, [workspace.lints]
crates/                library crates, flat, every name prefixed `jstream-`; shaders, fonts
                       and schema snapshots live in their crate
apps/                  host binaries and helper processes (thin)
xtask/                 repository tooling: docs, lint-deps, governance, dist, perf, schema
fuzz/                  cargo-fuzz targets (own workspace and lockfile)
vendor/                patched third-party crates
integrations/          integrations that ship outside the apps
scripts/               hardware-pass, release-pass and per-OS install and bundle scripts
docs/                  architecture, rules, decisions, guides and process docs
.github/               workflows, their tests, issue and pull request templates
CLAUDE.md  REVIEW.md   the builder and reviewer agents' entry points
```

`xtask` is tooling and sits outside the layers.

<a id="crate-map"></a>
## Crate map

Generated by `cargo xtask docs generate` from each crate's `Cargo.toml`: its
`description`, and `layer` and `unsafe_allowed` from `[package.metadata.jstream]`. Edit
the manifest, not this table. The same rows, with `xtask`, are the
[crates reference](reference/crates.md). A crate may depend only on crates in strictly
lower layers.

<!-- @generated begin crate-map -->
| Layer | Crate | What it is | `unsafe` |
|---|---|---|---|
| 0 | [`jstream-aac`](../crates/jstream-aac/README.md) | JStream's AAC-LC encoder in safe Rust: MPEG-2 AAC LC tools only, encode only. | no |
| 0 | [`jstream-anim`](../crates/jstream-anim/README.md) | The JStream keyframe-scene and motion model: a variant's overrides with their inverses, effective values over the live parent, the plan for a switch between keyframes, motion modifiers and timelines. | no |
| 0 | [`jstream-cast`](../crates/jstream-cast/README.md) | Google Cast sender pieces for the cast output: the Cast v2 message framing, the sender session, the mDNS records that find devices, and the live HLS playlist. | no |
| 0 | [`jstream-media`](../crates/jstream-media/README.md) | Media value types: timestamps, pixel formats, video frames, audio buffers, encoded packets and 3D models. | no |
| 0 | [`jstream-midi`](../crates/jstream-midi/README.md) | JStream's MIDI model: parsing MIDI 1.0 messages, and the tempo and transport a MIDI clock gives. | no |
| 0 | [`jstream-plugin-proto`](../crates/jstream-plugin-proto/README.md) | The versioned shared-memory contract between the JStream mixer and its out-of-process CLAP plugin host. | no |
| 0 | [`jstream-types`](../crates/jstream-types/README.md) | Core value types: IDs, math, color, rational time, units. | no |
| 0 | [`jstream-vcam-proto`](../crates/jstream-vcam-proto/README.md) | The versioned shared-memory contract between the engine and the virtual camera DLL. | no |
| 0 | [`jstream-visca`](../crates/jstream-visca/README.md) | JStream's VISCA format: PTZ camera commands, inquiries and replies, and VISCA-over-IP framing, for both directions. | no |
| 1 | [`jstream-jtunnel`](../crates/jstream-jtunnel/README.md) | The JTunnel wire format and discovery records, for receiving a DAW's audio, MIDI and live data over the network. | no |
| 1 | [`jstream-platform`](../crates/jstream-platform/README.md) | Platform backend traits: video capture, audio I/O, encoders and decoders, the virtual-camera sink and the media clock. | no |
| 1 | [`jstream-protocol`](../crates/jstream-protocol/README.md) | The JStream control API: commands (edits and actions), queries, events, errors and their JSON Schema. | no |
| 2 | [`jstream-audio`](../crates/jstream-audio/README.md) | The JStream real-time audio mixer: adaptive resampling of each input onto the engine time line, a send matrix into stereo buses with filter chains, the master chain and output taps, and the broadcast meters. | no |
| 2 | [`jstream-control`](../crates/jstream-control/README.md) | The JStream Control trait: the async API every client (CLI, MCP, UI) uses to talk to the engine. | no |
| 2 | [`jstream-crash`](../crates/jstream-crash/README.md) | Local crash reports for the JStream apps: the panic hook, secret redaction by digest, the report format and pruning. | no |
| 2 | [`jstream-graph`](../crates/jstream-graph/README.md) | The JStream scene graph: sources, scenes and items, atomic edit batches with inverses for undo, and the state revision. | no |
| 2 | [`jstream-mux`](../crates/jstream-mux/README.md) | Pure-Rust container muxers: FLV for RTMP, with AMF0 and H.264/AAC framing helpers, and MP4 and fragmented MP4. | no |
| 2 | [`jstream-platform-linux`](../crates/jstream-platform-linux/README.md) | Linux platform backends: the CLOCK_MONOTONIC media clock, ScreenCast portal and PipeWire capture with DMA-BUF import into Vulkan, V4L2 webcams and capture cards, PipeWire and ALSA audio, VA-API and OpenH264 codecs, media files, the Secret Service, the v4l2loopback virtual camera, and the backend set that chooses between them. | **yes** |
| 2 | [`jstream-platform-macos`](../crates/jstream-platform-macos/README.md) | macOS platform backends: the mach_absolute_time media clock, ScreenCaptureKit capture, Core Audio and process taps, AVFoundation webcams and media files, VideoToolbox/AudioToolbox codecs, Metal GPU interop and the Keychain secret store. | **yes** |
| 2 | [`jstream-platform-windows`](../crates/jstream-platform-windows/README.md) | Windows platform backends: the QPC media clock, WASAPI audio I/O, WGC capture, Media Foundation webcam capture and codecs, direct NVENC and AMF encoders, GPU interop, the Credential Manager store for stream keys and the virtual camera's engine side. | **yes** |
| 2 | [`jstream-plugin-clap`](../crates/jstream-plugin-clap/README.md) | A safe wrapper over the CLAP audio plugin ABI, for JStream's out-of-process plugin host. | **yes** |
| 2 | [`jstream-render`](../crates/jstream-render/README.md) | The JStream GPU compositor: scenes, nested scenes, effects and 3D drawn with wgpu in linear light, and colour conversion for the encoders. | no |
| 2 | [`jstream-vcam-windows`](../crates/jstream-vcam-windows/README.md) | The virtual camera's COM media source DLL, loaded by the Windows camera Frame Server. | **yes** |
| 2 | [`jstream-youtube`](../crates/jstream-youtube/README.md) | Google OAuth for installed apps (loopback redirect with PKCE) and the YouTube Live API client: broadcasts, streams, binding, transitions and stream health. | no |
| 3 | [`jstream-browser`](../crates/jstream-browser/README.md) | Browser sources' engine: the BrowserBackend seam, pages' audio hand-off and custom CSS, the CEF backend that drives the sandboxed browser helper (Windows, Linux and macOS, feature `cef`), and the helper's CEF code (feature `helper`). | **yes** |
| 3 | [`jstream-effects`](../crates/jstream-effects/README.md) | WGSL effect packs: effect.toml manifests, WGSL validation with naga, pack parameters as kind descriptors, and hot reload. | no |
| 3 | [`jstream-encode`](../crates/jstream-encode/README.md) | Encoder sessions: one platform encoder on its own thread, fed through a bounded queue, fanning packets out to any number of outputs. | no |
| 3 | [`jstream-mcp`](../crates/jstream-mcp/README.md) | The JStream MCP server: tools generated from the protocol, served over any `Control` session. | no |
| 3 | [`jstream-plugin-wasm`](../crates/jstream-plugin-wasm/README.md) | The wasmtime host for JStream's sandboxed WASM automation plugins, which call the API through Control. | no |
| 3 | [`jstream-ui`](../crates/jstream-ui/README.md) | The JStream web UI: a Leptos app compiled to WASM that drives the engine over its WebSocket API. | no |
| 4 | [`jstream-outputs`](../crates/jstream-outputs/README.md) | Stream outputs: the RTMP publish client, the recording file sink and the cast output's sockets. | no |
| 4 | [`jstream-server`](../crates/jstream-server/README.md) | The JStream HTTP/WebSocket server: serves the control API over an authenticated localhost WebSocket, in front of any `Control` session. | no |
| 4 | [`jstream-sources`](../crates/jstream-sources/README.md) | Source kinds: the `Source` trait, the kind registry that supplies descriptors to the engine, and every built-in kind. | no |
| 5 | [`jstream-core`](../crates/jstream-core/README.md) | The JStream engine: owns the scene graph, executes protocol calls and serves them in-process through `InProcessControl`. | no |
| 6 | [`jstream-browser-helper`](../apps/jstream-browser-helper/README.md) | The browser helper: the DLL CEF's bootstrap exe loads on Windows, and an executable on Linux and macOS, running CEF's browser process for browser sources with the sandbox on. | **yes** |
| 6 | [`jstream-cli`](../apps/jstream-cli/README.md) | The JStream command-line client: drives an engine through the Control trait. | no |
| 6 | [`jstream-daemon`](../apps/jstream-daemon/README.md) | The headless JStream engine host: runs an engine and serves its WebSocket API on localhost. | no |
| 6 | [`jstream-desktop`](../apps/jstream-desktop/README.md) | The JStream desktop app: a Tauri window showing the web UI, with the engine in-process. | no |
| 6 | [`jstream-plugin-host`](../apps/jstream-plugin-host/README.md) | The out-of-process CLAP plugin host: runs one CLAP audio effect for one JStream filter, over a shared-memory block. | no |
| 6 | `jstream-ui-e2e` | Test harness for the web UI's end-to-end tests: jstream-control's MockEngine behind jstream-server, serving a trunk build of the UI. | no |
<!-- @generated end crate-map -->

How the layers read, bottom to top:

- **0: pure models and formats.** No I/O, few or no dependencies: types, media buffers,
  codecs and wire formats written in safe Rust, shared-memory contracts.
- **1: the API and the platform seam.** `jstream-protocol` is the API;
  `jstream-platform` holds the backend traits the platform crates implement.
- **2: subsystems and backends.** The graph, renderer, mixer, muxers, the client
  `Control` and the three platform crates.
- **3: services over the subsystems.** Encoding, effect packs, MCP, browser sources, WASM
  plugins, and the UI (which sees only protocol and control).
- **4: sources, outputs and the server.**
- **5: the engine.** `jstream-core` owns the threads and the clock and wires everything.
- **6: binaries.** The apps, and the UI's end-to-end test harness.

Splitting rule: split a crate only when compile time, `unsafe` isolation or a dependency
boundary requires it, and record why ([R-ARCH-005](RULES.md#R-ARCH-005)).

<a id="data-model"></a>
## Data model

The engine's state is a **collection**: one JSON document, the project file, with a
`schema_version` and a revision `rev` that every applied edit batch increments by one.
Its model and edits live in `jstream-graph`.

```
Collection { canvas, base_fps, blending, rev }
├── sources        Source { id, kind, settings, filters { video[], audio[] }, audio? }
├── scenes         Scene { id, role: scene | group, variant_of?, overrides, camera?,
│                          filters, timelines[], items[] }
│                  SceneItem { id, source_id, geometry, crop, visible, opacity, blend,
│                              effects[], transition, motion[] }
├── folders, labels                    organisation only; never changes rendering
├── hotkeys, bindings, value_bindings  keys, MIDI and data driving actions and values
├── channels, shows                    combined live values; run orders of scenes
├── transitions    { presets[], default }
├── video_mixes    VideoMix { input: Scene(id) | Program | Preview, resolution, fps_divisor }
├── audio          master bus, buses (filters, fader, monitor), sends source → bus
├── encoders       EncoderProfile { codec, rate control, … }
├── master         filters { video[], audio[] } applied to everything leaving JStream
└── outputs        Output { kind, video_mix, audio_buses, encoder_profile, filters }
                   kind: RTMP(S) · recording · virtual camera · cast
```

The exact types are the protocol's, and their schema is the reference. What holds across
them:

- **Runtime state is not collection state.** The program and preview scenes, a running
  transition, live values during a drag, source sizes and output status are runtime
  state: they change no `rev` and are not saved.
- **A source is one instance.** One capture, one decoder, however many scenes place it.
  Placing an existing source adds a *reference* that shares everything but its own
  placement; *duplicate* makes a new source, and a placement of it is a *clone*.
- **Canvas and geometry.** The collection's `canvas` is every scene's coordinate space in
  pixels, and a video mix scales it to its resolution. An item's geometry is its box on
  the canvas, with rotation, flips and 3D tilt, turn and depth. A scene with a `camera`
  is a **3D scene**: its items are poses in one space seen through the camera.
- **Scenes nest.** A source of kind `scene` draws another scene. The graph refuses any
  edit that would close a cycle, through items, settings references or keyframe parents.
- **Groups and keyframe scenes.** A group is a scene marked `group` that shares its
  parent's space. A keyframe scene (`variant_of`) has no items of its own: it overrides
  its parent's items field by field, and switching between keyframes of one family
  animates the difference.
- **Motion is evaluated, never written back.** An item's motion modifiers and a scene's
  timelines are evaluated per frame on top of the stored values.
- **Filters belong to their owner.** A source's video and audio chains apply wherever it
  is used. Scenes, items, the master stage and each output own video chains too, and the
  master and outputs own audio chains. Filter, source and transition kinds are described
  by **kind descriptors**: built in, from an effect pack, or from a CLAP plugin. Settings
  are checked against the descriptor, and references inside them are typed, so the graph
  sees them in cycle checks and refuses to delete what is still referenced.
- **Audio graph.** Sources feed buses through post-fader sends; buses feed outputs and
  monitors, never other buses. A source's activity gain follows whether it is shown on
  program. A sidechain key is an edge, so key cycles are refused like scene cycles.
- **Deletes are explicit.** A delete that something still refers to is refused with the
  list of blockers; `delete.plan` returns the batch that removes a thing and everything
  that refers to it.
- **Secrets never enter the collection.** Stream keys live in the OS credential store
  ([R-SEC-001](RULES.md#R-SEC-001)).
- **Undo** primitives (an edit and its inverse) live in `jstream-graph`; per-client undo
  stacks live in `jstream-core`, so no client undoes another's work.

<a id="threading"></a>
## Threads, clock and sync

**Clock.** One monotonic **media clock**, derived from the OS high-resolution counter.
Every device timestamp is mapped into it, and no device is the master, so unplugging a
device never breaks the timeline. Each audio input is resampled adaptively onto the
engine's time line, with its drift estimated from its timestamps. Video has one **base
frame rate**, and every mix runs at the base rate divided by an integer.

| Thread | Runs | Rules |
|---|---|---|
| Control (tokio) | Commands, the server, MCP, network I/O | May allocate and await. Reaches the real-time threads only through lock-free channels and snapshots |
| Audio (one per device stream) | Device I/O, resampling into a ring per input | [R-RT-001](RULES.md#R-RT-001); OS pro-audio priority where there is one |
| Mixer | Sends, buses, filters in audio-graph order, latency compensation, meters | [R-RT-001](RULES.md#R-RT-001) |
| Render | Composites every mix on each base-rate tick, and the monitored scenes previews show | [R-RT-002](RULES.md#R-RT-002). A missing source frame repeats the last one; the program never waits for a preview |
| Readback, model upload | Copy frames out of the GPU, upload 3D models, for the render thread | Never block the render thread, which hands work over on channels |
| Encode (one per session) | Encodes, then fans packets out to outputs | [R-RT-002](RULES.md#R-RT-002). Bounded queues; drops are counted ([R-RT-004](RULES.md#R-RT-004)) |
| Preview | Encodes and sends preview streams of frames the render thread drew | Not real-time; a slow client loses frames, not the engine's time |
| Capture (per source) | Platform callbacks into a single-slot "latest frame" mailbox | [R-UNSAFE-005](RULES.md#R-UNSAFE-005) |
| Pilot | Steps the pilots (`pilot.*`) at a fixed 120 Hz while one is on, and publishes their poses as live values | Not real-time; the render thread draws between the last two steps and steps nothing itself |
| Collector | Frees what a real-time thread released | [R-RT-003](RULES.md#R-RT-003) |

**State to the real-time threads.** Each subsystem (render, audio) gets its own immutable
snapshot through `arc-swap`, rebuilt only when that subsystem's state changes; the
render thread loads it without a lock. Continuous changes (a fader move, a drag) bypass
snapshots as **live values** on lock-free parameter channels, and one batch commits the
gesture at its end. Each real-time thread publishes the generation of the snapshot it
adopted, so the control side releases a gesture's live values only once every reader has
caught up, and no frame shows the old value in between.

**GPU resources** are owned by `jstream-render`, keyed by ID, created when a snapshot
references them and freed after the GPU has finished the last frame that used them.

**Audio timing.** Every audio filter reports its latency, and the mixer delays the
shorter paths so inputs line up. Output blocks are stamped with the media time of their
input, and muxers interleave by timestamp, so filter latency never shifts A/V sync.

**CLAP plugins** run out of process, one `jstream-plugin-host` process per filter
instance, with audio crossing in shared-memory rings (`jstream-plugin-proto`). The mixer
never waits for a host: it writes block *n* and reads processed block *n − d*. A late
block is bypassed with a crossfade and counted, and a host that dies is restarted while
the mixer bypasses it.

Each subsystem's runtime, as built, is described beside its code, in the README and
rustdoc of `jstream-core` and `jstream-audio`. Neither may contradict this model; a change
that would contradict it edits this section in the same pull request.

<a id="protocol"></a>
## Control protocol

`jstream-protocol` is the API. Its JSON Schema is generated from the Rust types, and the
checked-in snapshot is the reference and the API review
([R-TEST-002](RULES.md#R-TEST-002)). Versioning follows
[R-API-001](RULES.md#R-API-001).

- **Envelope.** JSON messages tagged by `type`. A `hello`/`welcome` handshake exchanges
  the protocol version; each `request` gets exactly one `response` or `error`, and
  `event`s arrive at any time. Oversized requests are refused, not fatal.
- **Edits** change the collection. They are always sent in an atomic batch, which can
  carry an `expected_rev` and an idempotency key ([R-API-004](RULES.md#R-API-004)), and
  each applied batch increments `rev` once.
- **Actions** have side effects (start an output, switch the program scene, play a
  timeline). They are never undone or batched; a *script* runs several in order.
- **History** (`history.undo`, `history.redo`) is per client, and refuses with
  `undo_conflict` rather than overwrite another client's later change.
- **Queries** read state (`state.get` returns it with its `rev`), describe kinds and
  their settings schemas, plan deletes, list devices and capture targets, take a
  `video.snapshot` of the program as a PNG, and report where frame time goes
  (`profile.get`).
- **Events** report changes (`state.changed { rev }`, output state, the program scene),
  running statistics (`stats.tick`, with every drop counter) and audio levels
  (`meters.tick`).
- **Live values** carry a gesture in progress, and one batch commits it.
- **Errors** carry a stable machine-readable `code`, detail fields and a message. A
  refused delete lists every reference that blocks it.
- **Binary streams** use WebSocket binary frames: preview video of the program, a scene
  or a source (H.264, JPEG or PNG), and, the other way, a paired phone's camera. Each
  frame is a fixed header and a picture, and every queue drops to the next keyframe when
  full, so a slow client still decodes what it gets.
- **Transport.** The `Control` trait is implemented in-process by `jstream-core` and over
  WebSocket by `jstream-control`, natively and in the browser. `jstream-server` serves
  the API in front of any `dyn Control`, on loopback by default, with the token required
  and `Host` and `Origin` checked. A host may also open a **network listener**: TLS
  only, admitting paired devices and never the control token.
- **Slow clients** get a bounded event buffer. On overflow the server drops queued
  events, sends one `events.dropped` notice, and the client re-reads state. Answers are
  never dropped, and one slow client never slows the engine or another client.

<a id="mcp"></a>
## MCP

`jstream-mcp` exposes the protocol to agents over `dyn Control`. `jstream-cli mcp` serves
it over stdio, and `jstream-server` over streamable HTTP at `/mcp` on the control port,
behind the same token, `Host` and `Origin` checks as the WebSocket API.

- **Tools are grouped by protocol noun**, not one per command, and are generated from the
  protocol. `describe_api` returns detailed schemas on demand, so an agent's context
  stays small. A compact profile, for small local models, offers instead the ops a show
  uses most as tools of their own and one `run` tool for every other op by name.
- **Some operations are for people only** and get no tool: signing in to accounts,
  installing or granting plugins, re-enabling a quarantined effect pack, downloading a
  codec under its licence, admitting a new agent, and a phone's camera stream.
- **Events** reach agents through the `events` tool: the engine's events after a cursor,
  from a bounded buffer that reports what it dropped. High-rate statistics and meters are
  kept apart as their newest value, so they never evict state events.
- **Agents look with images.** MCP has no binary channel, so preview streams are refused;
  an agent reads `video.snapshot` and frame sheets as image content, capped in size.
- **Annotations and outside text.** Every tool carries MCP annotations derived from its
  operations (read-only, destructive, open-world), so a client can ask the person before
  an agent goes live or loads a web page. The steps that change what is on air or replace
  the project are refused unless the agent sends the `rev` of its latest look. Text from outside JStream (window titles,
  device names, remote errors) is marked as data, never instructions
  ([R-SEC-005](RULES.md#R-SEC-005)).
- **Access** is full and always authenticated. Every agent call goes to the audit log
  with the client's name, and undo is per client, so an agent never undoes the person's
  work.
- **Server instructions** tell an agent how to build graphics that look finished and to
  check each step with a snapshot.

Tool names follow [R-API-002](RULES.md#R-API-002).

<a id="gpu-pipeline"></a>
## GPU pipeline

One wgpu device, owned by `jstream-render`, composites every mix in **FP16 linear light**.
Output is BT.709 limited range by default.

1. **Capture** delivers GPU textures where the platform allows: shared textures on
   Windows (D3D11 into D3D12), IOSurface-backed Metal textures on macOS, DMA-BUF imports
   into Vulkan on Linux. The `unsafe` imports live in the platform crates.
2. **Upload** covers what arrives on the CPU (images, decoded media, software paints),
   converted with a compute pass. An unchanged frame is never uploaded again.
3. **Composite** each mix: its scenes in stacking order, nested scenes drawn into layers
   at a bounded depth, scene filters on a scene's composite, item effects over the item's
   box, and blend modes in the collection's blending space. A 3D scene draws through its
   camera, with depth for 3D models, lighting, shadows, reflections and depth of field.
4. **Master and output chains**: for each output, mix → master video chain → the
   output's own chain. The master runs once per mix however many outputs use it.
5. **Convert** to NV12 or P010 on the GPU, written straight into the encoder's planes.
6. **Encode** on the hardware encoder where one opens, sharing the texture back without a
   copy, or on a software encoder.
7. **Fallbacks** to CPU readback and upload are counted in the statistics.

**Encoder sharing.** Outputs with no video chain of their own share one encoder session
per (mix, encoder profile); an output with a chain gets its own. Hardware session limits
differ by GPU, so the engine reports which outputs share and never guesses the limit.

**Device loss.** A GPU reset takes everything made on the device with it. The compositor
detects it, rebuilds on a new device, and reports it; an effect pack that caused it is
quarantined until a person re-enables it.

**Transitions** run on the render thread between two scenes: cut, fade, move (pairing
items that place the same source and interpolating them) and stinger. Each is a kind
with a descriptor, so a new one needs no protocol change.

<a id="browser-source"></a>
## Browser source

A browser source is a CEF off-screen browser, built in `jstream-browser`. CEF never runs
in the engine's process: the engine starts `jstream-browser-helper`, a sandboxed helper
process, and drives it over named pipes on Windows or a socket pair on Linux and macOS.
On Windows the helper hands over GPU textures, copied into textures it shares with the
engine; on Linux and macOS it paints in software and hands over CPU frames. A page's
audio becomes a mixer input of its source.

A page talks to JStream only through a narrow page API that a person grants per source,
and its requests go through the source's request policy. Hosts turn browser sources on
with their `cef` feature, and the helper is built in a separate build so CEF never links
into the engine.

<a id="persistence"></a>
## Persistence, config and secrets

Project files live wherever the person saves them (`Documents/JStream` to start).
Everything else the engine keeps is in the **data directory** that `jstream-platform`'s
`paths` module finds. Every file is replaced atomically, and one that can't be read is
logged and read as its default.

- **Project files** are collections: JSON with a `schema_version` and forward
  migrations in `jstream-graph`, which checks a loaded file as it checks edits. A newer
  file is refused by an older engine rather than half-loaded. A project changes on disk
  only when it is saved; until then unsaved changes are kept in a recovery file that the
  next open restores. Asset paths are stored relative to the project or the app's asset
  folder where they can be, so a moved setup still finds its files.
- **Kind versions.** Each stored source, filter and transition preset records its kind's
  descriptor version. A kind that isn't available yet (an effect pack or plugin not
  loaded) keeps its settings verbatim and is bypassed until it appears.
- **Engine settings** in the data directory: recent projects, installed WASM plugins, UI
  settings shared by every UI, warm scenes, 3D rendering switches, the last recording's
  encoding.
- **Secrets** (stream keys, account tokens) are kept in the OS credential store, scoped
  by the project file's path, so a shared project reaches no one's keys. On Linux without
  a Secret Service they fall back to a user-only file ([R-SEC-001](RULES.md#R-SEC-001)).
- **Control token:** for a host that lets outside clients in, a random token in a
  user-only `token` file in the data directory (the daemon's is wherever `--token-file`
  points). A host reuses the token it finds there and makes a new one when the file is
  gone, so deleting the file rotates it.
- **Logs and crash reports** stay local, in the data directory, with registered secrets
  redacted ([R-SEC-004](RULES.md#R-SEC-004)).

<a id="packaging"></a>
## Packaging

`xtask` builds every package. Each bundles the release web UI beside the binaries.

- **Windows: a portable zip** (`cargo xtask dist`). Unzip and run; no installer, no
  admin. It holds the desktop app, the daemon, the CLI, the plugin host, the virtual
  camera's DLL and, in a `browser` folder, the CEF runtime with the browser helper. State
  lives in the user's app-data folder, or beside the exe when a `portable` marker is
  present. Release builds link the C runtime statically and need only OS components.
- **Linux: a `.deb` and an AppImage** (`cargo xtask dist-linux`), with the browser
  helper's folder from `cargo xtask browser-linux`.
- **macOS: an app bundle** built by the scripts in `scripts/mac/`, with CEF's framework
  and helper apps inside it.

**Virtual camera on Windows.** Registering it is an explicit opt-in that costs one
elevation prompt: the elevated step copies the DLL into a protected folder and registers
that copy, never the one in the user-writable app folder. On Linux the virtual camera is
a v4l2loopback device the user loads.

How a release is cut and tested is in [docs/process/](process/).
