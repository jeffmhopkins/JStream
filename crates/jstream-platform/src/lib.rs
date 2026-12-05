//! Platform backend traits: the seam between the engine and the OS. Platform crates
//! (`jstream-platform-windows`, `-macos` and `-linux`) implement them, and the engine holds
//! the backends as injected trait objects, so engine code never names a platform API.
//! Layer 1: depends only on `jstream-media`, `jstream-plugin-proto` (the CLAP plugin hosts'
//! contract), `thiserror`, `wgpu` (for the GPU-frame types) and `crossbeam-utils` (for the
//! mailbox). The [`paths`] module finds the data folder every host keeps its state in.
//! Three safe, platform-independent helpers are shared by the platform
//! crates: [`mailbox`], the capture callbacks' latest-frame slot, [`nv12`], the CPU
//! RGB-to-NV12 converter, and [`yuv`], the capture devices' raw-frame copies and YUY2
//! conversion. [`draw_cursor`] draws a pointer that a capture sent beside its
//! frames into a CPU frame.
//!
//! # Conventions every backend follows
//!
//! - **One clock.** Every timestamp a backend hands over (capture frames, audio packets,
//!   decoded frames) is on the [`MediaClock`], in 100 ns ticks on every platform, so the
//!   engine compares timestamps without per-platform conversion.
//! - **Never resample.** Audio arrives in the device's own rate and format; adaptive
//!   resampling is the engine's job.
//! - **Downmix what `jstream-media` can't name.** Its channel layouts are mono, stereo and
//!   5.1. A device with another layout is downmixed to stereo by the backend (WASAPI does
//!   it on Windows); a new layout is added only when a real device needs one.
//! - **Never block a real-time thread.** Capture fills a single-slot mailbox and drops a
//!   frame it can't place; a full encoder returns [`PlatformError::Busy`]; audio handlers
//!   run on the backend's real-time thread and must not allocate, lock, block or log.
//! - **Secrets stay opaque.** Stream keys and tokens cross the seam only as [`Secret`],
//!   and no error carries one.
//!
//! # GPU frames
//!
//! Capture, render and encode share one GPU device, so a frame goes from capture through
//! the compositor to an encoder with no CPU copy. [`GpuInterop::open_device`] opens that
//! device on the platform's **media adapter**: on Windows the adapter driving the captured
//! display, with NV12 textures (on a hybrid-GPU machine where that can't be shared, the
//! platform says so); on Linux a hardware Vulkan adapter, DMA-BUF importers first, then
//! integrated before discrete; on macOS the high-performance Metal device. The engine
//! opens it once and lends clones of the [`GpuContext`] to every compositor and to the
//! browser engine. When it fails (no interop, no adapter with NV12, or a test run), the
//! engine opens a device of its own, a software adapter on CI, and every path exchanges
//! [`VideoSurface::Cpu`] frames instead. The fakes stay CPU-only.
//!
//! **Why `wgpu` types are here.** Importing a platform texture into wgpu and staging fences
//! around a submit call wgpu-hal's `unsafe` functions, and only platform crates may use
//! `unsafe` (R-UNSAFE-001). So this crate defines the traits and [`GpuFrame`] with `wgpu`
//! types, the platform crates implement them with wgpu-hal, and `jstream-render` only calls
//! the safe methods. `wgpu` is pinned once, in the workspace manifest, and re-exported as
//! [`wgpu`].
//!
//! **Synchronisation.** Render calls [`FrameSync::stage`] for each frame its next submit
//! reads (a capture frame) or writes (an encode target), and holds the context's
//! [`SubmitLock`] from the first stage through that submit, because other threads (the
//! browser source's paint copies, Linux's portal capture copies) submit on the same queue.
//! An encoder waits on its own API for the value the last write signalled, signals a
//! release value the next write waits for, and drops the frame once its read is queued: a
//! producer writes a target again only when it holds the frame's only clone. Encoders
//! recognise their own holds through [`FrameSync::platform`]; a frame from another platform
//! or another [`GpuContext`] is [`PlatformError::Unsupported`]. The virtual camera takes
//! CPU frames only.
//!
//! **Driver lifetime.** [`VideoSurface`] is `Clone`, so a frame can outlive the context in
//! an encoder queue. Every platform object that holds a raw driver interface (a hold, a
//! capture ring slot, an encode target) also holds a `wgpu::Device` clone, dropped after its
//! raw fields, so the driver can't be unloaded before them. Inside a [`GpuFrame`] the hold
//! drops before the texture, and a [`GpuContext`] drops the platform's state first.
//!
//! **Capture rings.** A platform's GPU capture writes into a small ring of shared textures.
//! A slot comes free once the fence passes the value render's signal released it with, or,
//! if it was never staged (render skipped the frame), as soon as every hold on it drops.
//! When every slot is held, the new frame is dropped and counted in [`CaptureStats`].
//!
//! **Encoder adapter matching.** Windows enumerates a context's encoders by the adapter's
//! LUID. AMD's encoder MFTs don't report one, so such a machine may find none and encode
//! CPU frames. Matching by [`AdapterId::vendor`] when the LUID is missing is not built.

