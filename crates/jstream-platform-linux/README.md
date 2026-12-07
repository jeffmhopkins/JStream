# jstream-platform-linux

<a id="purpose"></a>
## Purpose

The Linux implementations of the [`jstream-platform`](../jstream-platform/README.md#purpose)
traits: capture through the ScreenCast portal and PipeWire, V4L2 webcams, PipeWire and ALSA
audio, VA-API and OpenH264 codecs, media files, the Secret Service, the v4l2loopback
virtual camera and global hotkeys. Layer 2, and one of the crates allowed `unsafe`
([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)): every system call is wrapped here
behind safe APIs. It never links a system library, never runs anything as root, and never
ships, builds or loads an OpenH264 it didn't download and verify itself. Why Linux works
this way is in [DECISIONS](../../docs/DECISIONS.md) (Linux, Cisco's OpenH264, JStream's
own AAC-LC encoder, Linux media files).

How each backend behaves (formats, timing, threads, error mapping) is in its module's
rustdoc: `cargo doc -p jstream-platform-linux --document-private-items --open`.

<a id="map"></a>
## Map

| Type | Trait | Module | What it is |
|---|---|---|---|
| `MonotonicClock` | `MediaClock` | `clock.rs` | `CLOCK_MONOTONIC` in 100 ns ticks |
| `Session` | | `session.rs` | Wayland, X11 or headless, the desktop, and its support tier |
| `PortalCapture` | `Capture` | `portal/`, `pipewire/stream.rs` | display and window capture through the ScreenCast portal and a PipeWire stream, restore tokens kept per source |
| (D-Bus client) | | `dbus.rs`, `dbus/` | the crate's own minimal D-Bus client |
| `LinuxGpu` | `GpuInterop` | `gpu.rs`, `gpu/` | the engine's wgpu device on Vulkan, DMA-BUF import of frames, NV12 encode targets exported for VA-API |
| `PipeWireAudio` | `AudioIo` | `pipewire.rs`, `pipewire/` | devices, input, output and loopback on PipeWire |
| `AlsaAudio` | `AudioIo` | `alsa.rs`, `alsa/` | the fallback without a PipeWire daemon; no loopback |
| `V4l2Devices` | `VideoDevices` | `v4l2.rs`, `v4l2/`, `pairing.rs` | webcams and capture cards, paired with their microphones, and their controls |
| `LoopbackVcam` | `VcamSink` | `vcam.rs`, `v4l2/loopback.rs` | the virtual camera on a v4l2loopback device the user has loaded |
| `VaapiCodecs` | `Codecs` | `codec.rs`, `vaapi.rs`, `vaapi/` | VA-API H.264, HEVC and AV1 encoders; `vaapi/` also holds the video decoders media files use |
| `OpenH264Store`, `OpenH264Encoder`, `OpenH264Decoder` | `VideoEncoder`, `VideoDecoder` | `openh264.rs`, `openh264/` | Cisco's OpenH264, downloaded on request: the software H.264 encoder and the decoder of the engine's own streams |
| `RustAacEncoder` | `AudioEncoder` | `aac.rs` | [`jstream-aac`](../jstream-aac/README.md#purpose), behind the `aac-encoder` feature |
| `LinuxMediaDecoders` | `MediaDecoders` | `media.rs`, `media/` | the crate's own demuxers, symphonia and `rusty-opus` for audio, VA-API for video |
| `confine_media_host`, `take_reply_channel` | | `sandbox.rs`, `sandbox/` | the media-file host's Landlock ruleset and seccomp filter, and its replies moved off standard output |
| `LinuxSecrets` | `StreamKeyStore`, `OAuthTokenStore` | `secrets.rs`, `secrets/` | the Secret Service, else a `0600` file |
| `LinuxProcessCpu`, `LinuxThreadCpu` | `ProcessCpu`, `ThreadCpu` | `process.rs` | the process's and each thread's CPU time |
| `GlobalHotkeys` | | `hotkeys.rs` | X11 key and wheel grabs while another app has the focus |
| `PortalHotkeys` | | `portal/global_shortcuts.rs` | Wayland's hotkeys through the GlobalShortcuts portal |
| `portal_pick_path` | | `portal/file_chooser.rs` | the desktop app's Browse dialogs through the FileChooser portal |
| `LinuxBackends` | | `backends.rs` | the backend set, with the audio backend chosen once |
| | | `dl.rs`, `spa.rs`, `spa/` | run-time library loading, and PipeWire's SPA pods |

<a id="invariants"></a>
## Invariants

- **System libraries are loaded at run time.** libpipewire, libva, libasound and libxcb are
  opened with `dlopen` when a backend first needs them, and only the functions the crate
  calls are declared, each with its C signature in a `SAFETY` comment. Nothing is linked,
  so the crate builds and tests anywhere without their headers. This departs from
  [R-UNSAFE-004](../../docs/RULES.md#R-UNSAFE-004)'s preference for the `pipewire` crate,
  which needs libpipewire's headers and libclang wherever the workspace builds. A missing
  or too-old library is `PlatformError::MissingComponent`, naming the package.
- Every OS resource is held by an RAII type ([R-UNSAFE-003](../../docs/RULES.md#R-UNSAFE-003)).
- FFI layouts match the C headers: the `abi` and `ffi` tests check sizes and offsets.
- The stored OpenH264 file's SHA-256 is checked again before each `dlopen`; a copy from
  anywhere else is never loaded (`openh264` tests).
- A secret never goes to the fallback file while a Secret Service answers
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)); the file is refused if anyone else could
  read it (`secrets` tests). Keyring only, no secret is ever written to it.
- D-Bus replies and portal answers are untrusted input; a dialog answer is taken only from
  the portal's own bus connection.
- The media-file host can read only its file and system folders, write only to the render
  nodes, and open no socket or program (`sandbox` tests run a confined process).

<a id="testing"></a>
## Testing

`cargo test -p jstream-platform-linux`. Everything that doesn't call Linux (D-Bus messages,
the portal handshake, SPA pods, VA-API and V4L2 layouts, parameter sets, demuxers and
header parsers, audio graph planning, the secret store's formats) is tested on every
platform. The Linux tests pass with or without the system libraries and need no GPU,
session or daemon; GPU tests use a software Vulkan adapter where there is no GPU.

Three kinds are opt-in:
- `--features hw-tests -- --ignored`: tests against a real desktop, GPU, PipeWire daemon,
  Secret Service, sound card or webcam. DMA-BUF import and export are covered only here.
  The virtual camera's test needs v4l2loopback loaded and FFmpeg; CI's `vcam-linux` job
  loads the module and runs `-- --ignored v4l2::loopback::`.
- `--features openh264-download -- --ignored downloads_the_pinned`: downloads from Cisco,
  which is how the pin is recorded, and round-trips a stream through the encoder and
  decoder. CI's `e2e-stream` job runs it.
- The media-file tests that need a movie play the file `JSTREAM_TEST_MEDIA` names.

<a id="pitfalls"></a>
## Pitfalls

- Received video (a phone's camera) may decode only through VA-API, never OpenH264, so
  `received_video_decoder` is `Unsupported` until that path exists.
- The portal's embedded cursor mode draws the pointer into the frames with no position; ask
  for metadata mode when the pointer's position matters.
- X11 grabs don't exist on Wayland; there the host uses `PortalHotkeys`, which can't bind
  wheel chords.
