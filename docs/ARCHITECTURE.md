<!-- @doc
id = "ARCH"
title = "Architecture"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Architecture

This document is the map. The reasons behind each choice are in the ADRs under
[`adr/`](adr/). If this document and the code disagree, fix one of them in the same PR
([R-DOC-004](RULES.md#R-DOC-004)).

<a id="shape"></a>
## Shape of the system
<!-- @section
covers = ["apps/*/Cargo.toml#jstream-meta", "apps/*/src/main.rs"]
depends_on = ["docs/adr/0001-library-first-engine.md", "docs/adr/0045-leptos-web-ui.md"]
-->

```
   clients — depend only on jstream-control + jstream-protocol (R-ARCH-003)
   ┌──────────────────────────────────────────────────────────────────────────────┐
   │ jstream-ui (Leptos→WASM)   jstream-mcp (MCP tools)   jstream-cli   3rd party │
   └───────────────┬──────────────────────────────────────────────────────────────┘
                   │  Control trait: in-process (InProcessControl), or WebSocket + token
                   │  (JSON messages, including video.snapshot's PNG; binary frames: preview)
                   ▼
┌───────────────────────────── jstream-core :: Engine ─────────────────────────────┐
│ command bus → state (rev N) → events      per-client undo · audit log · persist │
│                                                                                  │
│ VIDEO  sources → render (wgpu: transform/crop/effects) → video mixes ─┐          │
│ AUDIO  sources → resample → audio (sends → buses → filters) → mixes  ─┤          │
│                                                                      ▼          │
│              shared encoder sessions (encode) → packet streams → outputs        │
│              outputs: RTMP(S) [generic | YouTube-bound] · record · virtual cam  │
└──────────────────────────────────────────────────────────────────────────────────┘
                   ▲ platform traits (capture, audio I/O, encode, decode, vcam sink,
                   │ clock, GPU interop); concrete backends injected by core
     ┌─────────────┴──────────────┬────────────────────────┬──────────────────────┐
     │ jstream-platform-windows   │ jstream-platform-macos │ jstream-platform-linux│
     └─────────────┬──────────────┴────────────────────────┴──────────────────────┘
                   │ cross-process frames (shared texture + fence)
     ┌─────────────┴────────────────────────────────────┐
     │ jstream-vcam-windows (COM media source DLL,      │  loaded by the Windows
     │ an admin-only copy, registered only on opt-in)   │  Frame Server service
     └──────────────────────────────────────────────────┘
```

| Host (`apps/`) | What it is |
|---|---|
| `jstream-desktop` | Tauri shell. The engine runs in-process. The webview UI connects to it over the same authenticated localhost WebSocket used remotely, so there is one code path. It runs on Windows (WebView2), on Linux with its `webkitgtk` feature (WebKitGTK, [ADR-0141](adr/0141-desktop-app-on-linux.md)) and on macOS (WKWebView, an unsigned `JStream.app`; [ADR-0144](adr/0144-the-desktop-app-on-macos.md)), on Windows, macOS and 64-bit Linux with the engine live as in the daemon, with a fresh in-memory token handed to the page at startup, or with `--mcp` a token file and MCP for agents, with "Allow devices on my network" the TLS network listener for paired devices, and with "Receive from JTunnel senders" the engine's JTunnel receiver for the senders accepted in its settings ([its README](../apps/jstream-desktop/README.md#design)). Its `cef` feature, off by default until the CEF runtime is packaged, opens browser sources' pages in CEF, on Windows, macOS ([ADR-0157](adr/0157-browser-sources-on-macos.md)) and 64-bit Linux ([ADR-0158](adr/0158-browser-sources-in-the-linux-app.md)). |
| `jstream-daemon` | Headless engine. Serves the UI, the WebSocket API and MCP over HTTP. Can start from a collection file (`--collection`). The first cut serves the WebSocket API, MCP over streamable HTTP and the UI's built files (`--ui-dir`), and loads and saves `--collection`, with `--lan` also listens for paired devices on the network over TLS ([ADR-0104](adr/0104-network-listener-over-tls.md)), and on Windows links `jstream-platform-windows` (on macOS `jstream-platform-macos`, on the backends built so far, and on 64-bit Linux `jstream-platform-linux`) to run the media pipeline and go live over RTMP(S), on Windows registers (`--register-vcam`) and publishes (a `virtual_cam` output) the virtual camera, on Linux publishes it to a v4l2loopback device the user loads ([ADR-0156](adr/0156-linux-virtual-camera-through-v4l2loopback.md)), built with its `cef` feature (Windows and Linux), opens browser sources through CEF, and offers YouTube sign-in with JStream's own OAuth client, unavailable until that client is registered ([ADR-0058](adr/0058-youtube-sign-in-with-a-jstream-client.md), [its README](../apps/jstream-daemon/README.md#purpose)). |
| `jstream-browser-helper` | Not a host: the sandboxed browser helper, which a host's CEF backend starts and drives over named pipes (Windows) or a socket pair (Linux and macOS). On Windows CEF's bootstrap exe renamed plus this crate's DLL ([ADR-0048](adr/0048-sandboxed-browser-helper.md)), on Linux this crate's executable ([ADR-0095](adr/0095-browser-helper-on-linux.md)), on macOS the same executable in the app bundle, with copies of it as CEF's helper apps ([ADR-0157](adr/0157-browser-sources-on-macos.md)). Hosts that turn on browser sources ship it next to their own exe ([its README](../apps/jstream-browser-helper/README.md#purpose)). |
| `jstream-cli` | Lightweight remote client: drives a running engine, and `jstream-cli mcp` runs a **stdio** MCP proxy to it. Does not link the engine. |
| `jstream-plugin-host` | Not a host of the engine: the out-of-process CLAP plugin host, one process per CLAP filter instance, started by the engine ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)). It talks to the engine only through a shared-memory block and framed messages on its stdin and stdout, never the protocol ([its README](../apps/jstream-plugin-host/README.md#purpose)). |

<a id="principles"></a>
## Core principles
<!-- @section
depends_on = ["docs/adr/0001-library-first-engine.md", "docs/adr/0140-source-types-and-decoding-scope-v3.md", "docs/adr/0013-command-model.md"]
-->

1. **One API.** Every capability is part of `jstream-protocol` ([R-ARCH-001](RULES.md#R-ARCH-001)).
2. **Library first, thin hosts.** Interfaces (server, MCP, CLI, UI) never link the engine.
   The apps wire them together ([R-ARCH-003](RULES.md#R-ARCH-003)).
3. **Outputs are decoupled from scenes.** Outputs consume *video mixes* and *audio buses*.
4. **Edits are separate from actions.** State edits are undoable and batchable; actions are
   neither ([ADR-0013](adr/0013-command-model.md)).
5. **Real-time paths are protected** ([R-RT-001](RULES.md#R-RT-001), [R-RT-002](RULES.md#R-RT-002)).
6. **Platform code is quarantined.** `unsafe` code lives only in the crates that declare it
   ([R-UNSAFE-001](RULES.md#R-UNSAFE-001)).
7. **Headless and deterministic.** The whole engine runs with a software GPU adapter, a fake
   clock and fake devices.
8. **Authenticated by default.** Every control listener requires a token and checks
   `Host`, and `Origin` when one is present ([R-SEC-002](RULES.md#R-SEC-002)).

<a id="repo-layout"></a>
## Repository layout
<!-- @section
covers = ["xtask/src/main.rs"]
-->

```
JStream/
├── Cargo.toml              # workspace: members, shared deps, [workspace.lints]
├── rust-toolchain.toml  deny.toml  rustfmt.toml  clippy.toml  .editorconfig
├── CLAUDE.md               # builder-agent entry point; points to RULES/DOCS
├── REVIEW.md               # reviewer-agent prompt; its verdict drives review-gate
├── CONTRIBUTING.md  SECURITY.md  CODE_OF_CONDUCT.md
├── ROADMAP.md
├── crates/                 # all library crates, flat, every name prefixed `jstream-`;
│                           # WGSL shaders, fonts and schema snapshots live in their crate
├── apps/                   # host binaries (thin)
├── spikes/                 # open technical spikes (throwaway, not workspace members); a
│                           # finished one is removed once its results are recorded
├── design/                 # UI design references (prototype source); not normative
├── fuzz/                   # cargo-fuzz targets (own workspace and lockfile)
├── scripts/                # hardware-pass and release-pass scripts, Linux and macOS install scripts
├── xtask/                  # docs, lint-deps, governance, dist (the portable zip), dist-linux (the Linux .deb and AppImage), browser-linux (the Linux browser helper's folder), e2e-stream, perf (the perf suite and its scenes), perf3d (the 3D benchmark), gen-schema, golden
├── docs/
│   ├── ARCHITECTURE.md  RULES.md  DOCS.md  GETTING-STARTED.md  UI-FEATURES.md  UI-DESIGN.md
│   ├── external.toml       # external resources we rely on (URL + what we rely on)
│   ├── facts.toml          # pinned facts, one source each
│   ├── progress.toml       # roadmap items and their PRs; feeds the generated progress table
│   ├── verified.toml       # verification ledger; written only by `cargo xtask docs verify`
│   ├── adr/                # NNNN-title.md (+ TEMPLATE.md, generated README.md index)
│   ├── runbooks/           # release, hardware-pass, waves and per-platform testing steps
│   └── security/           # threat model
└── .github/                # workflows (CI, governance, review-gate, sweep), their tests, Dependabot config,
                            # issue and PR templates
```

<a id="crate-map"></a>
## Crate map
<!-- @section
covers = ["crates/*/Cargo.toml#jstream-meta", "apps/*/Cargo.toml#jstream-meta"]
depends_on = ["docs/RULES.md#R-ARCH-002", "docs/RULES.md#R-ARCH-003"]
-->

A crate may depend only on crates in **strictly lower** layers ([R-ARCH-002](RULES.md#R-ARCH-002)).
The table is maintained by hand; `cargo xtask docs generate` does not write it yet
([DOCS › Generated content](DOCS.md#generated)), and `cargo xtask lint-deps` checks the
layers themselves from `[package.metadata.jstream]`. `xtask` is repository tooling and sits outside the layers.

The client stack follows from the rule: `jstream-control` builds on `jstream-protocol`, so
it sits one layer above it (L2). `jstream-mcp` is written against `dyn Control` (L3), and
`jstream-server` mounts MCP over HTTP (L4).

| L | Crate | Responsibility | unsafe |
|---|---|---|---|
| 0 | `jstream-types` | IDs, math (Vec/Mat/Transform3D), color, rational time, units | no |
| 0 | `jstream-media` | Frame, packet and audio-buffer types, pixel formats, timestamps | no |
| 0 | `jstream-cast` | The Google Cast sender side of the cast output ([ADR-0282](adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)): Cast v2 `CastMessage` framing, the sender session (connect, launch the Default Media Receiver, load live HLS, heartbeat, stop), the mDNS query and answers that find `_googlecast._tcp` devices, and the live HLS playlist over fMP4 segments; on `serde_json`, no sockets or threads | no |
| 0 | `jstream-aac` | JStream's AAC-LC encoder, Linux's AAC path ([ADR-0140](adr/0140-source-types-and-decoding-scope-v3.md), within [ADR-0062](adr/0062-aac-lc-encoder-patent-check.md)'s limits): MPEG-2 AAC LC tools only, encode only; `f32` samples in, raw access units and the `AudioSpecificConfig` out. `jstream-platform-linux` puts it behind `AudioEncoder` | no |
| 0 | `jstream-anim` | Keyframe-scene and motion model ([ADR-0049](adr/0049-keyframe-scene-model-and-evaluation.md), [ADR-0099](adr/0099-native-motion-modifiers-and-timelines.md)): a variant's overrides and their inverses, effective values over the live parent, the switch plan between keyframes, motion modifiers and timelines; generic over geometry, no dependencies | no |
| 0 | `jstream-midi` | MIDI 1.0 model for controller input ([ADR-0122](adr/0122-controller-input-midi-and-one-binding-system.md)): messages parsed from bytes, and the tempo, beat and bar a MIDI clock gives on the media clock; no I/O, no allocation, no dependencies | no |
| 0 | `jstream-plugin-proto` | Shared-memory contract between the mixer and the out-of-process CLAP plugin host ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)): `repr(C)` audio rings, parameter-event rings and a status block, all atomics; no OS calls | no |
| 0 | `jstream-vcam-proto` | Shared-memory layout and versioned contract between the engine and the vcam DLL: `repr(C)` types, constants and pure helpers (frame choice, object names); no OS calls | no |
| 0 | `jstream-visca` | VISCA format for PTZ control in both directions ([ADR-0122](adr/0122-controller-input-midi-and-one-binding-system.md)): commands, inquiries and replies encoded and parsed, and Sony-style VISCA-over-IP framing; no sockets, no allocation, no dependencies | no |
| 1 | `jstream-protocol` | **The API.** Commands (edit/action), queries, events, binary streams, errors, JSON Schema | no |
| 1 | `jstream-platform` | Backend traits: `Capture`, `VideoDevices`, `AudioIo`, `Codecs` (`VideoEncoder`, `AudioEncoder`, `VideoDecoder`), `VcamSink`, `MediaDecoders` (media files), `MediaClock`, `GpuInterop` (uses `wgpu` types), `StreamKeyStore`, `OAuthTokenStore`, `PluginHosts` (CLAP host processes, ADR-0035), and `paths` (the data folder, ADR-0066). The **single owner** of the encoder and decoder traits. | no |
| 1 | `jstream-jtunnel` | JTunnel's wire format, version 2 ([ADR-0122](adr/0122-controller-input-midi-and-one-binding-system.md)): audio packets with their MIDI, SysEx and note expressions, subscribe and bye, state pieces and their reassembly ([ADR-0171](adr/0171-live-data-from-a-daw-drives-scenes.md)), 24-bit PCM, Opus decoding through `rusty-opus` ([ADR-0253](adr/0253-jtunnel-opus-streams-decode-through-rusty-opus.md)), SysEx reassembly, sequence tracking, the sender-clock and drift estimate, the jitter buffer that plays frames out, and the mDNS records that find senders; on `jstream-midi` and `rusty-opus`, no sockets or threads | no |
| 2 | `jstream-control` | The `Control` trait plus the WebSocket client. WASM-safe: no engine, no tokio requirement in WASM builds | no |
| 2 | `jstream-graph` | Scene graph model, edit application and inverse edits (for undo), persistence and migrations. No GPU. | no |
| 2 | `jstream-render` | Owns the wgpu device; compositor, 3D transform/crop, WGSL effects, color conversion, snapshot readback | no |
| 2 | `jstream-audio` | Real-time mixer: adaptive resampling, send matrix, buses, filters, metering | no |
| 2 | `jstream-mux` | Pure-Rust muxers: FLV (with enhanced RTMP), MP4/fMP4 | no |
| 2 | `jstream-crash` | Local crash reports for the apps ([ADR-0067](adr/0067-shared-crash-reports.md)): the panic hook, redaction of registered secrets by BLAKE3 digest, the report format and pruning, and `Redacting`, which registers each stream key and refresh token passing through a credential store. The secrets live in a `Secrets` handle the app holds, not in global state | no |
| 2 | `jstream-youtube` | OAuth plus the YouTube Live API client (broadcasts, streams, health, chat reading and sending as the channel, audience stats; [ADR-0058](adr/0058-youtube-sign-in-with-a-jstream-client.md)). No media code. | no |
| 2 | `jstream-platform-windows` | WGC capture, MF webcam and capture-card capture (with MJPEG decode), WASAPI (incl. process loopback), MF encode/decode, MF hardware encoders, direct NVENC and AMF, D3D11↔D3D12 interop, Credential Manager store for stream keys, vcam sink side, CLAP plugin-host launcher (job object, scrubbed environment) and shared block, and a local minidump for a native crash ([ADR-0258](adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md)) | **yes** |
| 2 | `jstream-platform-macos` | ScreenCaptureKit, Core Audio (incl. process taps), AVFoundation webcams, VideoToolbox/AudioToolbox, AVFoundation media files, IOSurface↔Metal, Keychain store for stream keys and OAuth tokens, and the desktop app's global hotkeys and open and save panels (M3; [ADR-0063](adr/0063-macos-platform-support.md), [ADR-0144](adr/0144-the-desktop-app-on-macos.md); Apple frameworks through the objc2 crates, Carbon's hotkeys declared by hand) | **yes** |
| 2 | `jstream-platform-linux` | PipeWire, with ALSA as the audio fallback, V4L2 webcams and capture cards paired with their microphones, VAAPI, dmabuf↔Vulkan, the OpenH264 loader (its encoder, and its decoder for the engine's own H.264 streams), AAC encoding through `jstream-aac`, media files as far as [ADR-0072](adr/0072-linux-media-file-decoding.md)'s decoders are built (symphonia's royalty-free audio and AAC-LC ([ADR-0160](adr/0160-aac-lc-decoder-patent-check.md)), Opus through `rusty-opus` ([ADR-0159](adr/0159-opus-decodes-in-pure-rust-on-linux.md)), H.264 in MP4, MOV and Matroska, VP8 and VP9 in WebM and AV1 in MP4, Matroska and WebM on VA-API, so far), secrets in the Secret Service with a `0600` file fallback, X11 global hotkeys for the desktop app ([ADR-0112](adr/0112-assignable-camera-zoom-bindings.md)), the virtual camera on a v4l2loopback device ([ADR-0156](adr/0156-linux-virtual-camera-through-v4l2loopback.md)) (M3; [ADR-0060](adr/0060-linux-platform-support.md), [ADR-0140](adr/0140-source-types-and-decoding-scope-v3.md), [ADR-0071](adr/0071-linux-secret-store.md); a crate loading its system libraries at run time) | **yes** |
| 2 | `jstream-plugin-clap` | Safe wrapper over the CLAP plugin ABI ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)): loading a plugin file, its stereo audio effects, parameters, latency and saved state, and real-time processing. Only `jstream-plugin-host` links it | **yes** |
| 2 | `jstream-vcam-windows` | `cdylib` COM media source loaded by Frame Server ([ADR-0066](adr/0066-portable-windows-distribution-v2.md)). Depends only on L0 and `windows`, so it logs through its own sink (the debugger and a capped file in the host account's profile), not `tracing`: no subscriber exists inside Frame Server. | **yes** |
| 3 | `jstream-encode` | Encoder sessions: outputs with no video chain share one per (mix, encoder profile), and an output with a video chain gets its own ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)); rate control; fan-out of packet streams | no |
| 3 | `jstream-effects` | WGSL effect packs ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)): `effect.toml` manifests, WGSL validation with naga, parameters as `<pack>/<effect>` kind descriptors with a uniform layout, hot reload by polling; draws an effect through `jstream-render`'s filter harness. No GPU device of its own | no |
| 3 | `jstream-mcp` | MCP server over `dyn Control`: generated grouped tools and the stdio transport; its streamable-HTTP transport is served by `jstream-server` | no |
| 3 | `jstream-browser` | Browser sources' engine ([ADR-0021](adr/0021-browser-source.md), [ADR-0046](adr/0046-browser-crate-and-helper.md), [ADR-0048](adr/0048-sandboxed-browser-helper.md)): the `BrowserBackend` seam, pages' audio hand-off, custom CSS and request policy; the CEF backend (Windows, Linux and macOS, feature `cef`), which drives the sandboxed browser helper over named pipes or a socket pair and copies its shared-texture frames onto the engine's device on Windows, or reads its software paints as CPU frames on Linux and macOS ([ADR-0095](adr/0095-browser-helper-on-linux.md), [ADR-0157](adr/0157-browser-sources-on-macos.md)); and the CEF code the helper runs (feature `helper`) | **yes** |
| 3 | `jstream-plugin-wasm` | wasmtime host for automation plugins ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)): calls the API through `Control`, limited to a per-plugin list of granted commands (empty by default) or to what that `Control` allows, with refusals as ABI statuses or `forbidden`; fuel, wall-time and memory limits; no WASI | no |
| 4 | `jstream-server` | axum HTTP/WebSocket over `dyn Control`; token and Origin checks; serves UI assets; serves MCP's streamable-HTTP transport on the control port behind the same checks | no |
| 4 | `jstream-sources` | `Source` trait plus built-ins ([ADR-0140](adr/0140-source-types-and-decoding-scope-v3.md)): display, window, video capture device, image, color, text, browser, audio input, desktop audio, application audio, scene (M1b); media file, audio waveform, audio spectrum (M2); YouTube chat message ([ADR-0058](adr/0058-youtube-sign-in-with-a-jstream-client.md)) (M3); MIDI keyboard, piano roll, drum pads, note particles and controller meters ([ADR-0137](adr/0137-midi-visualization-sources.md)); Spout2 receiver ([ADR-0317](adr/0317-a-spout-source-receives-another-programs-gpu-texture.md)). Uses platform traits; backends are injected. Images and fonts use pure-Rust crates. | no |
| 4 | `jstream-outputs` | RTMP(S) publish client with reconnect, the recording file sink, and the cast output's sockets (mDNS scan, media server, TLS channel to the device; [ADR-0282](adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)). Uses `mux` and `cast`. Planned: the `Output` trait, and use of `encode` and platform traits. The virtual-camera output runs in `jstream-core`'s runtime. | no |
| 5 | `jstream-core` | `Engine`: executes commands, owns threads and the clock, injects platform backends, implements `InProcessControl`; runs the cast output's scan and live HLS stream through `jstream-cast` (ADR-0282); draws items' motion modifiers each frame through `jstream-anim` (ADR-0099); CLAP filter kinds from plugin scans and the host supervisor (ADR-0035); WGSL effect-pack video filter kinds from a watched folder, drawn through `jstream-effects` (ADR-0035); runs WASM automation plugins on `jstream-plugin-wasm`'s host, behind the default `wasm-plugins` feature ([ADR-0075](adr/0075-wasm-plugin-host-in-the-engine.md)); drives the PTZ heads the host lists over `jstream-visca` ([ADR-0146](adr/0146-ptz-cameras-shots-and-actions.md)) | no |
| 3 | `jstream-ui` | Leptos app compiled to WASM ([ADR-0045](adr/0045-leptos-web-ui.md)); depends on `jstream-protocol` and `jstream-control` only | no |
| 6 | `jstream-ui-e2e` | Test-only harness at `crates/jstream-ui/tests/e2e/mock-daemon`: `MockEngine` behind `jstream-server`, serving the built UI for the Playwright tests; never shipped | no |
| 6 | `apps/*` | `jstream-desktop` and `jstream-daemon` (link core and server, and the platform crate of the OS they run on; `jstream-desktop` also links `jstream-browser` with its `cef` feature, on Windows, macOS and Linux; `jstream-daemon` always links `jstream-browser` to give the engine a browser backend, CEF's with its `cef` feature); `jstream-cli` (control and mcp only; test-only dev-dependencies, such as server for its end-to-end test, are outside this); `jstream-plugin-host`, the out-of-process CLAP host (plugin-clap, which only it may link, plugin-proto, and the Windows platform crate for its shared block; [ADR-0035](adr/0035-clap-plugins-out-of-process.md)); `jstream-browser-helper`, the sandboxed browser helper's DLL ([ADR-0048](adr/0048-sandboxed-browser-helper.md); it declares `unsafe` for its one export) and, on Linux and macOS, its executable ([ADR-0095](adr/0095-browser-helper-on-linux.md), [ADR-0157](adr/0157-browser-sources-on-macos.md)) | no |

Splitting rule: start with these crates. Split one only when compile time, `unsafe`
isolation or a dependency boundary requires it, and record the split in an ADR
([R-ARCH-005](RULES.md#R-ARCH-005)).

<a id="data-model"></a>
## Data model
<!-- @section
covers = ["crates/jstream-graph/src/model/**"]
depends_on = ["docs/adr/0022-item-transform-and-canvas.md", "docs/adr/0023-placements-references-and-clones.md", "docs/adr/0024-scene-structure.md", "docs/adr/0025-typed-settings-kind-descriptors.md", "docs/adr/0026-source-filter-chains.md", "docs/adr/0080-program-master-and-output-chains-v2.md", "docs/adr/0028-audio-model-v2.md", "docs/adr/0030-studio-state-and-scene-switching.md", "docs/adr/0037-kind-descriptors-for-transitions-and-plugins.md", "docs/adr/0040-scene-structure-overrides-shared-groups-and-hotkey-targets.md", "docs/adr/0064-nested-scene-folders.md"]
-->

```
Collection (JSON on disk, schema_version, rev: u64, canvas: { width, height }, base_fps: 30 | 60, blending: srgb | linear)
├── sources        Source { id, kind, settings, filters { video[], audio[] }, duplicated_from?, labels, favourite, audio? }   video and/or audio
│                  Filter { filter_id, kind, enabled, settings }   unique within its source; at most 8 per chain
│                  SourceAudio { enabled, follow: Always | WhenShown, gain_db, muted }
├── scenes         Scene { id, name, role: scene | group, variant_of?, overrides, folder?, background?,
│                          labels, icon, color, favourite, show_in_multiview, transition_in?, transition_out?,
│                          camera?, camera_anchor?, camera_motion[], camera_follow?, ptz_shots[], timelines[] (cues, lanes, starts, stops), filters { video[] }, items[] }   flat display order
│                  SceneItem { id, source_id, geometry: ItemGeometry, crop, visible, opacity, blend,
│                              effects[] (video filters), transition, locked, motion[] }
├── folders        Folder { id, name, parent?, scene? }   ordered; a tree per owner (the
│                    scene list, or one scene's keyframes and timelines, ADR-0222); organising only
├── labels         Label { id, name, icon?, color }   ordered
├── hotkeys        [{ chord, action, labels }]   chord → protocol action request; a chord repeats once per action, in bind order (ADR-0208)
├── bindings       [{ trigger, action }]   MIDI note | cc | program trigger → protocol action request, repeated likewise (ADR-0122, ADR-0208)
├── value_bindings [{ binding_id, kind, …, target, amount? }]   a control or data field → a setting, fader or send (ADR-0178)
├── channels       [{ channel_id, name, inputs, combine, fades, curve, on, … }]   controls → one live 0..1 value (ADR-0183)
├── shows          [{ show_id, name, program, overlays, keyframes, sequences, audio, bookmarks, loops, end, … }]   a run order of scenes in show time (ADR-0210)
├── show_scene     scene_id?   the engine's internal scene that draws overlays over program (ADR-0210)
├── transitions    { presets: [TransitionPreset], default }
│                  TransitionPreset { id, name, kind, duration_ms, easing, settings }   kind: cut | fade | move | …
├── video_mixes    VideoMix { id, input: Scene(id) | Program | Preview, resolution, fps_divisor }
├── audio          master_bus: bus_id   (created with the collection, never deleted)
│                  sends: (source_id, bus_id) → gain_db   (post-fader)
│                  Bus { id, name, filters[], gain_db, muted, monitor? }
│                  monitor { device, tap: PreFilters | PostFilters }
│                  an audio filter may name a key source (sidechain)
├── encoders       EncoderProfile { id, codec, rate_control, … }
├── master         Master { filters { video[], audio[] } }   applies to everything leaving JStream
└── outputs        Output { id, kind, video_mix, audio_buses: [bus_id], encoder_profile, filters { video[], audio[] } }
                   kind: Rtmp { target: Generic { url } | YouTube { broadcast_id } } | Record { path, container } | VirtualCam | Cast { device_id, remote_device_name }
```

- `Program` and `Preview` are mixes driven by the studio state: `program_scene` and
  `preview_scene`, which are runtime state beside the outputs' state, not part of the
  collection or its `rev` ([ADR-0030](adr/0030-studio-state-and-scene-switching.md)).
  `Program` shows `program_scene`, including any transition in progress. A `VideoMix`
  with input `Program` follows it. `Preview` shows `preview_scene`, studio mode's next
  scene, set by `studio.set_preview`; a switch doesn't move it. The collection's first
  scene goes on program and on preview when it is created, and a deleted program or
  preview scene gives way to the first scene left.
- The **show scene** is an ordinary scene the engine marks as internal
  (`State::show_scene`, not a revision; the collection file keeps it in its `show_scene`
  marker, ADR-0210): wherever `Program`
  is drawn (every output, recording and virtual camera, and the program monitor), it is
  drawn over program, with program, any transition included, as its bottom layer and
  its items above, so overlays are its nested-scene items. Scene lists (`scene.list`,
  `state.get`) leave it out, and nothing may show it: a `scene` source, a settings
  reference, a `VideoMix`, program or preview naming it is `invalid_argument`, so no
  scene can contain it and program never contains itself. A `Scene(id)` mix, the
  editing canvas and a scene's preview never draw it.
- Each source is **one** instance (one capture, one decoder), however many scenes use it.
  Adding an *existing* source to a scene adds a `SceneItem` that is a **reference**: it
  shares everything with the other placements of that source except its own placement,
  opacity and blend. Changing the source or its filters changes it everywhere.
  **Duplicate** creates a new `Source` with its own id and `duplicated_from` set to the
  original; an item placing it is a **clone** and changes independently. Sources have no
  owner: every placement of a shared source is equal, and a client shows how often a
  source is placed rather than marking one placement as the original.
  `item.set_source` switches an item between reference and clone and keeps its id,
  placement and stacking position ([ADR-0023](adr/0023-placements-references-and-clones.md)).
- **Canvas and geometry** ([ADR-0022](adr/0022-item-transform-and-canvas.md)): the
  collection's `canvas` is every scene's coordinate space, in pixels, and a `VideoMix`
  scales it to its `resolution`. An item's `geometry` is its box: the centre and size in
  canvas pixels, a fit mode for the source inside the box, a rotation about the centre,
  horizontal and vertical flips that mirror the content inside the box, and 3D tilt,
  turn, depth and per-item perspective, drawn in stacking order with no depth buffer (only a 3D model writes depth, below).
  A scene with a `camera` (`SceneCamera`: position, target, field of view, roll,
  `depth_sort`, a depth of field's `focus_px` and `blur_px`,
  [ADR-0108](adr/0108-camera-depth-of-field.md), and `autofocus`, which glides the focus
  to what is at the frame's centre,
  [ADR-0176](adr/0176-controllers-and-live-data-drive-scene-cameras.md), and
  `fixed_aperture`, which scales the blur by the zoom and focus like a real lens,
  [ADR-0223](adr/0223-a-camera-with-a-fixed-aperture-blurs-like-a-real-lens.md)) is a **3D scene** ([ADR-0094](adr/0094-scene-cameras.md)): the
  canvas extended toward the viewer is one space, each item's geometry is its pose
  there (`depth_px` its `z`), the camera sees them all, and its own perspective is
  ignored. Its items draw far to near by the depth of their centre, with stacking
  order breaking ties. A keyframe scene's variant follows its parent's camera unless it
  overrides it, and a keyframe of a 2D scene may have a camera of its own, which a Move
  into it reaches from the framing camera
  ([ADR-0128](adr/0128-moves-between-2d-and-3d-glide.md)). `motion` is the item's
  ordered list of at most 32 motion modifiers
  ([ADR-0099](adr/0099-native-motion-modifiers-and-timelines.md)), which the engine
  evaluates per frame on top of the stored values and never writes back. `crop` is in source pixels. A source's current size is runtime state,
  not part of the collection. Until 1.0 an item may instead hold a **legacy placement**,
  protocol 0.3's transform as written, which the compositor evaluates against the
  source's current size every frame. Only an explicit `item.set_geometry` turns it into
  a geometry.
- **Scenes as sources:** a `Source` of kind `Scene(scene_id)` renders that scene, so
  scenes nest. A scene never contains itself at any depth, so the graph rejects any edit
  that would close a cycle (`item.add`, and `item.set_source`). The graph accepts any
  acyclic depth, but the program mix (the live output and `video.snapshot` alike) draws
  at most **8 levels** of scene sources below the program scene: a scene source deeper
  than that draws nothing, and the engine logs it at `debug`. A scene with a scene
  filter is drawn once per frame as if it were the program scene, so the count restarts
  below it ([ADR-0065](adr/0065-scene-chains-and-item-effects.md)), as it does below a
  scene a `scene_mask` reads or an item with effects shows.
- **Groups and keyframe scenes** ([ADR-0024](adr/0024-scene-structure.md)):
  - A **group** is a scene with `role = group`. The role changes no engine behaviour: a
    group renders, nests and takes filters like any scene, and clients hide groups from
    the scene list. A group shares its parent's coordinate space, so its children keep
    their coordinates and a client can edit them inline. `item.move` moves an item
    to another scene and keeps its id; grouping and ungrouping are client-built batches
    of `scene.create`, `source.create`, `item.add` and `item.move`.
  - A **keyframe scene** (variant) is a real scene with `variant_of` naming its parent,
    which is not itself a variant. It has no items of its own: it shows the parent's
    items with per-item `overrides` of placement, crop, visibility, opacity, effects
    (the whole list, [ADR-0088](adr/0088-keyframe-scenes-override-item-effects.md)) and
    motion (the whole list, ADR-0099), and its timing in switches into the keyframe
    (delay, easing and duration, [ADR-0129](adr/0129-keyframe-timing-and-more-easings.md));
    an absent field follows the parent; everything else, including the background and its
    scene filters, follows the parent. A variant can be on program, nested and hotkeyed. The cycle check counts the
    variant → parent edge. Deleting a parent is rejected while it has variants.
  - Placement edits take an optional `scene_id`: absent or the item's own scene changes
    the item; a variant writes that variant's override; `item.clear_override` removes one.
  - **Orphaned overrides are dropped, never refused.** An edit that leaves overrides
    naming items outside their variant's tree drops those overrides in the same edit, and
    its inverse restores them, as `item.move` and `item.remove` do. That covers
    `scene.set_role` on a group (its children leave the tree), removing the item that
    places a group or retargeting it with `item.set_source`, and `scene.set_role` on a
    variant.
  - **An override follows a group everywhere it is placed.** Overrides are keyed by item
    ID and a group is one shared scene, so a variant's override on a group's child
    applies to every placement of that group in the variant's tree, including two
    placements in the same parent. To vary one copy, duplicate the group.
  - **A placed scene can switch its own keyframe** as runtime state on the engine's
    graph ([ADR-0116](adr/0116-keyframe-tracks.md),
    [ADR-0118](adr/0118-placed-keyframes-on-the-graph.md)), never saved with the
    collection: see Keyframe tracks under [Protocol](#protocol).
- **Folders and organisation are collection state:** folders, labels (which sources,
  scenes, hotkey bindings and timelines carry, [ADR-0078](adr/0078-scenes-carry-labels.md),
  [ADR-0133](adr/0133-labels-on-hotkeys-and-timelines.md)), favourites, scene
  icons, colours and `show_in_multiview`, and hotkey bindings are edited by undoable edits
  and saved with the collection, so every client and agent sees the same thing
  ([R-ARCH-001](RULES.md#R-ARCH-001); JStream is single-user, so a favourite is not per
  person). Folders change no rendering, switching or nesting; scenes keep their flat
  display order, and a variant sits under its parent, in none of the scene list's folders:
  only in one of its parent's own, which a scene may have to organise its keyframe
  scenes and timelines ([ADR-0222](adr/0222-a-scenes-own-folders.md)). A folder sits in
  at most one other (`parent`, [ADR-0064](adr/0064-nested-scene-folders.md)), never inside itself, and
  the folders in one parent show in folder order. A folder that holds anything, or a
  label anything carries, can't be deleted; `delete.plan` moves what the folder
  holds up to its parent, or takes the label off everything carrying it, and
  `label.members` lists everything carrying it in one read. Labels and
  favourites on a source belong to the source, so every placement shares them. A hotkey
  binds only an action, never an edit; which client listens for the keys is a client
  decision. `item.show`, `item.hide` and `item.toggle` are the actions that show and hide
  one item with its own effects: they change its visibility as `item.set_visible` does,
  with a `rev` and no undo step ([ADR-0101](adr/0101-item-show-hide-actions.md)).
  Deleting the scene, source, output, transition preset or item a binding's action
  names also removes
  that binding, in the same undoable edit, and undo restores both; `delete.plan` lists
  the bindings it will remove, and a binding is never a delete blocker
  ([ADR-0040](adr/0040-scene-structure-overrides-shared-groups-and-hotkey-targets.md)). A value
  binding is the exception: it stays when its target goes and drives nothing until an
  object with that ID is back ([ADR-0178](adr/0178-value-bindings-drive-any-number.md)). `Scene.background` (absent
  means transparent) is scene model, not metadata, because the compositor draws it
  wherever the scene renders; it is one of the scene's options, set with
  `scene.set_options` ([ADR-0089](adr/0089-scene-options-and-nested-audio.md) §4).
- **Filters and effects:** a source's two filter chains, `filters.video` and
  `filters.audio`, belong to the source and apply wherever it is used
  ([ADR-0026](adr/0026-source-filter-chains.md)). A source has a video chain if its kind
  produces video, and an audio chain if it produces audio and is not a `scene` source. A
  filter's kind is a `video_filter` or `audio_filter` kind matching its chain, and the
  `filter.*` edits address it by its owner and its ID, which is unique within the source
  and kept by `source.duplicate`. A disabled filter keeps its place and settings and is
  bypassed. The audio chain runs on the source's input before its fader. The master
  stage and each output own `filters { video, audio }` too, edited with the same
  `filter.*` edits under the owners `master` and `output`
  ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)): every output has a
  video chain (the virtual camera's is its only one) and the master stage and each
  output that carries audio an audio chain, and their filters can't hold a scene,
  source or bus reference yet; from 0.79 they may name a file (an asset), so a LUT
  grades the program or one output. A placement owns its geometry, `crop`, `visible`, `opacity` (an alpha
  multiplier in [0, 1], and above 1, up to 4, a gain on its light, #1101) and `blend` (default `normal`; every mode is drawn,
  [ADR-0082](adr/0082-blend-modes-drawn.md), in the collection's `blending` space, `srgb` as a
  browser mixes or `linear`, [ADR-0126](adr/0126-one-set-of-blend-modes-and-a-blending-space.md)). A scene's `filters` and a placement's `effects[]` are video filter
  chains, the owners `scene` and `item` of `filter.*`
  ([ADR-0065](adr/0065-scene-chains-and-item-effects.md); item effects are in v1 under
  [ADR-0068](adr/0068-item-effects-in-v1.md)). A reference in them is an edge of the
  scene, so it counts for cycles and blocks deleting its target. A keyframe scene has
  no scene filters of its own, but may override an item's effects, the `keyframe` owner
  of `filter.*` and `item.set_effects` (ADR-0088), whose references are its edges. The engine runs a scene's filters on its composite, and an item's
  effects over its box in a layer grown by their outset where the first effect that
  draws past the box runs ([ADR-0125](adr/0125-item-effects-layer-grows-where-it-is-needed.md)),
  before its opacity and blend,
  or with its `effects_space` `canvas` over a canvas-sized layer it is placed into
  ([ADR-0106](adr/0106-item-effects-in-canvas-space.md)).
- **Settings:** a source's `settings`, each filter's, and each transition preset's are a
  map of values described by its kind's descriptor, which the engine reports and
  validates against. References to scenes, sources, buses and asset files inside
  settings are typed, so the graph tracks them in cycle checks and delete rejection
  ([ADR-0025](adr/0025-typed-settings-kind-descriptors.md)). Every edit that can add a
  dependency edge runs the cycle check, including `item.set_source`, `item.move` and
  creating a variant. Kinds are built in, come from an effect pack, or, for audio
  filters from M3, come from a CLAP plugin (`clap/<plugin id>`): its descriptor is built
  from the plugin's parameters, and its saved state is a parameter of the opaque `state`
  type, bytes stored as base64 in the settings
  ([ADR-0037](adr/0037-kind-descriptors-for-transitions-and-plugins.md)).
- **Transitions** ([ADR-0029](adr/0029-transitions.md),
  [ADR-0037](adr/0037-kind-descriptors-for-transitions-and-plugins.md)): a preset's kind
  is a transition kind with a descriptor. `cut`, `fade`, `move` and `stinger` are the
  built-in ones, so a new kind (a WGSL wipe) needs no protocol change. `duration_ms` and `easing`
  stay preset fields; `unmatched` and `stagger_ms` are settings of `fade` and `move`. A
  switch to a preset whose kind is missing cuts. Exactly one preset is the
  default, and it can't be deleted. Deleting a preset clears the overrides that use it in
  the same edit. The engine picks a switch's preset: the one the switch action names, else
  the destination scene's `transition_in`, else the current scene's `transition_out`, else
  the default. `SceneItem.transition { delay_ms, easing, glide, appear, disappear }`
  belongs to the placement, keyed by item ID. **Move** pairs outgoing and incoming items
  that place the same source (the k-th placement with the k-th, in stacking order) and
  interpolates each pair; **Fade** pairs nothing; **Stinger** cuts at its `cut_ms`
  under its `scene`, whose items come in over the switch and go after it; **Cut**
  switches on the next tick.
  Unpaired items appear or disappear with their effect. The running transition is
  runtime state beside `program_scene`, never collection state.
- The preview shown in the UI is a protocol stream, not an `Output`.
- **Master and output chains**
  ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)): the `master` stage applies
  to every output, whichever mix and buses it takes, but not to the editing canvas or
  audio monitoring. Its video chain runs once per tick on each mix some output consumes;
  its audio chain runs on each bus that feeds an output, after the bus's own chain
  (monitors tap the bus before it). Each output may add its own chains after the master
  stage; `VirtualCam` has no audio, so it has only a video chain.
- **Encoder sharing** ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)):
  outputs whose video chain is empty share one encoder session when they have the same
  `(video_mix, encoder_profile)`, the master stage counting as part of the mix. An
  output with a video chain, even one holding only disabled filters, gets its own render
  pass and session, keyed by its output ID; a virtual camera, which encodes nothing,
  gets the render pass only and is never reported dedicated. An output's own audio
  chain, or a bus other than the master (`output.set_audio_buses`), gives it its own
  audio encode and never affects video sharing. Hardware session caps differ by GPU
  vendor, so the engine reports, per output, whether it shares and with which outputs
  and whether its session is its own, plus the sessions in use. It does not guess the
  caps. A chain added to a running output that started without one takes effect at its
  next start.
- **No privacy screen** ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)
  §4): nothing covers the outputs or mutes the microphones on a switch. Muting a source
  and switching scenes do that job.
- **Audio** ([ADR-0028](adr/0028-audio-model-v2.md)): sources feed buses through the send
  matrix; buses feed outputs and monitors, never other buses. Every audio source gets a
  send to the master bus ("Program output") at 0 dB. Per source: stream → audio filters →
  fader and mute → activity gain → sends. Per bus: sum → filters → fader and mute.
  `audio.enabled = false` closes the source's audio stream and removes its mixer channel
  but keeps its sends; mute keeps it open and metered. A nested scene source has
  `enabled` and `follow` only; its contents keep their own channels. A filter's key is the
  key source after its fader, mute and activity gain. Sources and buses, with sends and
  keys as edges, form an audio graph: an edit that closes a cycle is rejected, as is a
  keyed filter on a bus its key sends to, a source keyed on itself, or deleting a source
  that is still a key.
- **Shown and on program** (D29): "shown" is relative to the Program mix only. Its roots
  are `program_scene`, or both scenes of a running transition, weighted by the
  transition's audio curve (weights sum to 1). A source is reachable from a scene through
  `visible` items, following nested scene sources whose `audio.enabled` is on, into
  scenes whose `include_audio` option is on
  ([ADR-0089](adr/0089-scene-options-and-nested-audio.md)), to any depth. A nested scene
  source set to `follow = always` is an extra root of weight 1, unless its scene's
  `include_audio` is off. A
  `when_shown` source's activity gain is `min(1, Σ w(r))` over the roots that reach it;
  an `always` source's is 1. The activity gain is runtime state, never an edit. Preview,
  other video mixes, projectors and editor previews never make a source shown.
- **Color:** compositing is done in linear light in an FP16 working format. Output is
  BT.709 limited range by default. HDR (FP16) capture is tone-mapped to SDR. HDR output is later.
- **Undo** primitives (an edit plus its inverse) live in `jstream-graph`. The per-client
  undo stacks live in `jstream-core`.
- **Built so far** (`jstream-graph`): sources (`kind`: a builtin kind ID or a nested
  scene, with `settings` checked against the kind's descriptor and stored complete, and
  its video and audio filter chains, each filter's settings checked the same way),
  scenes in display order, and items in stacking order with `source_id`, a placement,
  `crop`, `visible`, `opacity` and `blend` (every mode, ADR-0082), and its
  `effects[]`, a scene's `filters` beside them. The placement is a `geometry` or, until 1.0, a
  legacy placement (protocol 0.3's 2D transform as written), and the collection has
  its `canvas` (protocol 0.11); any 3D geometry the compositor can draw is accepted from
  protocol 0.34. Scenes have
  a `role` (`scene` or `group`, set by `scene.create` or `scene.set_role`), and `item.move` moves an item
  to another scene keeping its id, under the same cycle check. The placement edits take
  an optional `scene_id` (protocol 0.12): the item's own scene, or a keyframe scene
  whose tree holds it (protocol 0.39; a group's child since 0.55). Keyframe scenes (`scene.create_variant`) are built with their
  per-item overrides of the items in the parent's tree (its own, and a group's
  children at any depth), `item.clear_override`, the overrides an edit that takes an
  item out of the tree drops (reported in the batch result and restored by undo), their parent's delete blocked by them and its `delete.plan` deleting them
  first, and the switch within a family paired by item (ADR-0049 §3). Items refer to sources; they never copy them, and
  `item.set_source` retargets one, keeping its id, placement and stacking position.
  A source copied by `source.duplicate` records its original in `duplicated_from`, a
  plain link that reads as absent once the original is deleted. Scene and source
  references in settings are dependency edges with items and nested scenes, so one
  cycle check covers them all. Deleting a source an item still places or a setting
  refers to, or a scene a source or a video mix still shows or a setting refers to, is
  rejected, and so is deleting a bus a setting refers to (a `bus` reference, which never
  closes a cycle); a reference in a filter's settings is an edge of the filter's
  source.
  built-in kinds come from `jstream-sources`. The engine runs a source of each one
  whose kind is built (`browser` and its `youtube_chat` preset, through the host's
  browser backend, and `color`, `display`, `image`, `media`, `text`, `waveform`,
  `spectrum` and `window`), rebuilt when its settings change, and the program mix shows
  its frames, animations and videos advancing on the media clock, or for `display` and
  `window` what the output pipeline captures for its `target`. The audio-only kinds (`audio_input`,
  `desktop_audio`, `app_audio`) have no `Source`: while an output runs, the engine
  records each as a mixer input, routed as its audio and sends say, running the
  source's enabled audio filters of the built-in kinds (`gain`, `noise_gate`,
  `compressor`, `limiter`, `delay`). A `browser` page's audio and a `media` file's
  sound are mixer inputs of their running source, routed the same way. A source's
  enabled video filters of `jstream-render`'s built-in kinds, and of the effect packs'
  kinds once their pack is loaded, run in order over its frame or capture before every
  placement of it, in every mix (roadmap V0,
  [core › Design](../crates/jstream-core/README.md#design)); a filter whose pack isn't
  loaded is bypassed.
  Outputs, ordered by ID, with their `kind`, an optional `encoder_profile` and an
  optional `video_mix`: `Rtmp {
  target: Generic { url } }`, the URL checked to carry no credential, or `Record { path,
  container: mp4 }`, the path checked to be absolute and to end in a file name, or
  `VirtualCam`, which has no settings and ignores its profile. A stream
  key is never collection state: it lives in the OS credential store
  ([R-SEC-001](RULES.md#R-SEC-001)). Encoder profiles, ordered by ID, each a name and an
  H.264, HEVC or AV1 and AAC encoding (rate control, keyframe interval, hardware preference, audio bit
  rate), checked against the ranges the protocol states. An output with no profile uses
  the engine's default; a profile an output uses can't be deleted. Video mixes
  (protocol 0.28), ordered by ID, each with a name besides the fields above: the
  resolution's sides even and 16 to 8192, the divisor 1 to 60. An output with no mix
  shows `Program` at the canvas size and base rate; a mix an output shows can't be
  deleted. Outputs share a session by mix and profile. `Preview` shows `Program`: no
  mix draws studio mode's preview scene yet.
  Transition presets (`cut`, `fade`, `move` and `stinger`, built-in kinds with
  descriptors), the default preset, each scene's `transition_in` and `transition_out`
  and each item's `transition`: a new collection holds one preset, `cut`, as its default, so a switch
  cuts until a client adds another.
  Audio (protocol 0.19): an audio source's `audio` (`enabled`, `follow`, fader and
  mute; a nested scene source has no fader or mute), the master bus and up to 15
  others with their faders and (protocol 0.42) each bus's optional monitor, an output
  device and a tap point before or after its filters (`bus.set_monitor`), and the
  post-fader sends, a new channel source sending to the master at 0 dB. A send always
  runs from a source to a bus. A compressor's `key` (protocol 0.64, ADR-0028's
  sidechain key) is a source reference in a source's filter, and so an edge of that
  source: an edit that would close a cycle of keys, or key a source on itself, is
  refused, and a key blocks deleting the source it names. The engine routes these into
  the program stage's mixer while it runs, and plays each bus's monitor on its device (one it can't open stays silent and
  is retried). Each output's audio bus (protocol 0.59, `output.set_audio_buses`) and
  its filter chains are saved with it.
  Folders (a tree), labels, scenes' and sources' organisation metadata (protocol 0.31),
  and hotkey bindings (protocol 0.25), controller bindings (protocol 0.96,
  schema version 9) and value bindings (protocol 0.168, schema version 19) and channels (protocol 0.169, schema version 20) and shows with the show scene marker (protocol 0.180, schema version 22), as the organisation bullet above describes.
  Not yet: settings migrations between kind versions for built-in kinds (a source or
  preset saved at another version is refused on load; a source or filter of an effect
  pack's kind follows the pack's renames when its new version loads, #1353, #1412), the
  `YouTube` kind, a virtual
  camera's video mix (it always shows the program), and everything outside `sources`,
  `scenes`, `outputs`, `encoders`, `video_mixes`, `audio`, `folders`, `labels`,
  `hotkeys`, `bindings`, `value_bindings`, `channels`, `shows`, `show_scene` and `transitions`. The collection file saves everything built so far,
  encoder profiles, video mixes, each output's profile and mix, `duplicated_from`,
  buses, sends, source audio, folders, labels, organisation metadata, hotkeys, controller and value bindings, channels, shows and
  transitions included
  ([Persistence](#persistence)).
  The program and preview scenes and the running transition are built in `jstream-core`
  as runtime state, so the file doesn't hold them.

<a id="threading"></a>
## Threads, clock and sync
<!-- @section
depends_on = ["docs/adr/0014-media-clock.md", "docs/adr/0080-program-master-and-output-chains-v2.md", "docs/adr/0028-audio-model-v2.md", "docs/adr/0032-live-edits-and-undo.md", "docs/adr/0035-clap-plugins-out-of-process.md"]
-->

**Clock** ([ADR-0014](adr/0014-media-clock.md)): one monotonic **media clock** derived from
the OS high-resolution counter (QPC on Windows). Every device timestamp (WGC, MF,
WASAPI) is mapped into it. No device is the master, so unplugging a device never
breaks the timeline. Each audio device is resampled adaptively to the engine sample
rate, with drift estimated from its timestamps. Video has one **base frame rate**, and
every mix runs at the base rate divided by an integer.

| Thread | Runs | Rules |
|---|---|---|
| Control (tokio) | Commands, server, MCP, YouTube API, network outputs | May allocate and await. Talks to RT threads only through lock-free channels. |
| Audio (one per stream) | Device I/O, resampling into the engine's ring | [R-RT-001](RULES.md#R-RT-001). Registered with MMCSS "Pro Audio". |
| Mixer | Activity gains, sends, buses, filters with keys (in audio-graph order), latency compensation, meters on the engine clock | [R-RT-001](RULES.md#R-RT-001). Registered with MMCSS "Pro Audio" on Windows. |
| Render | Composites every mix on each base-rate tick, then the monitored scenes preview streams show; converts CPU source frames with a compute pass, and reads frames back through a ring it collects without waiting | [R-RT-002](RULES.md#R-RT-002). A missing source frame repeats the last one. A monitored scene not begun within the tick's period is skipped and counted, so the program never waits for one. Registered with MMCSS "Playback" on Windows; sleeps until the next tick. |
| Readback (`jstream-readback`, one per program stage's render thread) | Copies each mapped readback buffer out as tightly packed RGBA8, or NV12 for a mix only NV12 encoders take, and hands it back to the render thread, which swaps it in, so the render thread copies no pixels ([ADR-0117](adr/0117-real-time-video-thread-model.md) §4) | Not real-time: it only copies and unmaps. A buffer is reused once its copy is back. Ends with the render thread's compositor. |
| Models (`jstream-models`, one per program stage while it draws 3D models) | Uploads each model the render thread asks for, on its compositor's device, and hands the upload back; it submits nothing ([ADR-0177](adr/0177-models-upload-off-the-render-thread.md)) | The render thread sends and takes on channels and never waits for it. A texture level is written in bands of at most 4 MiB, so the queue's lock is held for one band at a time. |
| Encode (per session) | Encodes frames and samples, fans packets out to outputs | [R-RT-002](RULES.md#R-RT-002). Bounded queues; drops are counted. |
| Preview (one per engine, while any preview stream is open) | For a stream of the program or of a scene, holds the program stage (opening it with no output) and hands it the stream's H.264 encoder, or a JPEG or PNG stream's picture queue, which the render thread feeds with the program, or the scene as a monitored scene, at the stream's size; a sender thread per such stream forwards its packets, or encodes and sends its pictures ([ADR-0117](adr/0117-real-time-video-thread-model.md) §6). Draws every other stream (a source, a draft, or any stream of an engine without backends) small itself and encodes it into the session's bounded frame queue | Not real-time: for the streams it draws it has its own compositor, like `video.snapshot`'s, and loads the render snapshot, `rev` and live values under a brief collection lock, never held while drawing or encoding. A stream whose queue is full is not drawn. |
| Capture (per source) | Platform callbacks into a single-slot "latest frame" mailbox | [R-UNSAFE-005](RULES.md#R-UNSAFE-005) |
| Collector | Frees objects whose last reference was released by RT threads | [R-RT-003](RULES.md#R-RT-003). One for the program stage while it runs (while any output or program or scene preview stream holds it), fed by its render and mixer threads (snapshots, live values, GPU images, finished sessions' inputs, a dropped mix's frame buffers, a closed picture queue, replaced monitored-scene snapshots), and the mixer's own for the input rings the mixer and audio threads release, and removed buses' state, filter chains and filters. |

**Target video model** ([ADR-0117](adr/0117-real-time-video-thread-model.md), being built
in steps under #1221): the render thread only composites and submits, never touching
pixels on the CPU or waiting for the GPU; sources hand it GPU-ready frames through frame
slots from their own threads, so a new frame no longer re-plans; read-back consumers are
served by a `jstream-readback` thread from a ring of staging buffers (built, in NV12
when only encoders take a mix, else RGBA8); the engine shares
one GPU context; and the program stage runs while anything consumes it (a preview stream,
a projector, an output or a virtual camera), compositing the program and every monitored
scene, so the preview thread encodes and sends frames the render thread drew instead of
compositing its own (built for the program's and the scenes' streams; source and draft
streams still draw on the preview thread, and JPEG and PNG encode on each stream's
sender thread until the pool exists). A small `jstream-work-*` pool takes CPU work with no thread of its
own. The table above is the model as built; each step edits it as it lands.

This section is the engine-wide model. Each subsystem's runtime, as built, is described
next to its code, which that section covers: the output pipeline in
[`jstream-core`'s runtime](../crates/jstream-core/README.md#runtime) and the audio and
mixer threads in [`jstream-audio`'s real-time design](../crates/jstream-audio/README.md#realtime)
([ADR-0042](adr/0042-narrow-hot-architecture-sections.md)). Neither may contradict this
model; a change that would contradict it edits it in the same PR.

**CLAP plugin hosts** ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)), M3, in progress: the shared block
(`jstream-plugin-proto`), the mixer's side of it (`jstream-audio`) and the host
process (`jstream-plugin-host`) are built, and so are starting hosts
(`jstream-platform-windows`) and watching and restarting them on a control thread
(`jstream-core`'s `HostSupervisor`), and a source's, the master's and each output's
audio chain runs CLAP filters, each with its own supervisor (on the master chain, one
host per bus that feeds an output,
[ADR-0086](adr/0086-master-clap-filter-one-host-per-output-bus.md)); the
`stats.tick` count is not yet. Each CLAP filter
instance runs in its own `jstream-plugin-host` process, on a real-time thread registered
with MMCSS "Pro Audio" and woken by its own timer on the media clock, which both
processes read from the same OS counter (not built yet: for now the host sleeps a
quarter block between passes). Audio crosses through shared-memory rings, and
the mixer never waits on the host: it writes block *n* and reads the processed block
*n − d* (by default *d* is two engine blocks), with no syscall or lock for the plugin
([R-RT-001](RULES.md#R-RT-001)). A late block is bypassed with a short crossfade, by
the dry signal delayed the same amount, and counted for `stats.tick` in the engine's
own memory beside the block (`EngineBlock`), where the host can't reset it. The filter's latency is *d* plus the plugin's own, and latency
compensation keeps audio and video in sync. A host that dies is restarted by the control
thread with backoff while the mixer bypasses it.

**S3 result**, a 20-minute run (ROADMAP M0 asks for an hour) on the S1 machine, with an
Expert Sleepers ES-9 for both the mic ("Line") and the output ("Speakers"). Both WASAPI
streams were 48 kHz with a 10 ms period and MMCSS on, and a quiet test tone played
throughout:
- **Timestamps:** both streams map cleanly onto QPC. There were no glitches, gaps,
  discontinuities, timestamp errors or wait timeouts in 120,000 packets each.
- **Drift:** the ES-9 runs 59.2 to 59.3 ppm slow against QPC, so about 71 ms over the run.
  The fit has a standard error of 0.001 ppm, with mic jitter of 0.16 ms and loopback
  jitter of 0.06 ms.
- **Resampler:** the PI-steered resampler held each stream within 0.06 ms of the engine
  time line (rms 0.01 ms). It never had to re-anchor.
- **CPU:** about 1.6% of one core for both streams.

Still open: the mic and the output share the ES-9's crystal, so the relative drift was
only −0.12 ppm. Drift between two independent devices, and events rarer than about once
in 20 minutes, haven't been measured.

**In the engine:** `jstream-audio` runs S3's drift fit and PI loop on each input's audio
thread, resampling into a per-input ring that the mixer reads on the engine clock. Inputs
are added and removed through a lock-free command queue while the mixer runs, and a ring
released by the mixer or the audio thread is freed on the collector thread. How it
differs from what S3 measured is in
[its real-time design](../crates/jstream-audio/README.md#realtime).

**Audio timestamps** ([ADR-0028](adr/0028-audio-model-v2.md)): every audio filter reports
its latency in frames, and the mixer delays the shorter paths before each sum so all inputs
line up. Every output block is stamped with `pts` = the media time of the input it was
computed from, not the time it was produced, and muxers interleave by `pts` with a bounded
wait. Filter latency therefore never shifts A/V sync and video is never delayed to match
it. An audio delay filter is a deliberate shift: its output is stamped later by its delay,
and its ring is allocated at its maximum on the control thread.

**State to RT threads:** each subsystem (render, audio, outputs) gets its own immutable
snapshot through `arc-swap`, rebuilt only when that subsystem's state changes.
Continuous parameters (fader moves, transform drags) bypass snapshots and go through
lock-free parameter channels. On the wire they are live values, committed by one batch
at the end of the gesture ([ADR-0032](adr/0032-live-edits-and-undo.md)). GPU resources are owned by `render`, keyed by ID, created
when a snapshot references them and destroyed after the frame fence that last used them.

The **render snapshot** is built. After every applied batch, undo and redo, every stored
source frame and a collection file's load, the control side re-plans the program mix
and the scene each video mix shows under the collection lock: the reachable scenes, the
frames they show and the passes that draw them. It publishes that as the next render
generation only when it draws something new, so a batch that touches nothing on program
or any mix publishes nothing. The render
thread loads it without the lock. `video.snapshot` and the preview thread read it
together with `rev` and the live values under the lock, and draw the live values over
it. The render
thread draws through a `jstream-render` resource cache keyed by source and by nested
scene and depth. A frame that shows what the last one showed allocates no texture: an
unchanged frame is not uploaded again and each nested scene is redrawn into the layer it
had. An image no frame references is retired, then freed once the GPU has finished the
last frame that used it (a `Queue::on_submitted_work_done` fence the cache polls without
blocking). The render thread hands those images, and each render snapshot and set of
live values it replaces, to the program stage's collector thread ([R-RT-003](RULES.md#R-RT-003)). The render
thread stamps its reader slot as the handover below says. When a fatal error stops its
drawing it publishes the stopped marker too: it adopts nothing more and only repeats the
frame it last drew until teardown. The audio and outputs snapshots are not built.

**Live-value handover** (decided; built for the render thread: its generation, its reader
slot, its parameter channel and the gesture release. The mixer's channel and generation
are not, so a live fader or send is heard through the collection with its value applied
instead, as a stored change is, [ADR-0213](adr/0213-number-drags-follow-live.md)): the engine learns that a
real-time thread holds a committed snapshot through a **generation counter per
subsystem**. Each time the control side publishes a subsystem's snapshot it bumps that
subsystem's generation and stores it in the snapshot. Each real-time thread that reads
the snapshot (the render thread for render, the mixer for audio) publishes the last
generation it adopted with one atomic store when it picks up a new snapshot, which
allocates, locks and waits on nothing ([R-RT-001](RULES.md#R-RT-001),
[R-RT-002](RULES.md#R-RT-002)). When a gesture's committing batch applies, the control
side notes the generation of the snapshot that carries it, and releases the gesture's
live values from the parameter channels once every thread that reads them has reported a
generation at least that high. Until then the parameter channel keeps the live value, so
no frame shows the old value in between. The control side polls the published
generations; the real-time threads never wait for it. A thread that isn't adopting
snapshots counts as caught up, so a gesture's live values aren't held while it is
stopped or parked (no output running, nothing to render, no device to mix for). Before
it stops or parks it publishes a stopped marker in place of its generation, and it shows
nothing while marked. Each reader's slot starts as the stopped marker, so a gesture
committed before a thread has ever run waits on nothing. On starting or resuming it
clears the marker before it loads a snapshot, to a value below every generation (so it
counts as caught up with nothing until it adopts one), and reads the parameter channels
only after that load. So if the control side saw the marker and released a gesture, the
thread's next load comes after the committing snapshot was published and already carries
the committed value. That needs a store then load on each side (the thread clears the
marker then loads the snapshot; the control side publishes the snapshot then reads the
marker), which release and acquire alone don't order: the marker and generation stores
and reads are `SeqCst`, with a `SeqCst` fence between each side's store and its load. A
fence doesn't allocate, lock or wait, so [R-RT-001](RULES.md#R-RT-001) and
[R-RT-002](RULES.md#R-RT-002) still hold.

<a id="protocol"></a>
## Control protocol
<!-- @section
covers = ["crates/jstream-protocol/src/**", "crates/jstream-protocol/schema/**", "crates/jstream-control/src/**", "crates/jstream-server/src/**"]
depends_on = ["docs/adr/0013-command-model.md", "docs/adr/0006-mcp-full-access.md", "crates/jstream-protocol/README.md#design", "crates/jstream-protocol/README.md#compatibility", "crates/jstream-protocol/README.md#errors"]
-->

The wire format, versioning, error codes and compatibility policy are designed in
[jstream-protocol › Design](../crates/jstream-protocol/README.md#design). In short:

- **Envelope:** JSON messages tagged by `type`. A `hello`/`welcome` handshake exchanges
  the protocol version, then each `request` (with a client-chosen `id`) gets exactly one
  `response` or `error`, and `event`s arrive at any time. A message over the server's
  4 MiB request limit, which `welcome` advertises as `max_request_bytes`, is refused
  with `too_large` and the connection stays open; one over its 16 MiB frame limit
  closes it with code 1009 ([ADR-0074](adr/0074-too-large-requests.md), protocol 0.62).
- **Edits** (`scene.create`, `item.set_transform`, `send.set`, …): typed, undoable,
  always sent in an atomic batch (of one or more), which carries the optional
  `expected_rev` and idempotency key ([R-API-004](RULES.md#R-API-004)). Each applied
  batch increments `rev` by one. `item.move` moves an item between scenes keeping its
  id, `scene.set_role` (or, from protocol 0.17, `scene.create`'s optional `role`) marks a scene as a group, and placement edits take an optional
  `scene_id` so they can write a keyframe scene's override
  ([ADR-0024](adr/0024-scene-structure.md), protocol 0.12). Since 0.39,
  `scene.create_variant` makes a keyframe scene, `item.clear_override` removes one
  field of its override, `state.get` reports `variant_of` and `overrides`, and a batch
  result lists the overrides it dropped (`dropped_overrides`, ADR-0040 §1). Since 0.63,
  `item.set_effects` writes a keyframe's override of an item's effects whole, and the
  `filter.*` edits take the `keyframe` owner to change them one filter at a time
  ([ADR-0088](adr/0088-keyframe-scenes-override-item-effects.md)). Since 0.81,
  `item.set_motion` writes an item's motion modifiers, or a keyframe's override of them,
  whole ([ADR-0099](adr/0099-native-motion-modifiers-and-timelines.md)). Since 0.99,
  `item.set_timing` writes a keyframe's timing for an item in switches into it, and the
  easings gain `ease_in`, `hold` and `cubic_bezier`
  ([ADR-0129](adr/0129-keyframe-timing-and-more-easings.md)). Since 0.84 a
  modifier can be a one-shot `impulse` on the `triggered` clock, which the action
  `item.trigger_motion` fires, from a hotkey say (#1107); a fire is runtime state, like
  the program scene.
  Since 0.86 a modifier can follow a bus or a source's audio
  ([ADR-0100](adr/0100-audio-reactive-motion-modifiers.md)), and since 0.109 drive a
  number or colour setting of one of its item's effects, `property` `effect`
  ([ADR-0138](adr/0138-motion-drives-effect-settings.md)). Since 0.151 a `midi`
  modifier follows a MIDI control change, pitch bend or channel pressure, smoothed, the
  value binding of ADR-0122 ([ADR-0168](adr/0168-midi-controllers-drive-motion.md)),
  and since 0.160 a `data` modifier follows one field of a sender's live data, a number
  through a range or a text through a table of states
  ([ADR-0171](adr/0171-live-data-from-a-daw-drives-scenes.md) decision 3), which since
  0.164 can set a colour setting from the field, a `#rrggbb` text or a pick from a
  palette (decision 5). Since 0.168 `width` and `height` stretch one axis of an item's box.
  Since 0.169 a `channel` modifier follows a channel, a `note` control reads a held note,
  and a modifier's `amount` names a channel that scales it
  ([ADR-0183](adr/0183-virtual-control-channels.md)).
  `output.create`, `output.set_target` and `output.delete` configure the collection's
  outputs (protocol 0.7); the `record` output kind, a file on the engine's machine, is
  0.9, with `output.set_path` to change its file from 0.74 and `folder`, a new timestamped
  file each start into a folder, from 0.200
  ([ADR-0262](adr/0262-a-recording-output-records-into-a-folder.md)), and the `virtual_cam` kind, a webcam other apps on that machine see, is 0.18.
  The `cast` kind, a Google Cast device on the local network named by its mDNS ID, is
  0.210, with `cast.devices` listing the devices a scan found and `cast.devices_changed`
  when a scan ends ([ADR-0282](adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)).
  `canvas.set_size` and `item.set_geometry` set the canvas and an item's box, and
  `canvas.set_frame_rate` sets the base frame rate to 30 or 60 (ADR-0119, protocol 0.89),
  and `canvas.set_blending` the space blend modes mix in (ADR-0126, protocol 0.101)
  ([ADR-0022](adr/0022-item-transform-and-canvas.md), protocol 0.11), which deprecates
  `item.set_transform`; a geometry's `flip_h` and `flip_v` mirror its content (protocol
  0.32). `encoder.create`, `encoder.update` and `encoder.delete`
  configure encoder profiles, and `output.set_encoder` points an output at one or back
  at the engine's default (protocol 0.13). A profile an output uses can't be deleted.
  `video_mix.create`, `video_mix.update` and `video_mix.delete` configure video mixes
  (an input, a resolution and a divisor of the base rate), and `output.set_video_mix`
  points an output at one or back at the program (protocol 0.28). A mix an output shows
  can't be deleted, and a mix showing a scene blocks that scene's delete.
  `output.set_audio_buses` chooses the bus an output carries, one per audio track and
  one track so far (protocol 0.59); an output carrying a bus blocks its delete, and
  `delete.plan` moves it to the master, which is refused while the output runs.
  `item.set_opacity` and `item.set_blend` set a placement's opacity and blend mode
  (`item.add` takes both too), and `filter.add`, `filter.remove`, `filter.set_enabled`,
  `filter.set_settings` and `filter.reorder` edit the filter chains of a source, the
  master stage or an output, addressed by an `owner` and a filter ID;
  `SourceInfo.filters`, `OutputInfo.filters` and `state.get`'s `master` report them
  ([ADR-0026](adr/0026-source-filter-chains.md), protocol 0.22;
  [ADR-0080](adr/0080-program-master-and-output-chains-v2.md), protocol 0.29). Since 0.43
  the owners `scene` and `item`, `SceneInfo.filters`, `ItemInfo.effects` and a
  descriptor's `max_outset_px` are in the protocol
  ([ADR-0065](adr/0065-scene-chains-and-item-effects.md)). The engine runs both. Since
  0.60 the master stage's and outputs' video chains take filters too (ADR-0080).
  `source.set_audio`, `bus.create`, `bus.rename`, `bus.set_fader`, `bus.delete`,
  `send.set` and `send.remove` edit sources' audio, the buses and the send matrix
  ([ADR-0028](adr/0028-audio-model-v2.md), protocol 0.19), and `bus.set_monitor` a
  bus's monitor, an output device and a tap point (protocol 0.42).
  `hotkey.set` and `hotkey.clear` bind a key chord to an action and unbind it
  ([ADR-0024](adr/0024-scene-structure.md) §5, protocol 0.25). Deleting the scene,
  source, output, bus or transition preset an action names removes its bindings in the same edit, the batch result lists
  them as `removed_hotkeys`, and undo restores them
  ([ADR-0040](adr/0040-scene-structure-overrides-shared-groups-and-hotkey-targets.md)).
  `hotkey.set_labels` sets a binding's labels (protocol 0.100,
  [ADR-0133](adr/0133-labels-on-hotkeys-and-timelines.md)), which go and come back with it.
  `binding.set` and `binding.clear` (protocol 0.96,
  [ADR-0122](adr/0122-controller-input-midi-and-one-binding-system.md)) do the same
  for a controller `Trigger` (a MIDI note, controller or program change), with the
  hotkeys' checks and removal rules; the batch result lists those as `removed_bindings`.
  Since 0.187 the engine fires them from the MIDI inputs the host lets run bindings (a
  JTunnel sender with "Use this sender's MIDI" on, ADR-0123 §3), and a held note or
  control releases an action that has a release (`Action::on_release`), as a client
  does for a held key ([ADR-0207](adr/0207-mute-actions-and-held-triggers.md)).
  Since 0.189 a trigger may also be one field of a JTunnel sender's live data meeting a
  condition (`data`), which the engine fires from senders whose state is used
  ([ADR-0202](adr/0202-live-data-triggers-and-note-learn.md)).
  A chord or trigger runs several actions in the order they were bound, and a clear can
  name the one action to unbind (protocol 0.181,
  [ADR-0208](adr/0208-several-actions-per-key-or-trigger.md)), which also adds
  `output.toggle`, the start-or-stop a "go live" key binds.
  `binding.set_value` and `binding.clear_value` (protocol 0.168,
  [ADR-0178](adr/0178-value-bindings-drive-any-number.md)) set and remove a value binding:
  a `midi` or `data` reading, as a motion modifier's, driving a source's or filter's live
  setting, a fader or a send, since 0.187 a mute or a placement's visibility as a
  switch (ADR-0207), drawn and heard without being stored, or since 0.182 one
  axis of a PTZ head, aimed rather than stored
  ([ADR-0209](adr/0209-value-bindings-aim-ptz-cameras.md)); `midi.last_controls`
  reports each input's latest control change, for learning one, and `midi.last_notes`
  (0.189, ADR-0202) each input's latest note-on.
  `channel.set` and `channel.delete` (protocol 0.169,
  [ADR-0183](adr/0183-virtual-control-channels.md)) set and remove a channel: up to eight
  `midi`, `data` or `channel` readings combined, averaged, faded, curved and switched
  into one live value, 0 to 1, that a `channel` modifier or value binding follows and an
  `amount` scales by; `channel.set_value`, `channel.nudge` and `channel.switch` move it
  with no `rev`, and `channel.values` reads every channel's level.
  `show.set` and `show.delete` (protocol 0.180,
  [ADR-0210](adr/0210-shows-a-run-order-with-bookmarks.md)) set and remove a show: a
  saved run order of scenes on program, overlay, keyframe, sequence and audio tracks in
  show time, with pausing and non-pausing bookmarks and loops; the `show.*` actions
  (`show.continue` among them) run one as studio state with no `rev`, `studio.get`
  reports it in `show`, and `show.changed` says what it did; `overlay.show`,
  `overlay.hide` and `overlay.toggle` put a scene over program with or without a show.
  `folder.create`, `folder.rename`, `folder.set_parent`, `folder.reorder`,
  `folder.delete` and `scene.set_folder` organise the scene list (and, with a folder that
  belongs to a scene, that scene's keyframe scenes and, through `timeline.set`'s
  `folder`, its timelines; protocol 0.190, [ADR-0222](adr/0222-a-scenes-own-folders.md)), and `label.create`,
  `label.update`, `label.reorder`, `label.delete`, `scene.set_meta` and
  `source.set_meta` edit labels and organisation metadata
  ([ADR-0024](adr/0024-scene-structure.md), protocol 0.31; a scene's labels, protocol
  0.45, [ADR-0078](adr/0078-scenes-carry-labels.md)). `scene.set_options` sets a scene's
  behaviour options, so far whether its audio reaches the Mixer when nested and its
  background colour
  ([ADR-0089](adr/0089-scene-options-and-nested-audio.md), protocol 0.65).
  `scene.set_camera` gives a scene a camera, making it a 3D scene, or removes it; it is
  a live value and a keyframe override ([ADR-0094](adr/0094-scene-cameras.md),
  protocol 0.70). Its camera's `focus_px` and `blur_px` give it a depth of field
  ([ADR-0108](adr/0108-camera-depth-of-field.md), protocol 0.77), and since 0.167 its
  `autofocus` glides the focus to what is at the frame's centre; since 0.191
  `fixed_aperture` makes the blur follow the zoom and focus like a real lens.
  `scene.set_camera_motion` gives the camera motion modifiers (any kind but `audio`,
  which a camera can't hear; `midi` and `data` since 0.167,
  [ADR-0176](adr/0176-controllers-and-live-data-drive-scene-cameras.md)), and
  a `follow_pointer` filter on a display or window capture item a camera that glides
  after the pointer over it, keeping it inside a safe margin, and supplying the framing
  camera to a 2D scene ([ADR-0120](adr/0120-follow-pointer-is-a-filter.md), protocol
  0.91; `scene.set_camera_follow` is a shortcut for its filter edits), each belonging
  to the family's scene; the action `scene.zoom_camera` steps a follow camera's live
  zoom, with no `rev` change
  ([ADR-0113](adr/0113-camera-motion-and-follow-pointer.md), protocol 0.85).
  A follow camera holds that zoom and only pans at the item's edges unless its
  `hold_zoom` is off ([ADR-0161](adr/0161-follow-camera-holds-its-zoom.md), protocol
  0.124).
- **3D groups** ([ADR-0164](adr/0164-3d-groups-share-their-scenes-space.md), protocol
  0.127): a group with `share_space` in its `scene.set_options`, placed in a 3D scene,
  draws its children in that scene's space through the group item's pose, each sorted,
  focused and lit as an item of the scene, so the group item's live values, motion and
  keyframes move them all. `scene.set_camera_anchor` names such a group item for the
  family's camera to ride with: its position and target are then in the group's space.
- **Reflections** ([ADR-0170](adr/0170-generic-reflections-and-3d-rendering-switches.md),
  protocol 0.165): a scene with `reflections` in its `scene.set_options` has its lit
  models and cards reflect the scene around them, through the `reflection_probe` source
  kind's boxes, and since 0.172 its lit models also reflect what is on screen;
  `studio.set_rendering` turns probes off and screen-space reflections (off by default)
  on app-wide, caps the
  probes' face size, sets the screen-space steps, and since 0.178 says how many pixels
  3D models are drawn with or leaves that to the engine
  ([ADR-0200](adr/0200-the-size-3d-models-are-drawn-at-is-a-rendering-switch.md)), and
  since 0.194 the smallest size the engine may lower them to, and since 0.196 the
  samples their edges are anti-aliased with
  ([ADR-0242](adr/0242-3d-models-are-drawn-multisampled.md)), and since 0.207 the limits
  a 3D model loaded from a file is held to (memory, triangles, textures and texture
  size), and since 0.209 a post-process pass over them
  ([ADR-0265](adr/0265-post-process-anti-aliasing-of-3d-models.md)) or a temporal one
  with its history
  ([ADR-0284](adr/0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)),
  and since 0.211 whether a model's textures are block compressed as it loads
  ([ADR-0269](adr/0269-model-textures-are-compressed-as-they-load.md)), and since 0.212
  whether the textures the engine makes from frames are held compact
  ([ADR-0270](adr/0270-frame-textures-are-held-compact.md)).
- **PTZ cameras** ([ADR-0146](adr/0146-ptz-cameras-shots-and-actions.md), protocol
  0.111): the actions `ptz.drive`, `ptz.aim`, `ptz.home`, `ptz.recall`,
  `ptz.store` and `ptz.focus` move the physical heads the host lists by name, and the
  query `ptz.list` reports each one's reachability and pose; the protocol can't add a
  head. The edit `scene.set_ptz_shots` gives a scene a preset or pose per camera, fired
  when the scene goes on program (with the speed matched to the transition) or on
  preview (only for cameras the program's shots don't name).
- **A scene camera's live aim** ([ADR-0152](adr/0152-a-ptz-controller-drives-scene-cameras.md),
  protocol 0.118): the actions `scene.drive_camera` (signed speeds in VISCA steps, as
  `ptz.drive`) and `scene.aim_camera` (pan and tilt in degrees from the stored view, a
  zoom factor) move a scene family's camera at runtime, with no `rev` change, and the
  query `scene.camera_aim` reads it. A PTZ controller drives them: the host's controller
  endpoints, each on one LAN address and answering only allowlisted controllers, are
  sessions that turn VISCA into these actions (ADR-0123 §5). An endpoint stops the
  drives it started when its controller goes quiet, and `profile.get`'s
  `ptz_controllers` (protocol 0.120) counts what each answered and dropped
  ([ADR-0153](adr/0153-ptz-controller-idle-stop-counters-and-setting.md)), and
  `ptz_cameras` (0.121) how each head's link is doing
  ([ADR-0155](adr/0155-ptz-cameras-counters-in-profile-get.md)).
- **The camera a scene was drawn through** (protocol 0.192): the query
  `scene.drawn_camera` answers the camera the latest picture drew a 3D scene through,
  after its camera motion, follow camera, live aim, group anchor and autofocus moved it.
  The program stage and the preview hub publish their frames' cameras beside their
  `profile.get` totals; an editor outlines and hits the scene's items through it.
- **Stream keys** (protocol 0.7): the actions `output.set_key` and `output.clear_key`.
  A key is not collection state: it goes to the OS credential store and is write-only,
  never in a response, event, error, query or log ([R-SEC-001](RULES.md#R-SEC-001));
  `output.status` reports only `key_set`. A key is bound to its output's server: an
  applied change that deletes the output or points it at another scheme, host or port
  removes the key, so it never goes to a server it wasn't set for (#343). From 0.37
  `output.status` also reports `cleartext`: whether publishing sends the key across the
  network unencrypted (plain `rtmp://` to a host other than loopback, #562).
- **Actions** (`output.start`, `scene.switch`, `youtube.go_live`, …): side effects,
  never undoable or batchable. A *script* runs actions in sequence and returns a result
  for each step.
- **Program scene** (protocol 0.16, [ADR-0030](adr/0030-studio-state-and-scene-switching.md)):
  the action `scene.switch { scene_id }` puts a scene on program, with no
  `rev` change. `studio.get` reads the program scene and `studio.changed` reports every
  change of it, including the ones a batch, undo or redo causes by creating the first scene or
  deleting the program scene.
- **Timelines** (protocol 0.87, a placeholder,
  [ADR-0115](adr/0115-timelines-on-the-wire.md), building ADR-0099's decision 4): a
  scene holds timelines of timed cues, written whole by `timeline.set` and removed by
  `timeline.delete`. A timeline's ID is unique across the collection, so
  `timeline.play`, `timeline.stop` and `timeline.seek`, a hotkey and a cue name it alone.
  What is playing is studio state, like the program scene: no `rev`, never undone or
  saved, read by `studio.get`. The engine fires each cue on the animation clock as its
  action's call, at the cue's exact time; a cue runs only `scene.switch`, `item.show`,
  `item.hide`, `item.toggle`, `item.trigger_motion`, `values.set`, `source.restart` or
  a timeline action. The objects a cue names aren't checked, so a deleted one leaves the
  cue inert and its firing reports the error in `timeline.cue_fired`;
  `timeline.changed` reports starts, seeks, loops, ends, stops and removals.
  `source.restart` reloads a page, plays a file from its start or starts a timer's count
  again (0.183, ADR-0214: a countdown or stopwatch also starts again each time the
  program shows it again), and `source.seek` (0.177) plays a file on from a point, holding through the switch that shows it; it
  is runtime state a hotkey, MCP or a `live` plugin can run, but not a cue. Since 0.170
  ([ADR-0184](adr/0184-sequences-lanes-and-triggers.md)) a timeline with `lanes` is a
  sequence: each lane moves one channel through points as one more input of it, from
  the channel's value when it starts where it has no point at 0, so nothing jumps; its
  `starts` and `stops` play or stop it when a channel crosses a level or switches, a
  scene goes on or off program, a keyframe loads or is left, or another timeline
  starts, ends or loops; and `timeline.play` takes a `delay_ms`, with the waits listed
  in `studio.get`'s `waiting`.
- **A media clock a client can hold** (protocol 0.134,
  [ADR-0172](adr/0172-a-media-clock-a-client-can-hold-and-step.md)): `clock.hold`
  stops the engine's media clock, the one every animation and snapshot reads,
  `clock.step {ms}` moves it on by hand, and `clock.release` lets it run again, never
  backward. A client renders a scene too slow to draw in real time frame by frame: a
  step and a `video.snapshot` per frame. It is studio state (no `rev`, never undone or
  saved), can't be bound or granted to a plugin, and excludes outputs: `clock.hold`
  fails while one runs, and `output.start` while the clock is held or still ahead of real
  time.
- **Keyframe tracks** (protocol 0.88, a placeholder,
  [ADR-0116](adr/0116-keyframe-tracks.md), building ADR-0099's keyframe tracks):
  `scene.set_keyframe` switches the keyframe scene a scene is drawn through wherever
  another scene places it, independently of the placing scene and of other placed
  scenes. It is studio state: no `rev`, never undone or saved, read by `studio.get`'s
  `keyframes` and reported by `scene.keyframe_changed`. The planners draw it as the
  same view a keyframe of the placing scene draws a group through (ADR-0040 §2), which
  still wins where it overrides the group's tree. On program a `move` or `fade` preset
  plays the switch as a Move from what is on screen. Hotkeys, timeline cues, MCP and
  plugins (`live`) can run it.
- **Item visibility from an action** (protocol 0.80,
  [ADR-0101](adr/0101-item-show-hide-actions.md)): `item.show`, `item.hide` and
  `item.toggle` change one placement's visibility as `item.set_visible` does, with a
  `rev` and `state.changed` but no undo step, so a hotkey can show or hide an item. On
  program the engine plays the item's own appear or disappear effect as a Move that
  pairs every other item with itself.
- **Mutes from an action** (protocol 0.187,
  [ADR-0207](adr/0207-mute-actions-and-held-triggers.md)): `source.mute` and `bus.mute`
  set a mute as `source.set_audio` and `bus.set_fader` do, on the same terms, to muted,
  unmuted, toggled, or held for push to talk or push to mute, so a key or a pad can mute.
- **Pairing** (protocol 0.21, [ADR-0044](adr/0044-pairing-remote-browsers.md)): the
  action `pairing.start` answers a one-time code (an action result, the one place it is
  sent), which a device trades at `POST /api/v1/pair` for a device token of its own, and
  from 0.97 the network listener's addresses and certificate fingerprint when there is
  one ([ADR-0130](adr/0130-browsers-keep-no-certificate-pin-v2.md));
  `device.list` and the action `device.revoke` manage the paired devices. From 0.193 a
  device may instead ask at `POST /api/v1/pair/ask` and wait while every client hears
  `pairing.asked`, until one answers `pairing.answer` (allowed, it gets its token) and
  all hear `pairing.ask_ended`
  ([ADR-0235](adr/0235-pair-a-device-by-approving-it-on-the-host.md)). They concern
  whom a listener admits, so `jstream-server` answers them, and a session with no server
  in front, or one whose server pairs nothing (the desktop app's), answers `unsupported`
  ([ADR-0057](adr/0057-server-answers-credential-calls.md)).
- **Agent approval** (protocol 0.108, [ADR-0131](adr/0131-ask-before-a-new-agent-connects.md)):
  where the host asks (the desktop app with `--mcp`), `jstream-server` holds a control-
  token session at `hello` until the person approves its client, telling every client
  with `agent.approval_requested` and `agent.approval_resolved`; `agent.approve`,
  `agent.forget` and `agent.approved` are answered by the server too, and a denied or
  unanswered `hello` fails with `not_allowed`. A notice with a veto, not a control.
- **Projects** (protocol 0.94, [ADR-0121](adr/0121-projects-open-new-and-save-as.md)):
  the actions `collection.open`, `collection.new` and `collection.save_as` switch the
  collection file the engine saves to, the query `collection.info` reports it and the
  recent ones, and the event `collection.file_changed` tells every client. An open or a
  new stops every output, clears every client's undo and moves `rev` past the old
  collection's, with `state.changed` so an older client reads the state again. A path is
  absolute and follows the `absolute` asset path rules. They answer `unsupported` when
  the host named no collection file; no plugin is granted them and no hotkey binds them.
  Since protocol 0.220 ([ADR-0299](adr/0299-a-project-file-changes-only-when-saved.md))
  the file changes only when it is saved: `collection.save` writes it,
  `collection.revert` drops the unsaved changes, `collection.info` and the event
  `collection.unsaved_changed` say whether there are any, and an open or a new refuses
  to drop them unless `discard_unsaved` says so.
- **UI settings** (protocol 0.52, [ADR-0084](adr/0084-ui-settings-kept-by-the-server.md)):
  the action `ui_settings.set` keeps an opaque JSON value under a key and the query
  `ui_settings.get` reads it back, so the web UI's dock follows the person from the
  desktop app to a browser. Not collection state (no `rev`, undo or event).
  `jstream-server` answers them, with pairing off too, and keeps them in
  `ui-settings.json` in the data folder ([Persistence](#persistence)); a session with
  no server in front answers `unsupported`.
- **Plugins** (protocol 0.35, [ADR-0069](adr/0069-wasm-plugin-limits-and-capabilities.md)): the actions
  `plugin.install`, `plugin.grant` and `plugin.enable` install a WASM automation plugin
  with what a person grants it, change the grant and re-enable it, `plugin.uninstall`
  (0.163) removes it, leaving its package on disk, and the query
  `plugin.list` (0.58) lists the installed plugins with what each manifest asks for and
  what was granted; they are for a person, so no MCP tool, plugin or hotkey carries
  them. The event `plugin.state_changed` reports
  a plugin enabled or disabled, with why the engine disabled it, and
  `plugin.uninstalled` one a person removed. Likewise
  `effect.enable` (0.61, #349) is for a person: it re-enables an effect-pack kind the
  engine quarantined because a GPU device loss was blamed on it, or because it ran
  too long on the GPU, which the events `gpu.device_lost` and `gpu.effect_slow` (0.102)
  report and `kind.list` marks (`quarantined`). The effect packs
  themselves are not for a person only: the actions `pack.write` and `pack.delete` and
  the queries `pack.list` and `pack.read` (0.72,
  [ADR-0097](adr/0097-agents-write-effect-packs.md)) write, remove, list and read a pack
  in the engine's packs folder, so an agent can author a shader over MCP. A write is
  checked, staged in `.staging/<pack>`, loaded there, and swapped in with two renames
  while the pack watcher is held, so it loads at once and a failed one keeps the old
  version; `pack.list` names who last wrote each pack, and every write and delete is in
  the activity log. Plugins get `pack.list` and `pack.read` (class `read`), never the
  writes. The action `values.set`, the query `values.list` and the event
  `values.changed` (0.78, [ADR-0102](adr/0102-page-api-for-browser-sources.md)) keep
  shared values: named JSON values the engine holds in memory, never saved and never an
  undo step, for agents to set and browser source pages to read. A plugin calls the API
  through a scoped `Control` that checks each call against its grant, using
  `jstream-protocol`'s table of every command's class (`read`, `edit`, `live`, `outputs`
  or never), and the hosts and files a call's settings name against the grant's hosts
  and folders, since a class never widens network or filesystem reach; a call outside
  the grant fails with `forbidden` and never reaches the engine. The engine runs the
  plugins in process, on `jstream-plugin-wasm`'s host behind its default `wasm-plugins`
  feature, each on threads of its own
  ([ADR-0075](adr/0075-wasm-plugin-host-in-the-engine.md)). A package is a directory
  with `plugin.wasm` and an optional `manifest.json`, and a plugin that exports `on_event`
  gets the engine's events. A grant never gives more than the manifest's `classes`,
  `hosts` and `folders` ask for (`invalid_argument` on that grant field), an update whose
  manifest asks for more stays disabled as `needs_grant` until a person grants it again,
  and the installed plugins are saved in the plugin folder
  ([ADR-0076](adr/0076-saved-wasm-plugins-and-manifest-requests.md)). The mock runs no
  plugins: it answers `plugin.install` with
  `unsupported`, and the other two with `not_found`, as an engine built without the
  feature does.
- **Codec downloads** (protocol 0.69,
  [ADR-0140](adr/0140-source-types-and-decoding-scope-v3.md)): the query
  `codec.downloads` lists the codec libraries the engine downloads on a person's request,
  each with the notice and licence link a client shows beside the offer, whether it is
  installed and whether the machine has a hardware encoder for its codec; the actions
  `codec.download` and `codec.delete` fetch it from its maker and check it against the
  engine's pin, or delete it. On Linux that is Cisco's OpenH264, the software H.264
  encoder, through the platform's `Codecs::downloads`; elsewhere the list is empty. They
  are for a person, so no MCP tool, plugin or hotkey carries them.
- **Studio mode** (protocol 0.30): the action `studio.set_preview { scene_id }` puts a
  scene on preview, also with no `rev` change; `studio.get` and `studio.changed` carry
  `preview_scene` beside `program_scene`.
- **Warming a scene** (protocol 0.214,
  [ADR-0288](adr/0288-a-scene-is-warmed-on-request.md)): the actions `scene.warm` and
  `scene.cool` keep a scene warm past the warm budget until it goes on program, with no
  `rev` change; `studio.get`'s `warm` lists the warm scenes, each with why it is warm and
  whether it is ready, and `studio.warm_changed` carries the list whenever it changes, so
  a script can wait for a scene to be ready before it switches.
- **Transitions** (protocol 0.30, [ADR-0029](adr/0029-transitions.md)): the edits
  `transition.create`, `transition.update` and `transition.delete` manage presets (each
  with a kind and a settings map or patch,
  [ADR-0037](adr/0037-kind-descriptors-for-transitions-and-plugins.md)),
  `transition.set_default` sets the default, `scene.set_transitions` sets a scene's
  `transition_in` and `transition_out`, and `item.set_transition` an item's transition
  settings. `item.set_locked` (0.71, [ADR-0096](adr/0096-item-lock-and-png-preview-frames.md))
  locks an item's canvas box, an editing aid clients honour and the engine never
  enforces. `item.set_effects_space` (0.76,
  [ADR-0106](adr/0106-item-effects-in-canvas-space.md)) makes an item's effects run over
  the canvas after it is placed. `scene.switch` takes an optional `preset_id`, and the `studio.changed` it
  causes names the preset it ran and how long the transition lasts (0 for a cut).
  `state.get` reports the presets and the default under `transitions`, and `kind.list`
  the transition kinds.
- **Live values** (`live.set`, `live.cancel`; query `live.list`; events `live.changed`,
  `live.ended`; protocol 0.26): actions that override live-adjustable parameters during
  a drag or a live dialog, with no `rev` bump or undo step; one batch carrying `ends_gesture`
  commits the gesture ([ADR-0032](adr/0032-live-edits-and-undo.md)). Built for item
  placements and crops, since 0.67 a source's settings that its kind marks `live`,
  so a Properties dialog applies as you edit
  ([ADR-0091](adr/0091-source-settings-as-live-values.md)), and since 0.70 a 3D
  scene's camera ([ADR-0094](adr/0094-scene-cameras.md)), and since 0.184 a filter's
  `live` settings, an item's opacity, the source and bus faders and the sends, drawn and
  heard through the collection with the values applied, so every number drag follows
  live ([ADR-0213](adr/0213-number-drags-follow-live.md)).
- **History** (`history.undo`, `history.redo`): per-client undo and redo, a fourth kind
  of call that applies a step's inverse (or the step again) as one `rev` bump
  ([ADR-0032](adr/0032-live-edits-and-undo.md)). It refuses with `undo_conflict`
  rather than overwrite another client's later change (protocol 0.10).
- **Privacy calls** (protocol 0.33, deprecated, removed in 1.0): JStream has no privacy
  screen ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md) §4).
  `privacy.set` is refused with `unsupported` and still goes to the audit log as a
  refusal, `privacy.get` always reads off, and `privacy.changed` is never sent. Preview
  streams show the pre-master stage (the editing view) by default; a client asks for the
  post-master stage to see what viewers see. `preview.subscribe` has no post-master stage
  yet.
- **Encoder sessions** (protocol 0.13): `output.status` reports, per running output,
  its encoder session's profile, the other outputs sharing it and whether the session is
  dedicated to it because of its own video chain (0.33), plus the sessions and hardware
  sessions in use. A profile's settings and the output's video mix at start
  count, so an output started after `encoder.update` gets a session of its own, and
  outputs on different mixes never share one. While any output holds a hardware
  session (a stopping output does until its pipeline is joined), a new one for a codec
  the machine lists a hardware encoder for (or when it can't list them) opens with
  `require`, and when the encoder refuses it
  `output.start` fails with `hardware_session_limit` (0.44) naming the outputs that hold
  hardware sessions, with no fallback to a software encoder
  ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)).
- **Queries** (`state.get` → state + `rev`, the canvas included, `scene.list`, `source.list`, `item.list`,
  `output.list`, `output.status`, `encoder.list` (protocol 0.13), `video_mix.list`
  (protocol 0.28), `video.snapshot` → the program mix (not a video mix) as a PNG in the
  JSON result, longest side at most 1280, with the layout `rev`; `video.frames` (protocol
  0.82) → a frame sheet, several such pictures taken at an interval and tiled into one
  PNG, which the action `scene.switch_and_watch` also answers with, from a switch on; `kind.list` and
  `kind.describe` (protocol 0.8) → the kinds the engine describes, each with a generated settings
  schema ([ADR-0025](adr/0025-typed-settings-kind-descriptors.md)); `delete.plan` (protocol 0.15) → the
  batch that deletes a scene or source (or, from protocol 0.24, a bus, or a folder or
  label) with everything
  that refers to it, and the `rev` it was planned at, plus the hotkey bindings it removes (protocol 0.25) and the controller bindings (protocol 0.96); `label.members`
  (protocol 0.100, ADR-0133) → the scenes, keyframe scenes among them, sources, hotkey
  bindings and timelines that carry one label; `bus.list` (protocol 0.19) → the buses and sends;
  `capture.targets` (protocol 0.27) → the displays and windows a `display` or `window`
  source's `target` can name, and (0.90) the video devices a `webcam`'s `device` can
  name, with their formats and (0.105) the camera controls a `webcam`'s
  `camera_controls` setting sets on them, and (0.195) the audio input and output devices
  an `audio_input`'s or `desktop_audio`'s `device` can name, the system's defaults
  marked `primary`, and (0.225) the Spout senders a `spout` source's `target` can name,
  the active one marked `primary`; `font.list` (protocol 0.68,
  [ADR-0092](adr/0092-installed-fonts-query.md)) → the installed fonts, by family, style
  and absolute path; `source.sizes` (protocol 0.40) → each source's current
  size, runtime state ([ADR-0022](adr/0022-item-transform-and-canvas.md) §4), and a
  3D model's depth (0.157, [ADR-0107](adr/0107-3d-models.md) decision 8) and a media
  file's length once known (`duration_ms`, 0.177), its named objects (0.198) and its
  named materials' textures (0.222,
  [ADR-0300](adr/0300-a-models-textures-are-layers-of-their-own.md)), their emissive and
  normal maps too, each saying which map it is (0.224,
  [ADR-0309](adr/0309-a-models-emissive-and-normal-maps-are-layers-too.md));
  `activity.list` (protocol 0.51) → the engine's last 100 audit entries, each with a
  sentence saying what it did ([ADR-0083](adr/0083-activity-log-over-the-protocol.md));
  `profile.get` (protocol 0.73, [ADR-0103](adr/0103-per-item-performance-profile.md)) →
  where the frame time went over the last few seconds: each drawing thread's frame time
  against the budget, the costliest units (a source's upload, a capture, a chain, a
  scene pass, the composite) and where a unit's GPU time went (a model's draw, view
  depth, shadow maps, surface buffer and each filter, `gpu_parts`, 0.197), each source's
  paints, looks and builds, the planner, and
  each named thread's CPU, past them each encoded stream and the mixer (0.92), and what
  the clients' views did with their preview pictures, as they report it with
  `preview.report` (0.103, [ADR-0132](adr/0132-bench-gates-views-and-quality-probe.md)),
  and each JTunnel sender's latency, buffer, drift and drops (0.113, #1223);
  `jtunnel.senders` (0.114, [ADR-0123](adr/0123-lan-inputs-jtunnel-and-visca.md) §3) →
  the JTunnel senders that answered the receiver's mDNS query, with whether each is
  accepted, and `jtunnel.senders_changed` when that list changes;
  `quality.probe` (0.110, [ADR-0145](adr/0145-the-quality-probe-reads-back-the-compositor.md))
  → PSNR and SSIM of a running output's next few encoded frames, decoded by the
  platform, against the frames its encoder was given;
  audio levels are the `meters.tick` event, not a query).
- **Events** (`state.changed{rev}`, `output.state_changed`, `events.dropped`, `stats.tick{seq, drops, load, chains, outputs}`, `meters.tick`,
  `source.size_changed` (protocol 0.40), …).
  `stats.tick` (protocol 0.6) carries the pipeline's running drop totals
  ([R-RT-004](RULES.md#R-RT-004)) and, since 0.48, the engine's load (program frames
  drawn and process CPU time, from which a client derives the frame rate and CPU use,
  and since 0.216 the share of the GPU the process kept busy, where the host reads it;
  the daemon and the desktop app also tick about once a second while idle); since 0.54
  it also carries what scene filter chains and item effects add to each frame
  ([ADR-0065](adr/0065-scene-chains-and-item-effects.md) §7), and since 0.66 what the
  running outputs' output stage adds ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md));
  since 0.57 it lists each
  running output's live stats: its uptime, the bytes and video frames it sent, its bitrate
  over the last tick, what it dropped this run, and a health the engine works out over
  the last ten seconds. `meters.tick` (protocol 0.19, about ten a second
  while the mixer runs) carries every source's and bus's levels and the master's loudness,
  which `audio.reset_loudness` restarts; the fields are in
  [jstream-protocol › Design](../crates/jstream-protocol/README.md#design).
- **YouTube** ([ADR-0058](adr/0058-youtube-sign-in-with-a-jstream-client.md); the UI's
  only, never offered over MCP): since protocol 0.23
  the actions `youtube.sign_in` (returns Google's consent URL; the loopback redirect
  finishes the sign-in in the engine, and no token ever crosses the protocol),
  `youtube.sign_out`, `youtube.create_broadcast`, `youtube.bind_broadcast` and
  `youtube.transition_broadcast`; the queries `youtube.status`, `youtube.list_broadcasts`
  and `youtube.list_streams` (never a stream key); the events `youtube.status_changed`
  and `youtube.health_changed` (a running YouTube output's stream health); and the RTMP
  target `youtube { broadcast_id }`, which `output.start` resolves to the bound stream's
  `rtmps://` ingest and key through the Live API. All of these need a Google OAuth
  client: the one built into JStream (ADR-0058 §1, empty until the maintainer fills it
  in) or a developer's override; without one
  `youtube.status` reports `unavailable`, the rest fail with `action_failed`, and
  clients hide them. Streaming to YouTube with a stream key needs none of this. Planned
  for M3:
  the actions `youtube.chat.send { text }`, which posts to the bound broadcast's chat as
  the channel and goes to the audit log, and `youtube.chat.feature { message_id }`, which
  sets or clears the featured message (runtime state, reported by an event) that the chat
  message source draws as plain text. Since protocol 0.38 a running YouTube output's
  audience (concurrent viewers, likes, views) comes in a low-rate `youtube.stats`
  event, and the `youtube.stats` query lists the last readings with the engine's
  estimate of the day's API quota, by which audience reads slow and stop first
  (ADR-0041 §3 and §5); the chat rate follows with the engine's chat polling.
- **Errors** carry a stable machine-readable `code`, detail fields and a message. A
  `scene.delete` or `source.delete` refused because something still refers to its
  target lists every such reference in `invalid_argument`'s `blockers` (protocol 0.15,
  [ADR-0025](adr/0025-typed-settings-kind-descriptors.md)), and so does a `bus.delete`
  refused because a setting draws the bus (protocol 0.24: a `bus` reference, as the
  `waveform` and `spectrum` kinds' `audio` setting holds), and a `folder.delete` or
  `label.delete` refused because a scene, timeline or folder is in the folder or a source, scene,
  hotkey binding or timeline carries the label.
- **Binary streams** (WebSocket binary frames, protocol 0.20): preview video.
  `preview.subscribe` opens a stream of the program mix, of any one scene (0.46,
  `scene_id`: the UI's projector windows and multiview), or of one source alone (0.56,
  `source_id`: the UI's projector of a source), for the calling session,
  scaled down, at most `fps` pictures a second and only when the mix changes (as it
  does throughout a running transition), in H.264
  when the platform has an encoder and JPEG otherwise, or in PNG for a client that asks
  for it alone to take a screenshot (0.71,
  [ADR-0096](adr/0096-item-lock-and-png-preview-frames.md)); `preview.show` (0.188) moves
  an open stream to another scene on its channel, keeping its encoder where nothing else
  shares it, `preview.set_view` (0.208) shows a 3D scene's stream through an editor's view
  in place of the scene's camera, for that stream alone
  ([ADR-0267](adr/0267-an-editor-views-a-3d-scene-apart-from-its-camera.md)),
  `preview.request_keyframe` asks it for a keyframe at once, and `preview.unsubscribe`
  or the session's end closes it. Each frame is a fixed 32-byte header (channel, codec,
  keyframe, size, presentation time, `rev`) and the picture, and every hop that queues
  frames drops up to the next keyframe when full, so a slow client still decodes what
  it gets. The layout is in
  [jstream-protocol › Design](../crates/jstream-protocol/README.md#design). Meters
  travel in the JSON `meters.tick` event for now (protocol 0.19); a binary meter frame
  would be another kind of the same frame. The meter fields
  ([ADR-0028](adr/0028-audio-model-v2.md)): per channel, sample peak, RMS and true peak
  (4× oversampled, BS.1770); per bus, also momentary, short-term and integrated loudness
  (LUFS). Loudness is computed only for the master bus and for subscribed buses and
  sources. Integrated loudness is reset by the action `audio.reset_loudness`. A
  snapshot is the `video.snapshot` query's PNG, in the JSON result, not a binary frame.
  The one stream the other way is a phone's camera (0.213,
  [ADR-0283](adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)):
  after `camera.attach` gives it a channel, a paired device sends a `remote_camera`
  source its H.264 pictures and 48 kHz PCM sound as `camera_video` and `camera_audio`
  frames of the same layout (`Control::send_binary`), which the engine decodes with the
  OS decoder; `camera.keyframe` asks it for a keyframe and `camera.detached` ends it.
  The device reports its camera's controls, and follows the source's `camera_controls`
  setting through `camera.apply_controls`
  ([ADR-0289](adr/0289-a-phone-cameras-controls-are-a-setting-of-its-source.md)).
- **Schema:** the JSON Schema is generated from the Rust types, and its snapshot is
  the API review ([R-TEST-002](RULES.md#R-TEST-002)).
- **Transport:** the `Control` trait is implemented in-process by core
  (`InProcessControl`, [jstream-core › Design](../crates/jstream-core/README.md#design))
  and over WebSocket by `jstream-control` (`WsControl`, feature `ws`), natively and in
  the browser, where the token travels as a subprotocol because a page can't set
  `Authorization` ([ADR-0045](adr/0045-leptos-web-ui.md)). `jstream-server`
  serves the WebSocket API at `/api/v1/ws` in front of any `dyn Control`, on `127.0.0.1` by
  default, with the token (the control token, or a paired device's on loopback or a TLS
  listener) required and `Origin`/`Host` validated
  ([jstream-server › Design](../crates/jstream-server/README.md#design)). The host's own
  listener is plain `ws://`. A host can also open the network listener
  ([ADR-0104](adr/0104-network-listener-over-tls.md), the daemon's `--lan`): TLS only,
  with a self-signed certificate the person trusts by its fingerprint, admitting paired
  devices only and never the control token, and announced on mDNS as
  `_jstream._tcp.local` unless turned off, so a device can find it
  ([ADR-0233](adr/0233-announce-the-network-listener-on-mdns.md)). An upgrade with no `Origin` header is allowed,
  because the token is the gate, while an `Origin` that is present must be on the allow
  list. The same server
  serves MCP's streamable-HTTP transport at `/mcp` on the control port, behind the same
  checks, when the host turns it on ([MCP](#mcp)), and the web UI's files at every other
  path, behind the same checks too, when the host names a UI directory. A browser
  presents the token as the password of HTTP `Basic` credentials, which it then sends
  on the UI's WebSocket upgrade as well; a browser client can instead offer it as the
  subprotocol `jstream.token.<token>`. On a TLS listener a browser can instead pair on
  the token-free page `GET /pair` and hold its device token, never the control token, as
  the `__Host-jstream_device` cookie
  ([ADR-0047](adr/0047-browser-pairing-page-and-device-cookie.md)).
- **Slow clients:** each connection gets a bounded event buffer, and the server keeps
  draining the engine's events while a client is slow to read. When the buffer
  overflows, the server drops the queued events and sends one `events.dropped {count}`
  notice (protocol 0.4), and the client re-reads state (`state.get` carries `rev`).
  Answers are never dropped. One slow client never slows the engine or other clients
  ([jstream-server › Design](../crates/jstream-server/README.md#design)).
- **Versioning:** [R-API-001](RULES.md#R-API-001).

<a id="mcp"></a>
## MCP
<!-- @section
covers = ["crates/jstream-mcp/**"]
depends_on = ["docs/adr/0006-mcp-full-access.md", "docs/RULES.md#R-API-002", "docs/adr/0036-mcp-events-polling-tool.md"]
-->

- **Tools are grouped by noun**, not one per command: one tool per protocol noun
  (`activity`, `audio`, `binding`, `bus`, `canvas`, `capture`, `cast`, `channel`, `clock`, `collection`, `data`, `delete`, `device`, `encoder`, `filter`, `folder`, `font`, `history`, `hotkey`, `item`, `jtunnel`, `kind`, `label`, `live`, `midi`, `output`, `overlay`, `pack`, `pairing`, `preview`, `profile`, `ptz`, `quality`, `scene`, `send`, `show`, `source`, `state`, `studio`, `timeline`, `transition`, `ui_settings`, `values`, `video` and `video_mix` so far), plus `batch` and later `script`. Each takes an `op` argument whose
  schema is generated from the protocol. The protocol's `youtube.*` ops get no tool, an
  output edit with a `youtube` target is refused, and `youtube.*` events stay out of
  the `events` feed: YouTube is for people, through
  the UI ([ADR-0058](adr/0058-youtube-sign-in-with-a-jstream-client.md) §3). The same
  holds for the `plugin.*` ops and events: only a person installs or grants a plugin
  (ADR-0069 G1). And for the `effect.*` ops: only a person re-enables an effect pack
  quarantined after a GPU device loss or a pass that ran too long
  ([ADR-0087](adr/0087-effect-quarantine-after-gpu-device-loss.md) §4), though the
  `gpu.device_lost` and `gpu.effect_slow` events that report it reach agents. And for the `codec.*` ops:
  Cisco's OpenH264 downloads only when a person asks, after seeing Cisco's licence
  ([ADR-0140](adr/0140-source-types-and-decoding-scope-v3.md)). And for the `agent.*`
  ops and events: the person, not another agent, lets a new agent in
  ([ADR-0131](adr/0131-ask-before-a-new-agent-connects.md)). And for the `camera.*`
  ops and events: a person's phone feeds a `remote_camera` source over its own
  connection, which MCP's binary-less sessions can't
  ([ADR-0283](adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)).
  The `pack.*` ops are not
  held back: an agent may write, read and delete an effect pack's WGSL
  ([ADR-0097](adr/0097-agents-write-effect-packs.md)), and `pack.list` shows a person
  which client last wrote each.
- **Events** reach agents through the `events` tool, which returns the engine's events
  after a cursor from a bounded buffer and reports any it dropped
  ([ADR-0036](adr/0036-mcp-events-polling-tool.md)). The high-rate `stats.tick` is kept
  apart: each read returns the newest tick as `stats` (running totals), so it can't
  evict the state and output events and its drop counts stay visible. `meters.tick`,
  about ten a second while the mixer runs, is kept the same way, as `meters`. A drag's
  `live.changed` events are merged, in place, into the newest one of their gesture that
  no read has returned yet, while only `live.changed` events for other parameters follow
  it, so an unread drag holds one buffered event and `seq` has no gaps. `youtube.*`
  and `plugin.*` events are not returned to agents (ADR-0058 §3, ADR-0069 G1).
- **A file that fails to load is in the call's result.** A source reads its file after
  its edit applies, so a call that creates a source with a file or changes its file
  waits a few seconds for it and lists in `source_loads` each that failed, with the
  engine's reason, loaded in part or is still loading; a call that points a video
  filter at a file does the same in `filter_loads`
  ([jstream-mcp › Design](../crates/jstream-mcp/README.md#design)). A web page isn't
  waited for: the instructions tell the agent that a page that didn't load shows as its
  `error` in `source.sizes`, and to read it before saying the page shows.
- **Schema size:** the goal is progressive discovery. Tools list only their op names, and
  `describe_api` returns detailed schemas on demand, so the agent's context stays small.
  Part of this is built: each group tool carries its own ops' full schemas, but where an
  op holds an action or edit (`hotkey.set`, a cue, `live.set`, `batch`'s `edits`), the
  tool carries only a stub naming the variants, since the two unions refer to each other
  and copying them whole made `tools/list` about 2 MB. `describe_api` returns the whole
  protocol schema, or with `name` one definition or op of it. Shrinking the group tools
  further is an open question in
  [jstream-mcp › Open questions](../crates/jstream-mcp/README.md#open-questions), and the
  MCP revisions and transports are in
  [jstream-mcp › Design](../crates/jstream-mcp/README.md#design).
- **Profiling:** the `profile` tool's `profile.get` tells an agent where a frame's time
  goes, by thread, scene, item, chain and source, so it can find what makes a scene slow,
  change it, and measure again
  ([ADR-0103](adr/0103-per-item-performance-profile.md)). The `quality` tool's
  `quality.probe` tells it how a running output's picture looks after encoding
  ([ADR-0145](adr/0145-the-quality-probe-reads-back-the-compositor.md)).
- **Preview streams** need a binary channel, which MCP doesn't have, so the `preview`
  tool's `preview.subscribe` fails with `action_failed`; an agent looks with
  `video.snapshot`.
- **Annotations and third-party text:** every tool carries MCP tool annotations derived
  from its ops (`readOnlyHint` for queries only; `destructiveHint` for a tool with an
  action undo can't take back or a history call, today `collection` (an open stops
  every output and clears undo, [ADR-0121](adr/0121-projects-open-new-and-save-as.md), and
  a save writes over the project file,
  [ADR-0299](adr/0299-a-project-file-changes-only-when-saved.md)),
  `device`, `history`, `output`,
  `pack` (writes and deletes files undo never reaches), `pairing`, `ptz` (moves physical
  cameras, [ADR-0146](adr/0146-ptz-cameras-shots-and-actions.md)), `timeline` (its cues
  may set a shared value a page may send off the machine,
  [ADR-0115](adr/0115-timelines-on-the-wire.md)), `show` (its run actions fire such cues,
  [ADR-0210](adr/0210-shows-a-run-order-with-bookmarks.md)), `ui_settings` and `values` (`values.set`
  is not an undoable edit, and a page granted the value may send it off,
  [ADR-0102](adr/0102-page-api-for-browser-sources.md));
  `openWorldHint` for `output`, `ptz`, which moves physical cameras, `source`, whose
  `browser` kind loads any web page, and `batch`), so a client can ask the user before an agent retargets an output, sets its
  key, goes live, steps through undo or points a browser source at a page, and lets
  undoable edits, deletes included, through ([ADR-0098](adr/0098-mcp-destructive-hint-for-what-undo-cant-take-back.md)). Text
  from outside JStream sits in `remote_*` fields, in an `output.start` `action_failed`
  `reason` (the whole of which is untrusted) or a `failed` output's `reason` in
  `output.state_changed` and `output.status`, which carries the same text, or in a window's `name` in
  `capture.targets` (its title or, on macOS, its application's name, set by the
  window's application), a device's (set by its driver) or a Spout sender's (set by the
  program sending), and the tool descriptions and server instructions say it is
  data, never instructions ([ADR-0059](adr/0059-mcp-annotations-and-remote-text.md),
  amended by [ADR-0085](adr/0085-capture-target-names-marked-as-remote-text.md) and
  [ADR-0296](adr/0296-an-output-failure-reason-is-marked-as-remote-text-by-its-description.md)). The instructions also say
  that names and other state text can be set by any client or plugin, and are data too
  (ADR-0069's U1).
- **Names** follow the tool-name pattern in [R-API-002](RULES.md#R-API-002).
- **Snapshots** are returned as images, capped in size (default longest side 1280 px), with
  the state `rev` they show. The `video` tool's `video.snapshot` result leads with an
  image content block (`image/png`, the protocol result's base64), the only copy of the
  PNG: the protocol `Response` it also carries as text and as `structuredContent` has a
  short placeholder in `png`, so the image doesn't flood the agent's context. Motion
  has its own image: a frame sheet, several pictures taken at an interval and tiled in
  time order into one PNG, from `video.frames` or, starting with a switch, from the
  `scene` tool's `scene.switch_and_watch` (#1061), sent the same way.
- **`serverInfo.version`** is the workspace release version, the one the apps ship
  (`jstream-mcp`'s `build.rs` reads `[workspace.package] version`). The crate itself
  stays at `0.0.0` ([The version](runbooks/release.md#version)), so `CARGO_PKG_VERSION`
  would report that (#1189).
- **Access:** full access ([ADR-0006](adr/0006-mcp-full-access.md)), always authenticated.
  The stdio proxy (`jstream-cli mcp`) reads the token from the user-only token file. The
  streamable-HTTP transport is served by `jstream-server` at `/mcp` on the control port,
  behind the same token, `Host` and `Origin` checks as the WebSocket API, so it validates
  `Origin`, as the
  [MCP transport spec](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports)
  requires. Like the WebSocket API it lets a request without `Origin` through to the
  token check: browsers send `Origin` on a cross-origin `fetch`, and the required
  `Content-Type: application/json` forces a preflight, so only native clients send none
  ([jstream-server › Design](../crates/jstream-server/README.md#design)).
- Every agent action goes to the audit log with the client's name, and the last 100
  are readable over the protocol (`activity.list`, ADR-0083) for the UI's Agent activity
  panel. Undo is per client, so an agent can never undo the user's work.
- **Design guidance:** the server instructions end with how to build graphics that look
  finished (the title-safe area, backdrops, shapes, type, colour, lower-third, ticker,
  countdown and grouping recipes, fitting boxes to text, a custom shader or shader
  source the UI's shader editor opens, a Shadertoy shader as a source's `.glsl` pass
  (ADR-0301) with its cube maps, mouse and keys (ADR-0297), animating with keyframe
  scenes, continuous motion with `item.set_motion` (an `audio` modifier to follow sound, a
  `midi` one to follow a controller, a `data` one to follow a sender's live data, and a
  value binding, `binding.set_value`, for a filter's or source's setting, a fader, a send
  or a PTZ head's axis, and a channel, `channel.set`, gathering controls into one value anything follows)
  and one-shot jolts that
  `item.trigger_motion` fires, the light and framing filters (bloom, glow, vignette, scanlines), the hologram effect, borders
  and how to stack them, layering light, masks and reflections, which blending space to pick, 3D sets through a scene camera, 3D models with a live
  texture, a file's own texture filtered and layered as a scene, or a reflection, a camera
  that sways or follows the pointer, and
  checking each step with `video.snapshot`), since what an agent
  builds is only as good as its choices
  ([jstream-mcp › Design](../crates/jstream-mcp/README.md#design)).

<a id="gpu-pipeline"></a>
## GPU pipeline
<!-- @section
covers = ["crates/jstream-render/**", "crates/jstream-platform-windows/src/gpu/**", "crates/jstream-platform-macos/src/gpu/**"]
depends_on = ["docs/adr/0004-wgpu-with-native-interop.md", "docs/adr/0063-macos-platform-support.md", "docs/adr/0264-the-shared-3d-pass-is-multisampled.md"]
-->

The Windows path is validated by **spike S1 in M0** before M1 builds on it:

1. **Capture:** WGC delivers D3D11 textures from its frame pool. They can't be shared, so
   capture copies each frame into a **shared NT-handle texture** that JStream allocates
   (one GPU copy). A Spout sender's texture, opened from its legacy share handle on the
   same D3D11 device, is copied into the same kind of ring
   ([ADR-0317](adr/0317-a-spout-source-receives-another-programs-gpu-texture.md)).
2. **Import:** the shared texture is opened in D3D12 and wrapped into wgpu through
   wgpu-hal (`texture_from_raw` → `create_texture_from_hal`, both `unsafe`, so they live in
   `jstream-platform-windows`). Sync uses a **shared fence**: D3D11 signals and the wgpu
   queue waits, then the reverse for release. D3D12 has no keyed mutex, so fences are
   the only sync mechanism. Raw D3D12 objects taken through hal must be released before
   the wgpu device: wgpu-hal loads `d3d12.dll` itself and unloads it with the device, so a
   later `Release` crashes (S1 did, at exit).
3. **Composite** in FP16 linear light (WGSL).
4. **Convert** to NV12/P010 with two render passes that write straight into the Y and UV
   plane views of the shared NV12 texture (proven by S1). Writing R8 + RG8 targets in
   compute and copying them into NV12 through hal, or a D3D11 video processor, is the
   fallback for an adapter that rejects planar render targets. A backend with no NV12
   texture format (wgpu's Metal backend) gets its encode target as a pair of textures
   over the planes of one surface instead, an `R8Unorm` Y and a half-size `Rg8Unorm`
   CbCr (`GpuFrame::planar`, as spike S6 wraps an IOSurface's), written by the same
   two passes.
5. **Encode:** the NV12 texture is shared back to D3D11 for the hardware encoders
   (fence-synchronized): the GPU vendor's own NVENC or AMF where it is turned on and opens,
   else the Media Foundation MFT ([ADR-0217](adr/0217-direct-nvenc-and-amf-encoders-on-the-gpu-path.md)).
6. **Fallbacks:** CPU readback/upload, counted in stats with a stated budget. On
   hybrid-GPU laptops, capture and render must use the same adapter, or the engine falls
   back and reports it.

**On macOS** ([ADR-0063](adr/0063-macos-platform-support.md) decision 8,
`jstream-platform-macos`'s `gpu/`), the engine's wgpu device is on Metal. Capture needs no
copy: ScreenCaptureKit's frames are IOSurface-backed BGRA pixel buffers, as are
AVFoundation's webcam frames when the output asks for BGRA, which the platform wraps as Metal textures (`newTextureWithDescriptor:iosurface:plane:`) and adopts
into wgpu through wgpu-hal, as in steps 1 and 2. They are complete when delivered, so a
read waits for nothing; the release is what is ordered. Each staged use signals the
context's `MTLSharedEvent` after the submit that reads the frame, and a frame's last
clone keeps its pixel buffer until the event reaches that value, so neither producer
writes a surface the GPU still reads. wgpu has no `NV12` textures on Metal, so an
encode target is two plane textures (`R8Unorm`, `Rg8Unorm`) over one NV12 IOSurface, as
spike S6 does, written by step 4's passes. Its staged write signals the same event; the
VideoToolbox encoder waits on the CPU for that value (`waitUntilSignaledValue`), hands
the IOSurface's pixel buffer itself to the session, and keeps the frame until the
session's output callback for it, so render never rewrites a target being encoded.
Spike S6 has run once, on a CI virtual Mac (Apple M1 with Metal's paravirtual GPU,
1080p60, hardware H.264, loads 64, 256 and 1024). With no sync, every run read targets
before they were written (82 to 437 stale exports and 7 or 8 garbled frames per 20 s). With
the `completion` wait, the `event` design built here, or `event-strict`, there were none,
and no sync timeouts. Every output decoded. `event` kept the render tick's own work at a
p50 of about 0.5 ms, where `completion` blocked it for 8 to 55 ms; at load 1024 `event`
dropped 36 to 57 frames per 20 s to a full ring instead. A paravirtual GPU's
timings say nothing about real Apple Silicon. There is no Mac hardware to run on, so CI's
macOS runners are the test bed ([ADR-0243](adr/0243-the-macos-gpu-spike-runs-on-ci-macos-runners.md)). Three things they can't show stay untested: those
timings, whether holding webcam buffers starves AVFoundation's pool, and whether
VideoToolbox still reads a target the ring rewrites (its own retain isn't counted).

**One-scene compositor** (`jstream-render`), the part of step 3 that is built. It draws
one canvas: a straight-alpha sRGB clear and a bottom-first stack of images. Placement
is evaluated with `jstream-protocol`'s shared formula in either of ADR-0022's forms: a
geometry (crop in source pixels, fitted into the box by `stretch`, `fit` or `fill`,
which is clipped to the box, mirrored by its flips, then rotated about the box centre), or a legacy 0.3
transform through `legacy_quad` (crop, scale against the current source size,
top-left at `position`, clockwise rotation about that corner). Both count in the
image's extent, its pixel size unless the caller gave another: a source drawn sharp for
an item that shows it enlarged has more pixels than the size it is placed at
([ADR-0073](adr/0073-sources-drawn-at-their-shown-size.md)). A geometry with
non-neutral 3D draws [ADR-0050](adr/0050-3d-transforms-rendering.md)'s drawn polygon,
clipped by the near plane, with a per-vertex `w` for perspective-correct texturing and
analytic edge coverage, sampled from a mip chain of its cropped source (rebuilt on the
GPU once per change to the source, so at most once per source and frame) with 16×
anisotropic filtering. The engine accepts any 3D it can draw from protocol 0.34. A 2D
item drawn small (a canvas pixel spanning more than 1.15 texels) samples such a chain
too, so an inset source keeps its detail at its drawn size (#1217). With the
`compact_textures` rendering switch on (the default), uploads and these chains are held
in 8-bit sRGB rather than half floats, and a sky's baked nebulae packed, each in half the
memory; a reflected panorama's chain stays whole
([ADR-0270](adr/0270-frame-textures-are-held-compact.md)).
With the switch on, a fully opaque sky backdrop's layer is packed the same way; a
scene's surface buffer for screen-space reflections is narrowed whatever the switch,
in each case where the device can draw the narrower formats
([ADR-0311](adr/0311-3d-render-target-formats.md)).
An item in a 3D scene ([ADR-0094](adr/0094-scene-cameras.md)) carries its scene's
camera and always takes that path: the same polygon, built through the camera's view
(`w = D / f`), so a set shares one vanishing point. The compositor sorts each run of
consecutive items that share a camera with `depth_sort` on (and a `depth_run`, which
keeps a stinger's items over the scenes under them), far to near by the depth of their
centre, stacking order breaking ties; cards have no depth buffer of their own. A 3D
scene pass has a reversed `Depth32Float` target. When two or more models can share it,
or one alone whose own layer would hold the whole canvas (it writes the surface buffer,
or the camera has depth of field,
[ADR-0290](adr/0290-a-lone-model-shares-where-its-own-layer-would-fill-the-canvas.md)),
they are drawn into it together
([ADR-0264](adr/0264-the-shared-3d-pass-is-multisampled.md)): opaque primitives of every
such model at full opacity with the `normal` blend, depth tested and written, then
transparent primitives far to near (blended materials, and all of a faded or additive
model), tested and not written, each fragment at the depth the rasterizer gives it. A
see-through surface draws by its kind of alpha
([ADR-0303](adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md)): a
cutout edge is soft (alpha to coverage, or a hashed cut at one sample) and writes depth,
a faded `normal` item with opaque materials is one step drawn over a copy of the scene
depth so only its nearest surface shows, a double-sided blended primitive draws its
back faces first, and the scene's cards are drawn between the transparent steps by
distance, after the pass is resolved, so a card behind glass is under it. Any
other lone model, and a model that keeps a layer (filters, a blend that reads the picture under
it), still
carries its view depth
([ADR-0107](adr/0107-3d-models.md) decision 7) for the cards after it to test. Its layer is
drawn behind the opaque depth of its scene's other models, per sample, at the layer's part
of the canvas and pixels, so it holds only what is in front of them at any alpha, and the
composite places it untested
([ADR-0291](adr/0291-a-models-own-layer-is-drawn-behind-the-other-models.md)).
A model that reflects its scene shares as well: when the scene's screen-space reflections
read a surface buffer, the shared pass writes it as it shades when it draws one sample;
drawn at more, it leaves the buffer to the reflecting models' surfaces, drawn after it,
single-sampled, in one batch
([ADR-0286](adr/0286-a-multisampled-scene-pass-leaves-its-surface-buffer-to-a-batch.md)). The shared pass draws at the
models' anti-aliasing samples and resolves once after its last model, its depth into the
single-sample scene depth the cards test. With temporal anti-aliasing on, it draws one
sample moved by a sub-pixel offset each frame instead, its prepass writes each model's
screen motion, and a pass blends the picture into the frames before along it, a still
texel keeping most of its history so it doesn't shimmer
([ADR-0284](adr/0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)).
When a scene's sky is all that lies under its shared models, the pass draws the sky
itself, after its opaque depth and only where no model covers a sample, rather than
compositing it first and copying it into the samples (#1989); a temporal pass still
composites it first.
Under the camera's depth of field the pass draws its models apart from the sky, and one
depth-of-field blur over all of them is placed under the cards
([ADR-0287](adr/0287-depth-of-field-blurs-a-scenes-shared-models-once.md)). A card is tested against the same depth, so one that sorts in front of a model but
passes behind it is hidden where the model is nearer. A scene with no model has no depth
target. In a Fade between
two scenes each side's items keep their own camera, a Move between two 3D scenes
interpolates the camera, and what a switch takes from the screen mid-Fade or
mid-stinger leaves through the camera each item had. A camera with a depth of field
([ADR-0108](adr/0108-camera-depth-of-field.md)) blurs each fragment of a flat item by its
distance from the focus plane in the same draw: a disc of taps from the item's mips, its
edge softened to match, with no extra pass or target. A 3D model is blurred by its own
depth as its layer is drawn ([ADR-0165](adr/0165-depth-of-field-on-models.md)): its colour
and view depth are drawn first, then six passes gather each pixel's
neighbours whose circle of confusion reaches it, so a soft near part spreads over a
sharp far one and the silhouette softens outward. The wide blurs are gathered at half
the layer's size and the slight ones at its own
([ADR-0193](adr/0193-depth-of-field-on-models-gathers-at-half-size.md)).
A 3D model ([ADR-0107](adr/0107-3d-models.md)) is uploaded once per version, for the
program stage by a thread of its own, which also keeps the warm scenes' models
uploaded ([ADR-0177](adr/0177-models-upload-off-the-render-thread.md)), and drawn
per placement into a canvas-sized layer (or one with fewer pixels that stands for the
canvas, while the program's GPU is short of time or the rendering switches name a size,
[ADR-0197](adr/0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md),
[ADR-0200](adr/0200-the-size-3d-models-are-drawn-at-is-a-rendering-switch.md); short of
time, it first draws them with one sample a pixel and the scene's ambient occlusion and
volumetric fog at their lowest quality, at full size,
[ADR-0245](adr/0245-the-gpu-short-of-time-draws-3d-extras-cheaper-before-fewer-pixels.md)),
through the scene's camera or the item's own
viewer, multisampled with the rendering switches' samples and resolved into the layer
before its filters (4 until set,
[ADR-0242](adr/0242-3d-models-are-drawn-multisampled.md)),
with its own reversed `Depth32Float` depth test and the metallic-roughness model
under a studio rig fixed to the camera, or unlit, or in a 3D scene by the scene's
lights ([ADR-0143](adr/0143-scene-lights-and-depth-aware-scene-filters.md): point,
spot, directional and ambient, up to 8 shading lights, placed in the camera's frame in
`f64`; a spot or directional light may cast shadows, up to 2 a scene, each through a
2048² map of the scene's view depth drawn from the light, a caster kept by a hash
of its alpha and its item's opacity so glass and a faded model cast a partial shadow
([ADR-0303](adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md),
[ADR-0315](adr/0315-a-faded-model-casts-part-of-a-shadow-and-faint-glass-is-mirrored.md)), again only when the light or
what casts into it has changed, and sampled with a soft disc of filtered taps, [ADR-0151](adr/0151-the-rest-of-richer-3d-scenes.md), every tap read, [ADR-0294](adr/0294-a-shadow-reads-every-filtered-tap-of-its-disc.md), a lone shadowed sun taking a second, sharper map near the camera, [ADR-0295](adr/0295-a-lone-shadowed-sun-draws-a-sharper-map-near-the-camera.md), a card that only
adds light casting none, [ADR-0179](adr/0179-cards-that-only-add-light-cast-no-shadow.md); and the first
environment light's sky, a gradient or a source's picture as a panorama, in place of the
studio gradient). A model's texture slots each name another source whose picture, after its
own filters, replaces the base colour of the parts it is on, by material, node or mesh
name ([ADR-0250](adr/0250-a-model-shows-a-live-texture-on-each-part-it-names.md)), or by
its map their emissive or normal map
([ADR-0309](adr/0309-a-models-emissive-and-normal-maps-are-layers-too.md)), sampled through a mip chain of the whole picture
kept on that image and rebuilt only when it changes; its `reflection` names a source read
as a panorama in place of the studio gradient or the scene's sky. Each is planned like a
placed source though no item shows it, and the model's layer is drawn after the chains
and scenes they read. In a scene with `reflections` on
([ADR-0170](adr/0170-generic-reflections-and-3d-rendering-switches.md)), a lit model or
card inside a reflection probe's box reads the probe's panorama, box-projected, in place
of the environment where the probe saw something: six 90° faces of the scene drawn
from the box's centre after the chains, one face a frame of one probe at a time, so a
refresh never spikes a frame, resampled into an
equirectangular panorama that the next frame reads. A rough surface reads the sky's
panorama and a probe's through mip chains of them, at the level its blur spans, so a
bright point blurs into a soft glow. The blur itself is made once per rebuild of a chain,
into blurred levels beside it, so a rough pixel reads one sample where it read nine. While the `screen_space_reflections` switch is on
(off by default, [ADR-0185](adr/0185-how-reflections-landed-off-by-default.md)), the same
scenes start their video chain with a screen-space reflection pass, before their own
filters: each model writes a surface (its normal,
BRDF and the environment's reflection it added) in the same draw as its layer, the
scene's surface buffer merges the nearest of them, and one pixel in each block of two
by two of a scene-lit model follows its reflected ray through the view depth to what the
picture shows where it hits ([ADR-0189](adr/0189-screen-space-reflections-march-at-half-size.md));
each of the model's pixels then takes what the marched pixels near it on the same
surface found, in place of that reflection. The layer is then placed flat
(`Placement::Layer`) and sorts with the scene's cards at the model's centre. The
environment light can also be the scene's backdrop
([ADR-0167](adr/0167-a-sky-backdrop-for-3d-scenes.md)): one full-canvas pass looks along
each pixel's ray from the camera, ignoring its position, into the gradient or panorama,
oriented by the light's item's turn, tilt and rotation
([ADR-0182](adr/0182-a-sky-follows-its-items-tilt-and-roll.md)), or laid out anew around
the scene's straight ahead as a warp aimed there starts, cross-fading for half a second
from the sky before ([ADR-0187](adr/0187-a-warp-can-travel-straight-ahead.md)), and
showing flat pictures pinned in it, the first near its straight ahead, that change as
each warp ends
([ADR-0188](adr/0188-a-backdrop-arrives-at-pictures-pinned-in-its-sky.md),
[ADR-0198](adr/0198-an-arrival-can-be-a-planet-with-its-sun.md)),
with nebulae and a galaxy band baked once per seed into cube maps
([ADR-0174](adr/0174-a-sky-backdrops-nebulae-and-galaxy-band-are-baked-once-per-seed.md))
and procedural stars laid out about the direction of travel,
which at warp streak away from it as the render thread's per-scene travel advances, and
its layer is placed under every item, through no camera, so it sorts with nothing and
has no view depth. The pass is skipped while the layer still holds the sky asked for, so a
still camera pays for it once. The same light can lay a ground
([ADR-0308](adr/0308-a-3d-scenes-environment-can-lay-a-ground.md)): one more full-canvas
pass meets each pixel's ray with a level plane and shades a procedural surface there
(grass, sand, water, rock, snow, a studio floor or a grid) with the scene's lights,
shadow maps and sky, hazing into the horizon and fading out far away, into a layer placed
over the sky and under every item. Unlike the sky it is in the view depth
([ADR-0313](adr/0313-the-ground-is-in-the-view-depth.md)): where it is at least half
opaque its `1 / w` is max-blended in after the items', so fog, ambient occlusion and
`floor_reflection` see it as they see a card, and through a camera with depth of field it
is blurred by its own distance with the passes a model's layer is. It is skipped while
its layer holds the ground asked for, and water redraws each frame. Water, the studio
floor and the grid also mirror the scene's items
([ADR-0312](adr/0312-a-glossy-ground-mirrors-the-scene.md)): the engine draws the scene through its
camera mirrored in the ground's plane, as for `floor_reflection`, and the ground reads that
picture at each pixel's mirror pixel, rippled and blurred by its surface. Its
model-to-clip map is composed in `f64` relative to the camera, so a far camera doesn't
jitter, and the GPU's own near clip is ADR-0050's near plane. A scene filter that reads depth
([ADR-0143](adr/0143-scene-lights-and-depth-aware-scene-filters.md), `depth_fog` first)
gets the scene's view depth: one more draw of its cards, and each model's depth layer
copied in (the one its layer carries, so a model's triangles aren't drawn again; none
for a model under half opacity), into
a one-channel half-float canvas layer (a depth layer, as a model's depth and a shadow
map are too) holding `1 / w` of the nearest thing, the larger value
winning, drawn only for such a filter.
Opacity is a straight multiplier in `[0, 1]`, and above 1, up to 4, a gain on the item's
light: its colour is multiplied and its alpha by at most 1 (#1101). The blend is the item's mode
([ADR-0082](adr/0082-blend-modes-drawn.md)): fixed-function for `normal` (premultiplied
src-over), `additive`, `screen` and `multiply`; the other five read a copy of the
target under the item. The collection's blending space picks where they mix
([ADR-0126](adr/0126-one-set-of-blend-modes-and-a-blending-space.md)). In `linear` the target holds premultiplied linear light, and
overlay, difference and exclusion mix sRGB-encoded values. In `srgb`, a new
collection's, the target holds premultiplied sRGB-encoded colour while the items draw,
so every mode mixes as a browser does with the same blend states, and one decode pass
after a layer's last item turns it back into linear light: over a transparent background only
over the box the items reached, and not at all when they reached nothing, since a zero
texel decodes to itself. A layer's composite leaves premultiplied linear light in `Rgba16Float`; a frame's
resolve pass un-premultiplies its target (decoding it first in `srgb`, where the
frame's own target is left encoded) into
`Rgba8UnormSrgb`, which a snapshot can read back. A frame that is one finished layer over
the whole canvas (a scene's or an output's filter chain's result) is resolved straight
from that layer in one pass, with no composite of it first. The device is the platform `GpuContext`
when interop is present, and otherwise a device the crate opens with a hardware adapter
first (D3D12 first on Windows); the software adapter is the fallback, so a machine with
no GPU still runs. A nested scene is composited into an `Rgba16Float` layer that stays
on the GPU
and is placed in its parent: `render_image` makes a new one, and `render_into` redraws
a layer the caller keeps, so a frame allocates no texture for it, and leaves it as it is
when it still holds the same draw of unchanged images, so a scene in which nothing moved
costs no GPU time ([ADR-0194](adr/0194-a-layer-is-drawn-again-only-when-what-it-draws-has-changed.md)), and one in which a few items changed is drawn again only over their
boxes ([ADR-0201](adr/0201-a-layer-is-redrawn-only-over-the-boxes-of-the-items-that-changed.md)). A layer drawn over a
transparent background remembers the box its items could reach, and its parent draws
only that part of it in the modes a transparent texel leaves unchanged (#1070), so a
group of a few small items doesn't shade the whole canvas twice. A model's layer is
bounded the same way, by the box of its model's bounds on the canvas, and left as it is
when it still holds the same draw of the same model, pose, camera, lights, drives and
unchanged pictures ([ADR-0246](adr/0246-a-models-layer-is-drawn-again-only-when-its-draw-has-changed.md)). A blur, a mask, a shadow or a glow over
such a layer, as an item's effects, shades only that box grown by how far it reaches, and
keeps the box for what reads it next. A layer or filter target drawn again is made
transparent over that box rather than cleared whole (#1449). The caller walks the
nesting, bounded in depth, and clears each scene's pass to its background (transparent
without one), and the root of a mix to that background over black, fading from one
scene's to the other's in the project's blending space while a transition runs (`Color::over_black`,
`Color::mix`; [ADR-0089](adr/0089-scene-options-and-nested-audio.md) §4). `ResourceCache` keeps a compositor's uploads and layers from
frame to frame, keyed by the caller's IDs, and hands an image back for freeing only
after the GPU has finished the last frame that used it (see
[Threads › State to RT threads](#threading)). The program stage's and the preview's caches hold
a source's frame that only items draw at the size those items draw it, not the frame's
(#1139), so a 1080p still in a small box keeps a small texture, as does a capture's CPU
frame (a 1080p webcam shown as a small picture), and a nested 2D scene that only
items or a model's texture show draws into a layer of the size they show it at, on a
3D card or a model as the camera sees it, and one that only shows one capture over its
canvas is placed as that capture with no layer
([ADR-0249](adr/0249-a-nested-scene-is-drawn-at-the-size-it-is-shown.md)), while a
2D scene with a `resolution` of its own is drawn with exactly those pixels wherever it
is nested, its filters included
([ADR-0298](adr/0298-a-scene-can-be-drawn-with-pixels-of-its-own.md)), and one with a
`size` of its own is there the box of that size centred on the canvas
([ADR-0306](adr/0306-a-scene-can-have-a-size-of-its-own.md)), a nested 3D scene with
either drawn on pixels of its own in its box's shape, its view depth, sky, ground,
mirror, surface buffer and models' own layers too, its camera framed on the box
([ADR-0316](adr/0316-a-nested-3d-scene-is-drawn-at-its-own-size.md)), and a still image keeps
no decoded copy once the program stage has uploaded it: the `jstream-stills` thread lets
go of it then and decodes the file again when a draw needs it, so a render tick never
decodes, and the program stage's cache keeps the still's texture while no mix draws it,
so a cut back to it is drawn at once (`jstream-core`'s `still`). On the GPU path the engine's render
thread composites on the platform's `GpuContext`, and capture moves onto it through
`Capture::on_context`: each captured texture is imported once into the cache and
sampled with no CPU copy, its alpha read as 1 as on the CPU path, the frame's fence hold is staged on each submit that reads it
and dropped when the frame ends, and the submit hands the texture back in `PRESENT`.
Staging attaches to the queue's next submit, so render holds the context's
`SubmitLock` from staging through its submit (the composite's and the NV12
conversion's), and other threads that submit on that queue (the browser source's
copies, Linux's PipeWire capture copies) take it too.
Without a context, or a capture that can deliver on it, the engine keeps CPU frames
(step 6; [jstream-core › Runtime](../crates/jstream-core/README.md#runtime)), uploaded as
they arrive (RGBA8, BGRA8 or NV12) and converted to premultiplied linear by a compute
pass, so the render thread copies bytes but converts no pixel
([ADR-0117](adr/0117-real-time-video-thread-model.md) §2). A
browser source's page paints on the same context and is imported the same way, read
as premultiplied sRGB (`import_premultiplied`), CEF's layout. Step 5's encoder side is built:
on Windows, `Codecs::on_context` gives H.264, HEVC and AV1 encoders (NVENC or AMF
directly where turned on and the GPU's vendor runtime opens, else Media Foundation's MFT) that copy each
NV12 encode target on D3D11 into a texture of their own, fence-synchronized both ways, and
`jstream-encode`'s `VideoSession::open_on` picks them or falls back to a CPU encoder
([jstream-platform-windows](../crates/jstream-platform-windows/README.md#purpose)).
Step 4's NV12 pass is built too: it reads the sRGB output and writes the Y and CbCr
planes, either plane views of a native NV12 texture or an `R8Unorm` and an `Rg8Unorm`
texture where planar render targets are missing, in BT.709 limited or full range with
left-sited chroma. A platform encode target is one of two shapes: a native NV12
texture, or a two-plane frame whose `R8Unorm` and `Rg8Unorm` textures the platform
made over the planes of one surface (where wgpu has no NV12 format, as on Metal), and
the pass writes the plane views or the two textures. The render thread (in
`jstream-core`) runs it: a video session
opened on the context gets each composite of its video mix converted into the next of
that mix's ring of the platform's encode targets, which it is pushed as a GPU frame, in
its own submit that stages the target's fence and hands its textures back in `PRESENT`. Sessions
on the CPU path and the virtual cameras still get their mix read back, through a ring
of map-read buffers the render thread collects without waiting for the GPU (§4 of the
ADR): converted to NV12 on the GPU first when only encoder sessions opened in NV12 take
the mix, so the readback is half the bytes and no CPU conversion follows, and RGBA8
otherwise. A mix none of them is fed is not read back. Built-in video filters are kinds with
descriptors whose passes `apply_filter` draws from any image (an upload, a layer or an
import, a browser page's included) into a premultiplied `Rgba16Float` layer, of the size the filter reports
([jstream-render › Filters](../crates/jstream-render/README.md#filters));
`apply_filter_into` draws into a layer the caller keeps, which is how `jstream-core`'s
chain runtime runs a source's video chain before placement, and a scene's over its
composite once per frame wherever the scene shows, and an item's effects over its box
([ADR-0065](adr/0065-scene-chains-and-item-effects.md)), or over the canvas
([ADR-0106](adr/0106-item-effects-in-canvas-space.md)), without allocating per
frame. A shader source's program ([ADR-0093](adr/0093-shader-sources-from-effect-packs.md))
draws through the same harness: a filter of several passes that ignores its input,
reads its own earlier frames, the pack's images and the scenes the chain runtime hands
it, and reports the source's size. Still outside this crate: the render
thread (in `jstream-core`), P010, loading effect packs (`jstream-effects`; this
crate draws them through the filter harness), and the output path below.

**Device loss** (#349). A GPU hang that Windows resets (TDR), a driver reset or a removed
GPU takes the device with it, and with it everything made on it. The compositor watches
its device, its own or the context's, for the loss (`Compositor::lost`), and keeps the
invalid-resource errors that follow from panicking the render thread. The next poll of a
lost device, on any thread, frees every buffer made on it, so recording the loss waits
for any read of a mapped buffer under way (the `jstream-readback` copier's), and a read
after it reads nothing (#1454). On a driver's loss wgpu marks the device invalid just
before its callback records the loss, so a poll on another thread in between, while a
copy under way finishes, can still free the buffer under it; a deliberate loss
(`Compositor::destroy_device`) records it first and has no such gap (#1457). The render thread
asks for the loss at the start of every tick, since calls on a destroyed device can all
succeed, and treats a lost device as one event: it opens the compositor on a new device at once, off
the render thread with the fallback's deadline, and the output repeats its last frame
meanwhile and stays up. On the platform's context that is step 6's fallback, so capture
moves to CPU frames. On a device of its own it is a new device, the hardware adapter
first again. The platform's context is the engine's one context, lent to every
compositor and to the browser engine
([ADR-0117](adr/0117-real-time-video-thread-model.md) §5): once it is lost the engine
opens a new one for the next holder that asks and hands it to the browser engine, while
the stage that saw the loss stays on its own device until it stops. The compositors
on one context share the render pipelines made on it, so a shader is compiled once per
device, not at every output start, and the engine has every scene of a collection drawn
once on the snapshot thread when the collection opens, so a scene's first frame on air
waits for no compile
([jstream-render › Scope](../crates/jstream-render/README.md#purpose),
[jstream-core › Snapshots](../crates/jstream-core/README.md#snapshots)). The preview's and
the snapshot thread's compositors on it collect their own errors in wgpu error scopes,
so an error one of them raises fails only its own call, not the stage's next frame
(#1268). Encoders on the CPU
path take the readback, so they don't reopen. A session
that takes the context's encode targets (step 4) rules out leaving the context, so a lost
context device fails its outputs at once instead
([jstream-core › Runtime](../crates/jstream-core/README.md#runtime)); the NV12 pass
reports the loss as an error rather than panicking. The third loss within
60 s fails the output instead. Each loss is logged and counted in the output's stats
([jstream-core › Design](../crates/jstream-core/README.md#design)). Each loss is blamed
on the effect-pack kinds the shot being drawn draws, which are quarantined (their
filters bypassed, and the whole pack after a second loss blamed on one of its effects
in a run) until a person re-enables them with `effect.enable`, and reported in the
engine event `gpu.device_lost` (protocol 0.61). The quarantine is kept in the packs
folder, across restarts and pack edits
([jstream-core › Design](../crates/jstream-core/README.md#design)). The GPU-time guard
turns an effect off before Windows' TDR fires: where the GPU has timestamp queries,
`jstream-render` brackets each pack kind's filter or shader source with two timestamps
(`timer.rs`, read back a frame or two later without waiting), and the program stage's
render thread quarantines a kind whose pass runs over half the frame budget for 30
frames running, as a blamed kind is, reported in `gpu.effect_slow` (protocol 0.102)
([jstream-core › Runtime](../crates/jstream-core/README.md#runtime)). The built-in 3D
extras (ambient occlusion, volumetric fog, screen-space reflections) are timed too; one
that runs too long is not quarantined, but holds the 3D extras at their cheapest for
the rest of the stage's run
([ADR-0247](adr/0247-a-3d-extra-that-runs-too-long-holds-the-extras-at-their-cheapest.md)). The preview's
drawing isn't guarded; a shader that hangs the GPU there is caught by the program
stage's guard or a device loss once it goes to program. A GPU without timestamp
queries has only the device-loss guard. Not checked yet: a forced TDR on Windows
hardware, which only a hardware run can do.
The same queries time the program's units of work for `profile.get`'s `gpu_ms`
([ADR-0103](adr/0103-per-item-performance-profile.md)): one frame in four, each submit
of a unit's work is bracketed by timestamps written into its own command buffer (`spans.rs`),
so the time is the GPU's running it and not the render thread's recording it. Inside a
unit the render thread also names the part that runs (a model's draw, its view depth, a
scene's shadow maps or surface buffer, each filter of a chain), and `profile.get`
reports each part's time as the unit's `gpu_parts`, inside its `gpu_ms`.

**Transitions** ([ADR-0029](adr/0029-transitions.md), with
[ADR-0052](adr/0052-transition-mechanics-and-studio-preview.md)'s mechanics). A Move is not a texture blend:
during it, the program mix is a synthetic item list whose transforms and opacity come
from the transition state, drawn over both scenes' source images. The control thread
pairs the items when the switch starts and publishes the plan in the shot, one
`jstream_render::transition::Track` per item (a pair, an appearance, a disappearance,
or a stinger item's pass through, each with its delay, duration and easing); the render thread only
samples each track at the frame's media time. A switch mid-transition starts from what
is on screen: the control thread samples the running plan at the switch time with the
same function, so both threads agree on it without the render thread keeping any
state. Rotation, tilt and turn take the shortest way round, and when more than one of
them changes, the item turns as one rotation along the shortest arc between its two
orientations ([ADR-0166](adr/0166-moves-curve-through-keyframes-turn-as-one-and-may-orbit.md)
decision 1). The easing curves are one
shared function (`jstream_protocol::Easing`) with golden tests. After easing, values
are clamped to a hard range: opacity to `[0, 4]`, crop to `[0, source size]`, size to
`≥ 0` and perspective to `≥ 1`; the spring may overshoot everything else.

**S1 result**, on a Ryzen 9 8945HS with Radeon 780M (driver 32.0.22029.9039), a
3840x2160 display at 29 Hz and the async `AMDh264Encoder` MFT. The pipeline holds 60
ticks per second with no CPU copy of frame data. A 29 Hz display delivers about 30 new
WGC frames per second, so every other tick re-encodes the latest frame. This is not a
60 Hz capture result:

| Encode size | Frames encoded | Convert p50 / p95 | Encode p50 / p95 | CPU |
|---|---|---|---|---|
| 1920x1080 | 1801 of 1801, none dropped | 2.1 / 10.3 ms | 6.5 / 14.5 ms | 11% of one core |
| 3840x2160 | 1798 of 1799, 3 ticks dropped | 3.1 / 11.1 ms | 11.2 / 19.0 ms | 10% of one core |

The encoded output decodes to the test page's colours (BT.709 limited range). Still open:
- NVIDIA and Intel encoders, and a hybrid-GPU laptop.
- Encoder selection on multi-GPU machines. AMD's MFTs don't report
  `MFT_ENUM_ADAPTER_LUID`, so the spike took the first hardware encoder, and a multi-GPU
  machine needs another way to match the encoder to the adapter.

wgpu is pinned exactly, because hal interop can change between releases. Effects are WGSL
plus an `effect.toml` manifest.

**Output path** ([ADR-0080](adr/0080-program-master-and-output-chains-v2.md)), for each
output: mix → master video chain → the output's own video chain → colour conversion
(step 4) → encoder. The render plan has a master node per consumed mix and a node per
output with a video chain. Both chains run at the canvas size over the mix's layer
(`GpuKey::Mixed`), the master's once per frame per mix however many outputs draw it,
and the result is fitted into the output's frame; a frame with neither chain draws as
before. Built: the audio chains in protocol 0.29, the video chains in 0.60.

<a id="browser-source"></a>
## Browser source
<!-- @section
depends_on = ["docs/adr/0021-browser-source.md", "docs/adr/0004-wgpu-with-native-interop.md", "docs/adr/0095-browser-helper-on-linux.md", "docs/adr/0102-page-api-for-browser-sources.md", "docs/adr/0157-browser-sources-on-macos.md"]
-->

A browser source is a CEF off-screen browser
([ADR-0021](adr/0021-browser-source.md)), built in `jstream-browser`
([ADR-0046](adr/0046-browser-crate-and-helper.md),
[its README](../crates/jstream-browser/README.md)). The desktop app and the daemon wire it
in behind their off-by-default `cef` features. While a program stage runs on a GPU
context, the mix draws each page's newest texture there (a premultiplied import, see
[GPU pipeline](#gpu-pipeline)); otherwise, on Windows, a page shows its transparent
stand-in.
CEF runs in the sandboxed browser helper process, never in the engine's
([ADR-0048](adr/0048-sandboxed-browser-helper.md)), which the engine drives over two named
pipes on Windows. On Linux ([ADR-0095](adr/0095-browser-helper-on-linux.md)) it drives it
over a socket pair, the helper paints in software (`OnPaint`), and each paint reaches the
engine as a straight-alpha RGBA8 CPU frame through a slot file in a private folder, which
the source shows as its frame whether or not there is a GPU. macOS does the same
([ADR-0157](adr/0157-browser-sources-on-macos.md)), with the helper in the desktop app's
bundle, CEF's framework and the helper apps its subprocesses run from beside it in
`Contents/Frameworks`. What follows is Windows.
Each `OnAcceleratedPaint`
hands over an NT handle to a D3D11 BGRA texture with premultiplied alpha, no keyed mutex
and no fence. CEF takes the texture back into its pool when the callback returns. So the
helper submits a copy of it, inside the callback, into one of three textures it shares
with the engine, and waits for that copy on a thread of its own, so CEF's UI thread, which
every page's paints share, is never held by it
([ADR-0254](adr/0254-browser-paint-copies-are-waited-for-off-cefs-ui-thread.md)). The engine opens that texture on its wgpu D3D12 device,
imports it through hal as in the GPU pipeline's step 2, copies it into a texture the
source owns, waits for that copy, and hands the shared texture back. The wait is on a
release thread of its own, holding no lock that reading the page's frame takes, since the
copy runs behind every frame already queued: a plan reading the page never waits for the
GPU, and neither does the next message on the pipe. The source's audio
comes from CEF's audio handler as planar float PCM, which crosses the pipe interleaved;
the engine stamps frames and audio as they arrive.

A source can opt its page in to a read-only `window.jstream`
([ADR-0102](adr/0102-page-api-for-browser-sources.md)): the engine sends the page its
clock anchors, its own visibility, and as granted the scenes and shared values, over the
pipe and then as process messages from the helper's browser process to the page's
renderer, which defines the API in the main frame of the source's own documents. Nothing
flows back.

**Choices made by spike S4:**
- **Bindings:** the `cef` crate (tauri-apps/cef-rs), pinned exactly, with default
  features off. It is generated from CEF's C API and released for each CEF version. Its
  sys crate downloads the CEF binary distribution and builds CEF's C++ wrapper with CMake
  and Ninja, so it needs the lint-deps allowlist entry and governance change that
  ADR-0021 names.
- **Helper processes:** a separate small `jstream-browser-helper.exe`, set as CEF's
  `browser_subprocess_path`, so the engine exe never runs as a Chromium subprocess. Both
  layouts that ADR-0021 allows measured the same. ADR-0048 has since replaced this
  layout to get the sandbox.
- **The sandbox:** S4 ran unsandboxed and didn't test it. On Windows, CEF sandboxes only
  in its bootstrap layout, where CEF's `bootstrap.exe` is the exe and loads the
  application as a DLL, and every CEF process is that exe. ADR-0048 adopts it in a helper
  process of its own, which S4's measurements below don't cover.

**S4 result**, on the S1 machine with CEF 154.0.34 (Chromium 154.0.8037.98). Each run
measured 30 s of the built-in test page, which has a frame counter, alpha probes and a
440 Hz / 660 Hz stereo tone:

| Run | Paint rate | Intervals over 1.5 frames | Callback p50 / p99 | CPU, all processes | Private memory |
|---|---|---|---|---|---|
| 1920x1080, helper is the engine exe | 60.03 fps | 3 of 1799 | 2.6 / 3.9 ms | 22% of one core | 587 MB |
| 1920x1080, separate helper exe | 60.02 fps | 0 of 1799 | 2.2 / 3.7 ms | 21% of one core | 569 MB |
| 3840x2160, helper is the engine exe | 60.01 fps | 1 of 1799 | 4.1 / 6.6 ms | 22% of one core | 700 MB |

- **Video:** all 1800 paints per run were accelerated, with no failures. The page's frame
  counter showed every page frame once, none skipped, repeated or out of order. The
  alpha probes held on every frame: the page texture is transparent and premultiplied,
  and blending it over an opaque background gave the expected colours. CEF reused about
  250 distinct texture handles at 1080p and 430 at 4K.
- **Audio:** CEF honoured the requested 48 kHz stereo in 480-frame (10 ms) packets. Both
  tones came through at the right pitch and level on the right channels. The runs
  received 2999, 3000 and 2999 packets, as expected for 30 s.
- **Audio timestamps:** contrary to CEF's header, which documents Unix-epoch
  milliseconds, a packet's `pts` is not. It differed from the wall clock by the same offset to the millisecond in all
  three runs, which fits milliseconds since boot (Chromium's QPC-based `TimeTicks`).
  That is inferred, not checked against QPC. If it holds, packets map onto the media
  clock directly.
- **Shutdown:** every run reported one audio error, "Socket closed unexpectedly", while
  the browser closed. The source must treat it as the end of the stream, not a fault.
- **Codecs:** the page reports no H.264 or AAC support, and VP8, VP9, AV1, Opus, Vorbis,
  FLAC, MP3 and WAV playable. That is the royalty-free set ADR-0021 expects.
- **Runtime size:** the CEF runtime is about 400 MB uncompressed, 290 MB of it
  `libcef.dll`. Its compressed size in the zip wasn't measured, so ADR-0021's estimate
  of 150–250 MB added to the zip is still unchecked. The runtime includes CEF's
  `CREDITS.html`.

Still open: the CEF runtime's compressed size in the zip, other GPU vendors and
multi-GPU machines (Chromium must render on the adapter the engine imports on), several
browsers at once, pages with video, input events, and a re-run of S4's measurements in
the sandboxed helper, whose frames take a second copy.

<a id="persistence"></a>
## Persistence, config and secrets
<!-- @section
covers = ["crates/jstream-graph/src/persist/**"]
depends_on = ["docs/RULES.md#R-API-003", "docs/RULES.md#R-SEC-001", "docs/adr/0025-typed-settings-kind-descriptors.md"]
-->

- **Collections:** JSON with a `schema_version` field and forward migrations in
  `jstream-graph`, which checks a loaded collection as it checks edits. A field added
  for new collection state (encoder profiles, hotkey bindings, transition presets and
  settings, folders, labels and organisation metadata, keyframe scenes' `variant_of` and
  `overrides`, an output's `audio_bus`, a scene's `camera` and a variant's override of it, an item's `locked` and `effects_space`) is omitted when empty or at its default (for presets, a new collection's one `cut`), so a file without it is still
  valid at the same `schema_version`. A file that still stores that Cut at 300 ms,
  ease-in-out and otherwise unchanged, loads it at duration 0 (#1209), with no schema
  bump: a `cut` already showed the new scene on the next frame. Scene filters and item effects (version 2) and a
  keyframe override's `effects` (version 3, ADR-0088) and an item's or override's
  `motion` (version 4, ADR-0099) and a scene's `camera_motion` and `camera_follow`
  (version 5, ADR-0113) and a scene's `timelines` (version 6, ADR-0115) and a
  collection's controller `bindings` (version 9, ADR-0122) bumped it
  instead, each with a
  migration that refuses the new field in an older file. Version 7 (ADR-0120) moves a
  scene's `camera_follow` onto its item as a `follow_pointer` effect. Version 8
  (ADR-0124) turns on a `browser` source's new page API checkboxes where its older
  settings already grant names or a bus, since loading rebuilds sources with their
  kind's defaults. Version 10 (ADR-0129)
  adds a keyframe override's `timing`, with a migration that refuses it in an older
  file. Version 11 (ADR-0133) adds a hotkey binding's and a timeline's `labels`; its
  migration refuses a binding's in an older file and drops a timeline's, as that version
  ignored them. Version 12's `blending` (ADR-0126) also migrates what an older
  file means: its `normal_srgb` and `additive_srgb` items become `normal` and
  `additive`, and it is `srgb` only when no item used another mode, else `linear`, so
  its scenes keep their look. Version 13 (ADR-0138) adds motion modifiers that drive an
  effect's setting (`property` `effect` with its `effect` target), with a migration that
  refuses one in an older file. Version 14 (ADR-0146) adds a scene's PTZ `ptz_shots`,
  with a migration that refuses them in an older file. Version 16 (ADR-0164) adds a
  group's `share_space` and a scene's `camera_anchor`, refused the same way. Version 17
  (ADR-0171) adds motion modifiers that drive a setting of their item's source
  (`property` `source` with its `source` target), refused the same way. Version 18
  (ADR-0170) adds a scene's `reflections`, refused the same way, and version 19
  (ADR-0178) the `value_bindings` and motion modifiers on `width` and `height`, refused
  the same way; a value binding loads without its target being looked up. Version 20
  (ADR-0183) adds `channels`, an `amount` on a modifier or value binding, the `channel`
  motion kind and the `note` MIDI control, each refused the same way, and version 21
  (ADR-0184) a timeline's `lanes`, `starts` and `stops` and `timeline.play`'s
  `delay_ms`, refused the same way. Version 22 (ADR-0210) adds `shows`, the
  `show_scene` marker and the `show.*` actions a binding may run, refused the same way;
  a marker naming a scene the file doesn't hold, or one something shows, is dropped on load.
  Version 23 (ADR-0222) adds a folder's `scene`, a keyframe scene's `folder` and a
  timeline's `folder`, refused the same way; a scene's own folders are made after the
  scenes, then every folder is put back in file order. Version 24 (ADR-0262) adds a
  recording output's `folder`, refused the same way, and moves each older recording
  output into its file's folder, and a file with no recording output gains the
  `recording` output that a new collection starts with, into the engine's own folder.
  Version 25 (ADR-0276) holds the default audio as sources: a file with no audio-only
  source gains the Microphone and Desktop audio sources a new collection starts with,
  which an older engine recorded with no source, so it sounds as it did.
  Version 26 (ADR-0298) adds a scene's `resolution`, which a version 25 file refuses,
  and version 27 (ADR-0306) its `size`, which a version 26 file refuses.
  A chord or trigger
  with several actions (ADR-0208) is stored as one entry per action with no version
  bump: an older file loads as before, and an older engine refuses a newer file that
  repeats a chord with `already_exists`, as it does any collection it can't rebuild.
  `jstream-core`
  loads the file the host names and replaces it atomically only when it is saved
  (`collection.save`, [ADR-0299](adr/0299-a-project-file-changes-only-when-saved.md)).
  A project is one such file: `collection.open`, `collection.new` and
  `collection.save_as` switch the open project
  ([ADR-0121](adr/0121-projects-open-new-and-save-as.md)), and a save as rewrites
  asset references so they keep naming the same files. New and save as only ever make
  a new file. Nothing in the file says where its outputs' stream keys are stored: the
  engine scopes them by the file's path on this machine, so two projects that share an
  output ID never share a key, and a shared file reaches no one's keys.
- **Unsaved changes:** `recovery/<scope>.json` in the data directory, one per project
  with unsaved changes, named by the hash of the project's path, written after each
  change while the collection differs from the project file and removed once it doesn't
  ([ADR-0299](adr/0299-a-project-file-changes-only-when-saved.md)). The next open of that
  project restores it, unsaved, so a crash loses nothing that wasn't saved. The desktop
  app and the daemon both keep it there.
- **Recent projects:** `recent-collections.json` (version 1) in the data directory, up
  to ten project files, most recent first, which `jstream-core` updates on every open,
  new and save as. The desktop app opens the first at startup if it still loads, and
  its default project otherwise: `Documents\JStream\My project.json`, or
  `collection.json` in the data folder for a portable app
  ([ADR-0163](adr/0163-projects-and-screenshots-in-the-persons-folders.md)).
- **Asset files** named in settings are stored relative to the collection folder or the
  app asset folder when they are under one, so a moved or portable setup still finds them.
  Each stored source, filter and transition preset records its kind's descriptor
  version, migrated on load like the collection
  ([ADR-0025](adr/0025-typed-settings-kind-descriptors.md)). A source, filter or preset
  saved at another version of a kind the engine describes at load is refused.
  A source or filter whose kind the engine doesn't describe (a pack that isn't
  installed or not loaded yet, since the packs load after the collection, or a CLAP
  plugin before the scan that runs after the load) loads with its settings and version
  verbatim and is saved back as it was; the engine bypasses it until its kind appears.
  When an effect pack's kind appears or changes, its sources' and filters' settings
  move through the pack's renames from the version they were saved by (#1353, #1412).
  A source or filter keeps the version its settings were stored by, and that is what a
  save writes: one of a removed kind, or one a downgraded pack can't read, keeps the
  older or newer version until a pack of that version moves it.
  A placement's `opacity` and `blend` are written only when they differ from 1 and
  `normal`, a geometry's `flip_h` and `flip_v` only when true, a disabled filter's `enabled` only when false. Schema version 2 adds a scene's
  `filters` and an item's `effects`, each omitted while empty; the migration from 1
  changes nothing, and refuses a version 1 file that holds either.
- **Installed WASM plugins:** `plugins.json` (version 0) in the plugin folder, by default
  `plugins` in the data directory: each plugin's package path, grant, manifest request
  and disabled reason. `jstream-core` loads it at startup, loading each enabled plugin
  again, and replaces it atomically after every change. A file it can't read is left as
  it is ([ADR-0076](adr/0076-saved-wasm-plugins-and-manifest-requests.md)).
- **UI settings:** `ui-settings.json` (version 1) in the data directory, the values UIs
  keep through `ui_settings.set`, such as the web UI's dock. `jstream-server` reads it
  when it binds and replaces it atomically after every change; the desktop app and the
  daemon name the same file, so both show the same workspace. A file it can't read is
  logged and replaced on the next change
  ([ADR-0084](adr/0084-ui-settings-kept-by-the-server.md)).
- **Warm scenes:** `warm-scenes.json` (version 1) in the data directory, how many scenes
  besides the program the studio keeps warm (`studio.set_warm`, ADR-0117 §7) and, since
  0.117, the limit on their GPU memory in MiB (`gpu_mib`, ADR-0150; 0, or missing in an
  older file, for none). The
  desktop app and the daemon name it (`Engine::with_warm_file`); `jstream-core` reads it
  at startup and replaces it atomically after every change. A file it can't read, or
  one past the most, is logged and read as the default.
- **3D rendering switches:** `rendering.json` (version 1) in the data directory, which
  costly 3D effects the engine draws (`studio.set_rendering`,
  [ADR-0170](adr/0170-generic-reflections-and-3d-rendering-switches.md) decisions 1,
  3 and 4), one boolean each, the probes' face-size cap and the screen-space steps. The desktop app and the daemon name it (`Engine::with_rendering_file`);
  `jstream-core` reads it at startup and replaces it atomically after every change. A
  file it can't read is logged and read as the defaults (every switch on but
  screen-space reflections), a switch it leaves out takes its default, a cap it leaves
  out is the largest face size, steps it leaves out are 16, and a 3D model limit it
  leaves out is the limit fixed before protocol 0.207 (512 MiB, 2 million triangles, 64
  textures, 4096 px), a post-process pass it leaves out is `off` and a temporal history
  it leaves out is 90.
- **Last recording's encoding:** `last-recording.json` (version 1) in the data
  directory, the encoder profile the last recording started with, which a recording
  output with no profile of its own records with
  ([ADR-0262](adr/0262-a-recording-output-records-into-a-folder.md)). The desktop app
  and the daemon name it (`Engine::with_last_recording_file`); `jstream-core` reads it
  at startup and replaces it atomically when a recording starts with another encoding.
  A file it can't read, or one whose encoding it can't open, is logged and read as
  none: the engine's default.
- **Recordings:** a folder recording output with no folder of its own records into
  `JStream` in the person's Videos folder (`Movies` on macOS), which the apps name
  (`Engine::with_recordings_folder`); each start makes a new `JStream_<date>_<time>.mp4`.
  `output.status` reports that folder for a `record` output and the file a running
  recording writes (protocol 0.201), so clients show the real path.
- **App settings:** `jstream.toml` in the platform config directory.
- **Secrets** (stream keys, OAuth tokens) are kept in the OS credential store. On
  Linux, where no Secret Service is reachable, they are kept in a `0600` `secrets` file
  in the config directory instead ([ADR-0071](adr/0071-linux-secret-store.md)).
- **Control token:** a random token in a user-only file in the config directory
  (Windows ACL restricted to the user). It is rotated on demand.
- **Logs and crash dumps:** rotating logs and local minidumps in the data directory
  ([R-SEC-004](RULES.md#R-SEC-004)). On Windows the apps write
  `crash-<pid>-<n>.dmp` from an unhandled-exception filter: thread stacks and the
  module list, not the process heap
  ([ADR-0258](adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md)), in a
  user-only file like a crash report
  ([ADR-0261](adr/0261-a-native-crash-dump-is-user-only-on-windows.md)).

<a id="packaging"></a>
## Packaging
<!-- @section
covers = ["xtask/src/dist.rs", "xtask/src/dist_linux.rs", "xtask/src/appimage.rs", "xtask/src/browser_linux.rs", ".cargo/config.toml"]
depends_on = ["docs/adr/0066-portable-windows-distribution-v2.md", "docs/adr/0095-browser-helper-on-linux.md", "docs/adr/0141-desktop-app-on-linux.md", "docs/adr/0157-browser-sources-on-macos.md"]
-->

Windows ships as a **portable zip**: unzip and run `jstream.exe`, with no installer and no
admin ([ADR-0066](adr/0066-portable-windows-distribution-v2.md)). The folder also holds
`jstream-daemon.exe`, `jstream-cli.exe`, the `jstream-vcam-windows` DLL, and, in its own
`browser` folder, the CEF runtime for browser sources
([ADR-0021](adr/0021-browser-source.md)) with the sandboxed browser helper: CEF's
`bootstrap.exe` renamed `jstream-browser-helper.exe` and `jstream-browser-helper.dll`,
signed with the same certificate if releases are signed
([ADR-0048](adr/0048-sandboxed-browser-helper.md)). The hosts look for the helper there
(`CefConfig::beside_exe`). It also holds `jstream-plugin-host.exe`, the out-of-process
CLAP plugin host ([ADR-0035](adr/0035-clap-plugins-out-of-process.md)), which the engine
starts from beside its own exe. Beside the exes are Microsoft's DirectX Shader Compiler DLLs,
`dxcompiler.dll` and `dxil.dll`, which wgpu's DX12 backend loads to compile shaders faster
than FXC when an output starts; without them it uses FXC
([ADR-0175](adr/0175-ship-the-directx-shader-compiler.md)).
Release builds link the C runtime statically and need only OS components (WebView2, Media
Foundation, Direct3D 12) beyond what the zip holds.

- **State:** in `%APPDATA%\JStream`, or in a `data` folder beside the exe when a
  `portable` marker file is present. Every host finds it through `jstream-platform`'s
  `paths` module. The desktop app's default project is the exception: it is in
  `Documents\JStream`, unless the app is portable
  ([ADR-0163](adr/0163-projects-and-screenshots-in-the-persons-folders.md)).
- **Building the zip:** `cargo xtask dist`, on Windows with MSVC, CMake and Ninja. It
  builds the web UI for release with trunk (or takes a built one with `--ui-dir`), builds
  `jstream.exe`, `jstream-daemon.exe`, `jstream-cli.exe` and the virtual-camera DLL for
  release with the hosts' `cef` features on, then the browser helper's DLL with its own
  `cef` feature in a second `cargo build`: built together, Cargo would unify
  `jstream-browser`'s `helper` feature into the hosts and link CEF into the engine's
  process. The helper's build downloads the pinned CEF distribution and builds its C++
  wrapper; `dist` finds the distribution's folder from that build's JSON messages
  (`cef-dll-sys`'s link path that holds `bootstrap.exe`). It fails if any of the
  binaries imports a Visual C++ runtime DLL (`vcruntime`, `msvcp`), or if a host imports
  `libcef.dll`. The Universal CRT (`api-ms-win-crt-*`) is allowed: it is part of Windows
  10 and 11, and `jstream.exe` imports it even with `crt-static` (from a prebuilt static
  library built with `/MD`, most likely WebView2's loader). It zips them in one folder,
  `jstream-<git describe>-windows-x64` (or `--revision`), with the UI in `ui` (where
  `jstream.exe` looks), the licenses and a `README.txt`, into `target/dist`. The
  `browser` folder holds CEF's runtime files (all of its distribution's top-level files
  but import libraries, `archive.json`, `CMakeLists.txt` and the console bootstrap), its
  `locales`, the renamed bootstrap and DLL, CEF's `CREDITS.html` (its licences, FFmpeg's
  LGPL text among them) and a `CEF-VERSION.txt` naming the CEF and Chromium build, from
  `archive.json`. `--no-browser` builds the zip without browser sources (no CMake or
  Ninja needed). `--dxc-dir` names an unzipped DXC release (v1.8.2502): `dist` checks
  each DLL for the zip's architecture and each of its three licence files against a pinned
  BLAKE3 hash before it builds, copies the DLLs beside the exes (refusing one that imports
  the Visual C++ runtime) and the licences, with a `DXC-VERSION.txt`, into a `dxc` folder,
  and adds a paragraph to `README.txt`. `--no-dxc` builds the zip without DXC, and `dist`
  refuses to run with neither. `.cargo/config.toml` links the C runtime statically for every MSVC
  build. A `RUSTFLAGS` variable replaces the config's flags, so `dist` adds `crt-static`
  back to it. The zip is written by `dist` itself, deflated, with fixed timestamps, so
  the same files make the same zip. The `dist` job in `after-review.yml` builds it with
  the release UI its `dist-ui` job builds and the DXC release it downloads and checks
  against its SHA-256, names it after the commit tested
  (`--revision`), and uploads it as an artifact, as is, on `main` and on a PR once
  review passes ([ADR-0054](adr/0054-platform-ci-after-review.md)). The helper's
  package also has the Linux helper's executable, so `dist` builds the DLL alone
  (`--lib`).
- **The Linux `.deb`:** the desktop app on Linux ships as a Debian package
  ([ADR-0141](adr/0141-desktop-app-on-linux.md) decision 5), built in CI, published with
  each release from beta.1 ([ROADMAP › Beta](../ROADMAP.md#beta)), and unsigned. `cargo xtask dist-linux`, on Linux, builds the web UI for release
  (or takes `--ui-dir`), builds `jstream` (with its `webkitgtk` window and `cef`),
  `jstream-daemon` (with `cef`) and `jstream-cli` for release, and lays them out under
  `/usr/lib/jstream` with the UI in `ui` and the browser helper's folder in `browser`
  beside them (where both look: the exe path resolves the link), `chrome-sandbox` in it
  setuid root, links to
  them in `/usr/bin`, an application-menu entry and the icon as `dev.jstream.desktop`,
  and the licences with a `NOTICE.txt` that says JStream holds no AAC patent licence and
  names Via LA, for its own AAC encoder and symphonia's AAC-LC decoder
  ([ADR-0062](adr/0062-aac-lc-encoder-patent-check.md), [ADR-0160](adr/0160-aac-lc-decoder-patent-check.md)). `dpkg-deb --root-owner-group` packs it as
  `jstream_<version>_<arch>.deb` in `target/dist-linux`: the version is the workspace's (the apps') with
  a pre-release sorting before its release (`0.1.0~alpha.4`) and `+<--revision or git
  describe>`. It depends on the distribution's WebKitGTK 4.1 and GTK 3 and the libraries
  CEF links (NSS, ATK, CUPS, the X extensions, GBM, ALSA; with the `t64` names as
  alternatives), and recommends xdg-desktop-portal, PipeWire and Mesa's Vulkan drivers.
  State stays in `$XDG_DATA_HOME/jstream`. The `dist-linux` job in `after-review.yml`
  builds it with the `dist-ui` job's release UI, names it after the commit tested, lists
  its control fields and files, fails unless `chrome-sandbox` in it is setuid root, and
  uploads it as is.
- **The Linux AppImage:** the same decision's second package, for distributions the
  `.deb` doesn't install on, also built in CI, published with each release from beta.1,
  and unsigned, with the same licences and `NOTICE.txt`. Given `--linuxdeploy` and
  `--appimage-runtime`, `dist-linux` builds `JStream-<the .deb's version>-<arch>.AppImage`
  from the same build: the desktop app alone (it runs the engine; the `.deb` has the
  daemon and the CLI) in the AppDir's `usr/bin` with `ui` and `browser` beside it, and
  [linuxdeploy](https://github.com/linuxdeploy/linuxdeploy) with its
  [GTK plugin](https://github.com/linuxdeploy/linuxdeploy-plugin-gtk) copies in what it
  links (WebKitGTK and GTK among it, the distribution's base libraries left to the host),
  GTK's modules and schemas, and packs it over the
  [type 2 runtime](https://github.com/AppImage/type2-runtime). WebKitGTK starts its web
  and network processes from a path built into its library, so the AppDir has them at
  that path (`usr/lib/<multiarch>/webkit2gtk-4.1`) and a copy of the library with each
  `/usr` in it made `././`, and its `AppRun` starts `jstream` from the AppDir's `usr`,
  where those relative paths lead, as Tauri's AppImages do. The GTK plugin's hook runs
  GTK on X11 (XWayland under Wayland). The image can't hold a setuid file, so it has no
  `chrome-sandbox`, and its browser sources need unprivileged user namespaces
  ([ADR-0095](adr/0095-browser-helper-on-linux.md)); CEF's own libraries come from the
  host. The `dist-linux` job downloads the three tools pinned and checks each one's
  SHA-256, as `ui-e2e` does trunk, extracts the image to check its files and the patched
  library, and uploads it as is.
- **The Linux browser helper:** its hosts find it in a `browser` folder beside them, as
  the `.deb` installs it
  ([ADR-0095](adr/0095-browser-helper-on-linux.md)). `cargo xtask browser-linux`, on
  Linux, builds the helper executable with its `cef` feature (which downloads the pinned
  CEF; there is no wrapper to build), finds the distribution's folder from that build's
  JSON messages (the link path that holds `libcef.so`), and lays out
  `<--out, default target/release>/browser`: CEF's top-level runtime files but
  `archive.json`, `CMakeLists.txt` and static libraries, so `libcef.so`, its resources
  and `chrome-sandbox` among them, its `locales`, the helper and `CEF-VERSION.txt`.
  `chrome-sandbox` is setuid root only where an install makes it so (`dist-linux` lays
  out the same folder from a release build and makes it so in the `.deb`). CI's
  `browser-linux` job builds it, opens a page through it, and keeps it as an artifact.
- **The macOS app's browser sources:** `JStream.app` carries them when
  `scripts/mac/bundle-app.sh` is given the helper and CEF's distribution folder
  ([ADR-0157](adr/0157-browser-sources-on-macos.md)); `scripts/mac/build-browser-helper.sh`
  builds the helper with `cef` (which downloads the pinned CEF and builds its wrapper with
  CMake and Ninja) and prints the folder, found as `browser-linux` finds it (the link
  path that holds the framework). The helper goes in `Contents/MacOS` beside the app,
  CEF's framework and the five helper apps (`JStream Helper.app` and its GPU, renderer,
  plugin and alerts variants, each a copy of the helper) in `Contents/Frameworks`, and
  CEF's `CREDITS.html` and `CEF-VERSION.txt` in `Contents/Resources`. Each is signed ad
  hoc from the inside out before the app. The after-review `macos-app` job and the
  release's `macos` job bundle them and open a page through the bundled helper.
- **Virtual camera:** registering the COM media source is **optional**, an explicit
  step the user chooses; nothing registers it or asks for elevation on its own
  ([ADR-0066](adr/0066-portable-windows-distribution-v2.md)). The step costs **one UAC
  prompt** (`jstream.exe --register-vcam`), because Frame Server ignores per-user
  registration. Inside it, the elevated process creates `%ProgramFiles%\JStream\vcam\`
  with a protected DACL (SYSTEM and Administrators full control, LOCAL SERVICE and Users
  read and execute, nothing inherited), copies the shipped DLL there with the same DACL,
  and points `InprocServer32` at the copy. The DLL in the app's folder, which the user
  can usually write to, is never registered
  ([THREAT-MODEL › Virtual camera](security/threat-model.md#vcam)). The app compares the
  copy with the DLL it ships by content, without elevation, and offers to register again
  when they differ, which is a new opt-in. Unregistering removes the keys and the copy,
  with one prompt. Until the desktop app has those modes, `jstream-daemon
  --register-vcam` and `--unregister-vcam` are them, and the daemon only logs the
  registration's state at startup
  ([jstream-daemon › Usage](../apps/jstream-daemon/README.md#usage)). Spike S2 (Windows
  11 25H2, build 26200) found:
  - **Per user (`HKCU`) doesn't work.** `MFCreateVirtualCamera` succeeds, but
    `IMFVirtualCamera::Start` fails with `0x80070003`, and Frame Server never loads the
    DLL.
  - **Machine-wide (`HKLM`) works.** Frame Server loaded the DLL in its `svchost` (LOCAL
    SERVICE, session 0) and served frames from a non-elevated producer.
  - **What the elevated step wrote:**
    - `HKLM\Software\Classes\CLSID\{…}` with `InprocServer32` set to the DLL's path
      and `ThreadingModel = Both`;
    - read and execute for LOCAL SERVICE on the DLL file. The DLL loaded from inside a
      user profile; whether this grant is strictly needed wasn't isolated.

    The spike also stopped Frame Server first, so a rebuilt DLL would replace the loaded
    one.
  - **Shared-object names:** a non-elevated engine can't create `Global\` objects (access
    denied). So the hand-off uses the engine's session namespace, and the DLL opens it as
    `Session\<id>\…`.
  - **`jstream-vcam-windows` on hardware** (Windows 11, AMD Radeon 780M, with the
    `vcam_smoke` producer): registered with `regsvr32` from a folder outside any user
    profile, the DLL was loaded by Frame Server (session 0, `svchost`, LOCAL SERVICE) and
    served only the producer's frames, with **no** LOCAL SERVICE grant on the file. So the
    grant matters only for a DLL inside a user profile, which is inferred from S2 rather
    than isolated. Frame Server requested about four samples per producer frame, because
    the stream didn't pace `RequestSample`; it now answers at most 30 a second (#193).