#![forbid(unsafe_code)]

mod audio;
mod backends;
mod capture;
mod clock;
mod codec;
mod cursor;
mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod gpu;
mod id;
mod keys;
pub mod mailbox;
mod media_file;
pub mod media_host;
pub mod nv12;
pub mod paths;
pub mod plugin_host;
mod process;
mod surface;
#[cfg(test)]
mod tests;
mod vcam;
mod video_device;
pub mod yuv;

pub use audio::{
    AudioDeviceInfo, AudioDirection, AudioInputHandler, AudioInputTarget, AudioIo,
    AudioOutputHandler, AudioOutputTarget, AudioPacket, AudioPacketFlags, AudioProcess,
    AudioRenderBuffer, AudioStream,
};
pub use backends::Backends;
pub use capture::{
    Capture, CaptureOptions, CaptureStats, CaptureStream, CaptureTarget, CaptureTargetInfo,
};
pub use clock::MediaClock;
pub use codec::{
    AudioEncoder, AudioEncoderConfig, CodecDownload, CodecInfo, CodecRole, Codecs,
    HardwarePreference, RateControl, VideoDecoder, VideoDecoderConfig, VideoEncoder,
    VideoEncoderConfig,
};
pub use cursor::{CaptureCursor, CursorCapture, CursorImage, PointerPosition, draw_cursor};
pub use error::PlatformError;
pub use gpu::{
    AdapterId, ContextKey, FrameSync, GpuContext, GpuFrame, GpuInterop, SubmitLock, memory_hints,
};
pub use id::DeviceId;
pub use keys::{OAuthTokenStore, Secret, StreamKeyStore};
pub use media_file::{
    MediaAudioInfo, MediaDecoder, MediaDecoderConfig, MediaDecoders, MediaInfo, MediaVideoInfo,
};
pub use plugin_host::{HostBlock, HostRequest, PluginHost, PluginHosts};
pub use process::{
    ProcessCpu, ProcessGpu, RaisedThread, ThreadCpu, ThreadPriority, ThreadRole, ThreadTime,
};
pub use surface::VideoSurface;
pub use vcam::{VcamFormat, VcamSink};
pub use video_device::{
    CameraControlId, CameraControlInfo, CameraControlValue, CaptureDecoder, CaptureEncoding,
    CompressedFrame, VideoDeviceFormat, VideoDeviceInfo, VideoDevices,
};

/// The media types the traits are written in, re-exported so backends and the engine can
/// name them through one dependency.
pub use jstream_media as media;
/// The GPU types the GPU-frame traits are written in, re-exported for the same
/// reason, so every crate uses this crate's exact pin.
pub use wgpu;
