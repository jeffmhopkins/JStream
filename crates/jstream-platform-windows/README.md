# jstream-platform-windows

<a id="purpose"></a>
## Purpose

The Windows implementations of the [`jstream-platform`](../jstream-platform/README.md#purpose)
traits: WGC and Spout capture, WASAPI audio, Media Foundation webcams, codecs and media
files, direct NVENC and AMF encoders, D3D11 and D3D12 GPU interop, the Credential Manager,
the virtual camera's engine side and its registration, and the CLAP plugin hosts. Layer 2,
and one of the crates allowed `unsafe` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)):
every OS call is wrapped here behind safe APIs. It never resamples audio, never registers
the virtual camera without the host's explicit opt-in step, and never points that
registration at a user-writable DLL. Why Windows works this way is in
[DECISIONS](../../docs/DECISIONS.md) (Windows, the portable zip, the virtual camera, media
codecs).

How each backend behaves (formats, timing, threads, teardown, error mapping) is in its
module's rustdoc under **Behaviour**, and `lib.rs` lists every test and the open questions:
`cargo doc -p jstream-platform-windows --target x86_64-pc-windows-msvc --document-private-items --open`.

<a id="map"></a>
## Map

| Type | Trait | Module | What it is |
|---|---|---|---|
| `QpcClock` | `MediaClock` | `clock.rs` | QueryPerformanceCounter in 100 ns ticks, WASAPI's time line |
| `WindowsProcessCpu`, `WindowsThreadCpu`, `WindowsThreadPriority` | `ProcessCpu`, `ThreadCpu`, `ThreadPriority` | `process.rs` | CPU time, each thread's by name, and MMCSS for the real-time threads |
| `WindowsProcessGpu` | `ProcessGpu` | `process_gpu.rs` | the process's busiest GPU engine, from the `GPU Engine` performance counters |
| `WasapiAudio` | `AudioIo` | `audio/` | endpoints, input, output, loopback and process loopback; event-driven shared mode |
| `WgcCapture` | `Capture` | `capture/` | Windows.Graphics.Capture of displays and windows (CPU or GPU path), and Spout2 senders (`capture/spout/`) |
| `MfCodecs` | `Codecs` | `codec/` | Media Foundation AAC, H.264, HEVC and AV1 encoders with the first-frame software fallback, the H.264 decoder, and the direct NVENC and AMF encoders on the GPU path (`codec/direct/`) |
| `MfVideoDevices`, `MfMjpegDecoder` | `VideoDevices`, `CaptureDecoder` | `video_device/` | webcams and capture cards, paired with their microphones, their camera controls, and MJPEG decoding |
| `MfMediaDecoders` | `MediaDecoders` | `decode/` | local media files through the Source Reader, by path or through an open file |
| `AppContainerHosts`, `InheritedFileDecoders`, `confine_media_host`, `take_reply_channel` | `HostLauncher`, `MediaDecoders` | `sandbox.rs`, `sandbox/` | the media-file host's sandbox: started in an app container with no capabilities and no child processes, reading the file the engine opened for it, in a job; and its replies moved off standard output |
| `WindowsGpu` | `GpuInterop` | `gpu/` | the DX12 wgpu device on the media adapter, a D3D11 device beside it, shared NV12 encode targets and fences |
| (GPU and CPU priority) | | `gpu_priority.rs` | the process's GPU scheduling and CPU priority classes, lowered by `JSTREAM_GPU_PRIORITY` and `JSTREAM_CPU_PRIORITY` |
| `WindowsVcam` | `VcamSink` | `vcam/` | the virtual camera's engine side, publishing to [`jstream-vcam-windows`](../jstream-vcam-windows/README.md#purpose) |
| `register_vcam`, `unregister_vcam`, `vcam_registration` | | `vcam_register.rs` | the camera's opt-in registration from an administrators-only copy |
| `WindowsCredentials` | `StreamKeyStore`, `OAuthTokenStore` | `credential.rs` | Windows Credential Manager |
| `create_private_file`, `check_private_file` | | `private_file.rs`, `security.rs` | files only the user can read, for a host's secrets |
| `install_native_dump` | | `dump.rs` | a local, user-only minidump for a native crash |
| `check_media_foundation` | | `n_edition.rs` | whether Media Foundation is present, and the advice for N editions |
| `PluginBlock`, `ProAudioThread`, `WindowsPluginHosts` | `PluginHosts` | `plugin_block.rs`, `plugin_hosts.rs` | CLAP filters hosted out of process: the shared block, the audio thread and the host processes |
| `GlobalHotkeys` | | `hotkeys.rs` | the desktop app's hotkeys while another app has the focus |
| `pick_path` | | `dialog.rs` | the desktop app's Browse dialogs |
| `user_folder` | | `folders.rs` | the known Documents, Downloads and Videos folders |
| | | `com.rs` | small RAII wrappers over Win32 and COM, and Windows errors as `PlatformError` |

