# jstream-platform-macos

<a id="purpose"></a>
## Purpose

The macOS implementations of the [`jstream-platform`](../jstream-platform/README.md#purpose)
traits: ScreenCaptureKit capture, Core Audio devices and process taps, AVFoundation webcams
and media files, VideoToolbox and AudioToolbox codecs, GPU interop on Metal, the Keychain,
and the desktop app's hotkeys and file panels. Layer 2, and one of the crates allowed
`unsafe` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)): every system call is wrapped
here behind safe APIs. It never asks for a permission more than once and never syncs a
secret to iCloud. Which Macs are supported is in [DECISIONS](../../docs/DECISIONS.md)
(macOS).

How each backend behaves (formats, timing, permissions, threads, error mapping) is in its
module's rustdoc:
`cargo doc -p jstream-platform-macos --target aarch64-apple-darwin --document-private-items --open`.

<a id="map"></a>
## Map

| Type | Trait | Module | What it is |
|---|---|---|---|
| `MachClock` | `MediaClock` | `clock.rs` | `mach_absolute_time` in 100 ns ticks |
| `MacosVersion`, `support_tier` | | `version.rs` | the running release and its support tier |
| `MacosProcessCpu`, `MacosThreadCpu` | `ProcessCpu`, `ThreadCpu` | `process.rs` | the process's and each thread's CPU time |
| `VideoToolboxCodecs` | `Codecs` | `codec.rs`, `videotoolbox.rs`, `annexb.rs` | VideoToolbox H.264 and HEVC encoders on CPU frames or `MetalGpu` encode targets, Annex B out |
| (AAC encoder), `AacFramer` | `AudioEncoder` | `audiotoolbox.rs`, `aac.rs` | AudioToolbox AAC-LC, framed and timed as on the other platforms |
| (H.264 and HEVC decoder) | `VideoDecoder` | `vtdecoder.rs`, `decode.rs` | VideoToolbox decoding on CPU frames, also for received video |
| `AvMediaDecoders` | `MediaDecoders` | `avreader.rs`, `media_file.rs` | local media files through AVFoundation's asset reader (MP4, MOV, M4V) |
| `ScreenCaptureKitCapture` | `Capture` | `capture.rs`, `capture/` | display and window capture, CPU frames or zero-copy IOSurface frames on `MetalGpu` |
| `CoreAudioIo` | `AudioIo` | `audio.rs`, `audio/` | devices, input, output, and desktop and application audio through process taps |
| `AvFoundationVideoDevices` | `VideoDevices` | `video_device.rs`, `video_device/` | cameras, NV12 CPU frames or BGRA IOSurface frames on `MetalGpu`; no camera controls |
| `MetalGpu` | `GpuInterop` | `gpu.rs`, `gpu/` | the engine's wgpu device on Metal; NV12 IOSurface encode targets as planar `GpuFrame`s |
| `NoGpuInterop` | `GpuInterop` | `unbuilt.rs` | a stand-in with no device, for hosts that want the CPU frame paths |
| `confine_media_host`, `take_reply_channel` | | `sandbox.rs`, `sandbox/` | the media-file host's Seatbelt profile: no network, programs, apps, Apple Events, clipboard, writes outside its temporary folders, home folder, other volumes or Keychain; and its replies moved off standard output |
| `MacosKeychain` | `StreamKeyStore`, `OAuthTokenStore` | `keychain.rs` | generic-password items in the login keychain |
| `GlobalHotkeys` | | `hotkeys.rs` | Carbon hotkeys for keys, and a Quartz event tap for wheel chords |
| `pick_path`, `Pick` | | `dialog.rs` | AppKit's open and save panels, app-modal on the main thread |
| | | `fourcc.rs`, `pixel_buffer.rs` | four-character codes and `OSStatus` errors; reading a frame's pixel buffer on the CPU |

<a id="invariants"></a>
## Invariants

- **Bindings are maintained crates** ([R-UNSAFE-004](../../docs/RULES.md#R-UNSAFE-004)):
  Apple's frameworks through the objc2 framework crates, at the versions wgpu's Metal
  backend and Tauri already use, with `objc2`, `block2` and `dispatch2`, and Mach calls
  through `mach2`. Carbon's Event Manager and libSystem's sandbox calls have no such crate,
  so `hotkeys.rs` and `sandbox.rs` declare their few functions themselves.
- Every CoreFoundation and Objective-C object is held by an owning wrapper
  ([R-UNSAFE-003](../../docs/RULES.md#R-UNSAFE-003)).
- A GPU frame keeps its pixel buffer until the context's `MTLSharedEvent` passes the
  value signalled after the submits that read it.
- Keychain items are never synchronizable and no error names a secret
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- Everything that calls macOS is under `cfg(target_os = "macos")`.

<a id="testing"></a>
## Testing

From any host, `cargo clippy -p jstream-platform-macos --target aarch64-apple-darwin`
type-checks the crate; linking and the macOS tests need a Mac. Everything that doesn't call
macOS (capture targets and frame layouts, permission steps, keychain item names, error
mapping, the hotkeys' key table and wheel counting, the panels' path checks, which pixel
format each webcam path delivers) is tested on every platform with
`cargo test -p jstream-platform-macos`.

The macOS tests that need no permission run in CI's `macos` job, the Metal interop's among
them (an IOSurface frame read back through the engine's device, on the runner's
paravirtual GPU). The `hw-tests` feature holds the tests that need the Screen Recording,
Camera, Microphone or system audio recording permission, speakers or the hardware
encoders, run by hand on a Mac with `--features hw-tests -- --ignored`. The media-file
tests that need a video play the file `JSTREAM_TEST_MEDIA` names.

<a id="pitfalls"></a>
## Pitfalls

- wgpu's Metal backend has no NV12 texture format, so an encode target is two textures
  (`R8Unorm`, `Rg8Unorm`) over one IOSurface. Code that takes a `GpuFrame` checks
  `GpuFrame::planes` first.
- The system audio recording prompt blocks a tap's start until answered; never open a tap
  on a thread that must not wait.
- Wheel chords need the Accessibility permission; without it they work only while
  JStream has the focus (`wheel_needs_accessibility` tells the app).
