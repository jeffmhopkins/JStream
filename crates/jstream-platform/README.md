# jstream-platform

<a id="purpose"></a>
## Purpose

The seam between the engine and the operating system. This crate defines the backend
traits (capture, video devices, audio, codecs, media files, GPU interop, the virtual
camera, the media clock, secret stores and CLAP plugin hosts); the platform crates
implement them, and the engine holds the backends as injected trait objects, so no engine
crate names a platform API. It is the single owner of the encoder and decoder traits. It
must never call an OS API, use `unsafe`, or depend on anything above layer 0 except
`wgpu`, whose types the GPU-frame traits are written in.

The conventions every backend follows (one clock in 100 ns ticks, no resampling, no
blocking on a real-time thread) and the design of frames that stay on the GPU are in the
crate docs: `cargo doc -p jstream-platform --open`.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `clock.rs` | `MediaClock`, the one monotonic media clock |
| `process.rs` | `ProcessCpu`, `ProcessGpu`, `ThreadCpu` and `ThreadPriority`, for load stats, the profile and real-time thread classes |
| `surface.rs` | `VideoSurface`, the frame that crosses the seam: `Cpu` or `Gpu` |
| `gpu.rs` | `GpuInterop`, `GpuContext`, `GpuFrame`, `FrameSync`, `SubmitLock`, `memory_hints` |
| `capture.rs`, `cursor.rs` | `Capture` and `CaptureStream` (displays, windows, Spout senders), the pointer beside or in the frames, `draw_cursor` |
| `video_device.rs` | `VideoDevices` (webcams and capture cards), their formats and camera controls, `CaptureDecoder` for MJPEG |
| `audio.rs` | `AudioIo`: devices, processes, input, output and loopback streams and their real-time handlers |
| `codec.rs` | `Codecs`: video and audio encoders, video decoders, codec downloads (OpenH264 on Linux) |
| `media_file.rs` | `MediaDecoders`: a local file demuxed and decoded by the platform |
| `media_host/` | `IsolatedMediaDecoders`: a platform's `MediaDecoders` run in a host process per file, started by a `HostLauncher` (`StdLauncher`, or a platform's sandboxed one), and the host's side (`serve`, `run_host_confined` with the platform crate's `confine_media_host` and `take_reply_channel`) |
| `vcam.rs` | `VcamSink`, the virtual camera's engine side |
| `keys.rs` | `StreamKeyStore`, `OAuthTokenStore` and `Secret` |
| `plugin_host.rs` | `PluginHosts`: CLAP plugins scanned and hosted out of process |
| `paths.rs` | `data_dir` (portable or per-user) and the person's folders, with the file names both hosts share |
| `backends.rs` | `Backends`, the plain struct a platform crate hands the engine |
| `mailbox.rs`, `nv12.rs`, `yuv.rs` | safe helpers the platform crates share: the latest-frame mailbox, RGB to NV12, raw-frame copies and YUY2 to NV12 |
| `id.rs`, `error.rs` | `DeviceId` and `PlatformError` |
| `fake.rs` | deterministic in-memory backends (feature `fake`) |

<a id="invariants"></a>
## Invariants

- No `unsafe`: `#![forbid(unsafe_code)]` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)).
  wgpu-hal imports live in the platform crates.
- Every trait object is `Send` or `Send + Sync` as documented on the trait; the
  `traits_are_dyn_compatible_with_their_thread_bounds` test holds it.
- Audio handlers and capture mailboxes never allocate, lock or block on the real-time
  side ([R-RT-001](../../docs/RULES.md#R-RT-001), [R-RT-002](../../docs/RULES.md#R-RT-002));
  a full encoder answers `PlatformError::Busy` instead of waiting
  ([R-RT-004](../../docs/RULES.md#R-RT-004)).
- No error, `Debug` or `Display` output contains a stream key or token; `Secret` prints
  as `Secret("***")` and is zeroed on drop ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- A default trait method keeps every existing backend compiling when a capability is
  added: it answers `Unsupported`, `None` or the CPU path.

<a id="testing"></a>
## Testing

`cargo test -p jstream-platform --features fake`. Nothing needs hardware. The crate's
tests drive every trait through trait objects only, using the fakes, and check the
thread bounds; the helpers (`nv12`, `yuv`, `mailbox`, `cursor`, `paths`) have their own
unit tests.

The fakes in `fake.rs` are for engine and scenario tests in other crates
([R-TEST-004](../../docs/RULES.md#R-TEST-004)): time moves only when `FakeClock` is
advanced, and every fake records what it was asked and can be made to fail. Their
rustdoc lists what each simulates. `FakeGpuInterop` has no device, as on CI, so the fakes
exercise the CPU frame paths only.

<a id="pitfalls"></a>
## Pitfalls

- A staged `FrameSync` wait and signal attach to the queue's *next* submit, whoever makes
  it. Hold the context's `SubmitLock` from the first `stage` through your submit, and
  around any other submit on that queue.
- `wgpu::Device` equality can't tell two wgpu instances' devices apart. Compare
  `GpuContext::key` instead.
- A raw driver object that outlives the `wgpu::Device` can crash at exit when the driver
  unloads first: hold a device clone beside it, dropped after it.