<a id="invariants"></a>
## Invariants

- Microsoft's `windows` crate for every OS call ([R-UNSAFE-004](../../docs/RULES.md#R-UNSAFE-004)),
  except NVENC and AMF, which have no maintained binding: their few entries are declared
  by hand from the vendors' MIT-licensed headers, with layouts asserted at compile time.
- COM objects, events, wave formats and credentials are held by RAII types
  ([R-UNSAFE-003](../../docs/RULES.md#R-UNSAFE-003)).
- A direct vendor encoder is tried by default only once its hardware run has passed
  (`Vendor::proven`); `JSTREAM_DIRECT_ENCODERS=on` or `off` overrides it.
- Raw D3D objects are released before the wgpu device clone that keeps `d3d12.dll` loaded.
- The virtual camera's shared objects carry the contract's DACL (`sddl_objects`), and its
  registered DLL is the administrators-only copy, never one in the portable folder
  ([SECURITY-MODEL › Virtual camera](../../docs/SECURITY-MODEL.md#vcam)).
- Secrets stay in Credential Manager, and private files and crash dumps are user-only
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- A media-file host parses its file only inside its app container
  ([SECURITY-MODEL › Files](../../docs/SECURITY-MODEL.md#files)).

<a id="testing"></a>
## Testing

The helpers that don't call Windows (format choice, target IDs, encoder configuration, the
first-frame fallback, the direct encoders' vendor choice and FFI layouts, the decoder's
cropping, the GPU capture ring, credential names and limits, the media-file conversions,
the dialog filter, the priority classes) run on every platform with
`cargo test -p jstream-platform-windows`. The clock, the credential round trip, the minidump,
the Media Foundation probe and the media-file host's sandbox (a host in the app container
trying the data folder, another file, a saved stream key, loopback and a program) run in
CI's Windows job.

Tests against real devices, the OS encoders, the GPU and a display are behind the
`hw-tests` feature and `#[ignore]`d ([R-TEST-004](../../docs/RULES.md#R-TEST-004)). Run them
on a Windows machine with a microphone, speakers, a display, a webcam and a DX12 GPU with
hardware H.264, HEVC and AV1 encoders:
`cargo test -p jstream-platform-windows --features hw-tests -- --ignored`.
- Move the mouse while the GPU capture tests run; they need screen activity.
- The virtual-camera test needs the `jstream-vcam-windows` DLL registered
  ([its hardware check](../jstream-vcam-windows/README.md#hardware-check)).
- The media-file tests play the file `JSTREAM_TEST_MEDIA` names; the unplug test runs only
  when `JSTREAM_UNPLUG_TEST` is set.
- The `keeps_up_with_1080p30` tests feed the hardware H.264 encoder a live 1080p30 stream
  for ten seconds; run them and the `_directly` variant with `--nocapture` to compare
  the MFT and the vendor's encoder.
- HEVC and AV1 run only on a GPU that encodes them (NVIDIA RTX 40, AMD RX 7000, Intel Arc
  or newer for AV1).

<a id="pitfalls"></a>
## Pitfalls

- A binary that links Media Foundation must delay-load its DLLs, or Windows refuses to
  start it on an N edition before `check_media_foundation` can explain why.
- AMD's encoder MFTs don't report an adapter LUID, so a context may find no hardware
  encoder on such a machine and encode CPU frames.
- AMF's AV1 encoder pads a height that isn't a multiple of 16 with black lines (1080 as
  1082). The session opens at the next multiple of 16 instead, its extra rows repeating
  the picture's edge (`coded_rows`), and each frame header gets the picture's size as its
  render size (`amf/render_size.rs`). Players that ignore both, such as Edge, show the
  extra rows, which look like the edge.
- Microsoft's H.264 decoder holds about 38 frames unless opened in low-latency mode, as
  `received_video_decoder` does.
