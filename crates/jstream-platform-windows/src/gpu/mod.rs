//! GPU interop on Windows (`jstream-platform` README › GPU frames, ARCH › GPU pipeline):
//! the engine's wgpu device on the media adapter, a D3D11 device beside it, NV12 encode
//! targets shared between them, and the shared fence that orders their use. Ported from
//! spike S1, which proved each piece on real hardware.
//!
//! Fence values: a fence has one signalling queue, so its values only increase. (Two
//! queues signalling one counter's values could complete out of order and move the fence
//! back, letting a wait for a value pass before its work is done.)
//! - The context's fence is signalled only by the wgpu queue: every [`FrameSync::stage`]
//!   signals the next value of one counter per device. A shared texture remembers the
//!   value that last released it to the GPU (`released`) and the value the GPU's last use
//!   signals (`written`, or `released` for a capture slot).
//! - Each capture stream has its own fence, which D3D11 signals after each copy into a
//!   slot (`capture`).
//! - The context's release fence is signalled only by D3D11's immediate context, after
//!   each read of an encode target there (`encode`): a target remembers the value that
//!   last released it (`released`), which the GPU's next write waits for. One lock
//!   orders taking a value and signalling it, so the values increase in signal order.
//!
//! Capture reaches the context through `WgcCapture::on_gpu`, and the encoders through
//! `MfCodecs`' `Codecs::on_context`.
//!
//! # Behaviour
//!
//! **`WindowsGpu`** (`GpuInterop`, ARCH › GPU pipeline
//! step 2, plus the D3D11 device that steps 1 and 5 use; ported from spike S1):
//! - **`open_device`** opens the DX12 wgpu device on the media adapter. That is the
//!   hardware adapter that drives the primary display, else the first hardware adapter
//!   with NV12 textures. It also creates a multithread-protected D3D11 device on the same
//!   adapter, and two fences shared between D3D11 and D3D12: the context's fence and the
//!   release fence. The `AdapterId` carries the adapter's LUID and PCI vendor ID. The
//!   first open also asks Windows for the process's highest GPU scheduling class and
//!   the `high` CPU priority class (`gpu_priority.rs`, ADR-0195).
//! - **`encode_target`** allocates an NV12 texture with a shared NT handle on the D3D11
//!   side, opens it on D3D12, and wraps it as a `wgpu::Texture` through wgpu-hal (in the
//!   `COMMON` state, which wgpu calls `PRESENT`).
//! - **Fences** are ordered as described above. An encode target's stage waits on the
//!   release fence for its last read. A queue of another device (or backend) is
//!   `InvalidState`.
//! - **Driver lifetime:** the raw D3D11 and D3D12 objects live in platform state that
//!   also holds a `wgpu::Device` clone, declared last, so `d3d12.dll` stays loaded until
//!   they are released.

mod capture;
mod d3d;
mod encode;

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use jstream_platform::media::{ColorInfo, FrameSize, MediaTime, PixelFormat, VideoFrameInfo};
use jstream_platform::{AdapterId, FrameSync, GpuContext, GpuFrame, GpuInterop, PlatformError};
use wgpu::hal::api::Dx12;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIAdapter1};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::core::Interface;

pub(crate) use self::capture::{CaptureGpu, CaptureRing, RingFormat};
pub(crate) use self::d3d::adapter_drives_monitor;
use self::d3d::{D3D11, SharedFence, SharedTexture};
pub(crate) use self::encode::EncodeGpu;
use crate::com::OsResult;

/// GPU interop through DX12 (wgpu) and D3D11 (capture and Media Foundation).
#[derive(Debug, Default)]
pub struct WindowsGpu {
    _private: (),
}

impl WindowsGpu {
    /// The backend. Opening nothing yet, it can't fail.
    pub fn new() -> Self {
        Self::default()
    }
}

/// The platform's state for one [`GpuContext`]: the raw objects taken from wgpu's device
/// and the D3D11 device beside it.
///
/// Fields drop in order: every raw object goes before `device`, a clone of the wgpu
/// device that keeps wgpu-hal's `d3d12.dll` loaded until they are released (README › GPU
/// frames, driver lifetime).
pub(crate) struct Shared {
    fence: SharedFence,
    /// Signalled by D3D11 after it reads an encode target (module docs, fence values).
    release: SharedFence,
    /// The last value `release` was signalled with. Held while signalling the next.
    last_release: Mutex<u64>,
    d3d11: D3D11,
    d3d12: ID3D12Device,
    /// The last fence value handed out.
    last_value: AtomicU64,
    /// The device's raw command queue, to recognise it in `FrameSync::stage`. (Comparing
    /// `wgpu::Queue`s doesn't work: wgpu-core ids restart in every `Instance`, so the
    /// first queue of two instances compares equal.)
    raw_queue: ID3D12CommandQueue,
    /// Keeps the driver loaded until the fields above are released, and wraps capture's
    /// shared textures.
    device: wgpu::Device,
}

// SAFETY: the D3D12 device and fence are free-threaded. The D3D11 device is created
// multithread-protected (`d3d::create_d3d11`), which serialises its immediate context's
// calls, and its fence is free-threaded too. The counter is atomic.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

impl Shared {
    /// The next fence value. Values only increase, from 1.
    fn next_value(&self) -> u64 {
        self.last_value.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Wraps `texture`'s D3D12 side as a `wgpu::Texture` on this device. `format` must
    /// be the texture's own format and `size` its size; it has one mip and one sample.
    fn import(
        &self,
        texture: &SharedTexture,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
        usage: wgpu::TextureUsages,
        label: &str,
    ) -> wgpu::Texture {
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: the resource is a live 2D texture with one mip and one sample, of
        // exactly this size and format (the callers' contract), created on the D3D11
        // side and opened on this device's own ID3D12Device.
        let hal_texture = unsafe {
            wgpu::hal::dx12::Device::texture_from_raw(
                texture.d3d12.clone(),
                format,
                wgpu::TextureDimension::D2,
                extent,
                1,
                1,
            )
        };
        // SAFETY: the hal texture matches the descriptor below, belongs to this device,
        // and is in COMMON state, which wgpu calls `PRESENT` on D3D12. Its contents are
        // undefined until written: render writes an encode target before reading it, and
        // capture copies a frame into its slot before handing it out.
        unsafe {
            self.device.create_texture_from_hal::<Dx12>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some(label),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                },
                wgpu::TextureUses::PRESENT,
            )
        }
    }
}

/// Runs a future that is already complete (wgpu's native adapter and device requests
/// resolve on their first poll). `None` if it isn't.
fn ready<F: Future>(future: F) -> Option<F::Output> {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(v) => Some(v),
        Poll::Pending => None,
    }
}

fn not_ready(what: &str) -> PlatformError {
    PlatformError::Os {
        call: "wgpu",
        code: None,
        message: format!("{what} didn't complete at once on the native backend"),
    }
}

/// The DXGI adapter behind a wgpu adapter.
fn dxgi_adapter(adapter: &wgpu::Adapter) -> Option<IDXGIAdapter> {
    // SAFETY: only the raw DXGI adapter is cloned (an AddRef); wgpu keeps its own
    // reference and the adapter is never destroyed here.
    let hal = unsafe { adapter.as_hal::<Dx12>() }?;
    hal.as_raw().cast().ok()
}

/// The adapter's LUID and PCI vendor ID.
fn adapter_id(dxgi: &IDXGIAdapter) -> Result<AdapterId, PlatformError> {
    let a1: IDXGIAdapter1 = dxgi.cast().os("IDXGIAdapter1")?;
    // SAFETY: plain COM call on a live object.
    let desc = unsafe { a1.GetDesc1() }.os("IDXGIAdapter1::GetDesc1")?;
    let luid = desc.AdapterLuid;
    Ok(AdapterId {
        luid: Some((u64::from(luid.HighPart.cast_unsigned()) << 32) | u64::from(luid.LowPart)),
        vendor: desc.VendorId,
    })
}

impl GpuInterop for WindowsGpu {
    /// Opens the DX12 device on the media adapter: the one that drives the primary
    /// display (so capture needs no copy across adapters), else the first hardware
    /// adapter. It must support NV12 textures.
    fn open_device(&self) -> Result<GpuContext, PlatformError> {
        // The engine's work comes first on this machine's GPU and CPU (ADR-0195).
        crate::gpu_priority::raise_once();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = ready(instance.enumerate_adapters(wgpu::Backends::DX12))
            .ok_or_else(|| not_ready("enumerate_adapters"))?;
        // SAFETY: no pointers; (0, 0) is always on the primary monitor.
        let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let candidates: Vec<wgpu::Adapter> = adapters
            .into_iter()
            .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
            .filter(|a| a.features().contains(wgpu::Features::TEXTURE_FORMAT_NV12))
            .collect();
        let index = candidates
            .iter()
            .position(|a| dxgi_adapter(a).is_some_and(|d| d3d::adapter_drives_monitor(&d, primary)))
            .unwrap_or(0);
        let adapter =
            candidates
                .into_iter()
                .nth(index)
                .ok_or_else(|| PlatformError::Unsupported {
                    what: "GPU interop: no DX12 hardware adapter with NV12 textures".into(),
                })?;
        let (device, queue) = ready(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("jstream"),
            // The engine's one allocator hint, as every device it opens takes (ADR-0272).
            memory_hints: jstream_platform::memory_hints(),
            // Timestamp queries where the adapter has them, so the compositor can time
            // effect-pack passes on this device (#349) and stamp a frame's spans without
            // a pass (`spans.rs` in jstream-render), the adapter's own format features,
            // so it draws models with every sample count it can (ADR-0242), BC textures,
            // so a model's compressed textures go up as they are (ADR-0269), and drawing
            // into `Rg11b10Ufloat`, so a sky's bake is packed (ADR-0270).
            required_features: wgpu::Features::TEXTURE_FORMAT_NV12
                | (adapter.features()
                    & (wgpu::Features::TIMESTAMP_QUERY
                        | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
                        | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
                        | wgpu::Features::TEXTURE_COMPRESSION_BC
                        | wgpu::Features::RG11B10UFLOAT_RENDERABLE)),
            ..Default::default()
        }))
        .ok_or_else(|| not_ready("request_device"))?
        .map_err(|e| PlatformError::Os {
            call: "wgpu::Adapter::request_device",
            code: None,
            message: e.to_string(),
        })?;
        let dxgi = dxgi_adapter(&adapter).ok_or_else(|| PlatformError::Os {
            call: "wgpu::Adapter::as_hal",
            code: None,
            message: "the adapter is not DX12".into(),
        })?;
        let id = adapter_id(&dxgi)?;
        // SAFETY: only the raw ID3D12Device is cloned (an AddRef); wgpu keeps ownership of
        // its own reference. `Shared` releases the clone before its wgpu device clone.
        let d3d12 = unsafe { device.as_hal::<Dx12>() }
            .map(|d| d.raw_device().clone())
            .ok_or_else(|| PlatformError::Os {
                call: "wgpu::Device::as_hal",
                code: None,
                message: "the device is not DX12".into(),
            })?;
        // SAFETY: only the raw command queue is cloned (an AddRef), to compare queues by
        // COM identity; it is never used to submit.
        let raw_queue = unsafe { queue.as_hal::<Dx12>() }
            .map(|q| q.as_raw().clone())
            .ok_or_else(|| PlatformError::Os {
                call: "wgpu::Queue::as_hal",
                code: None,
                message: "the queue is not DX12".into(),
            })?;
        let d3d11 = d3d::create_d3d11(&dxgi)?;
        let fence = SharedFence::new(&d3d11.device, &d3d12)?;
        let release = SharedFence::new(&d3d11.device, &d3d12)?;
        let shared = Arc::new(Shared {
            fence,
            release,
            last_release: Mutex::new(0),
            d3d11,
            d3d12,
            last_value: AtomicU64::new(0),
            raw_queue,
            device: device.clone(),
        });
        Ok(GpuContext::new(
            adapter,
            device,
            queue,
            id,
            Some(Box::new(shared)),
        ))
    }

    fn encode_target(
        &self,
        context: &GpuContext,
        size: FrameSize,
    ) -> Result<GpuFrame, PlatformError> {
        let shared = context
            .platform::<Arc<Shared>>()
            .ok_or(PlatformError::InvalidState {
                what: "encode_target",
                state: "the context was not opened by the Windows GPU interop",
            })?;
        let (w, h) = (size.width(), size.height());
        if w % 2 != 0 || h % 2 != 0 {
            return Err(PlatformError::Unsupported {
                what: format!("an NV12 encode target at an odd size, {w}x{h}"),
            });
        }
        let texture = SharedTexture::new(
            &shared.d3d11.device,
            &shared.d3d12,
            (w, h),
            DXGI_FORMAT_NV12,
            D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        )?;
        let wgpu_texture = shared.import(
            &texture,
            wgpu::TextureFormat::NV12,
            (w, h),
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            "jstream encode target (NV12, shared)",
        );
        let info = VideoFrameInfo {
            size,
            format: PixelFormat::Nv12,
            color: ColorInfo::default(),
            pts: MediaTime::zero(crate::clock::timebase()),
        };
        let sync = Arc::new(SlotSync {
            texture,
            shared: Arc::clone(shared),
            released: AtomicU64::new(0),
            written: AtomicU64::new(0),
        });
        Ok(GpuFrame::new(wgpu_texture, info, sync))
    }
}

/// The fence bookkeeping for one encode target. The GPU side ([`FrameSync::stage`])
/// waits on the release fence for `released` and signals a new `written` on the
/// context's fence. The D3D11 side (the encoders, `EncodeGpu::copy`) waits for
/// `written` and signals a new `released` (module docs, fence values).
pub(crate) struct SlotSync {
    // The texture's raw objects drop before `shared`, which holds the wgpu device clone.
    // Held so the D3D11 side can read the texture, and so the share stays open.
    texture: SharedTexture,
    shared: Arc<Shared>,
    /// The release fence's value after which the GPU may write the texture again.
    released: AtomicU64,
    /// The context fence's value the GPU's last staged use signals.
    written: AtomicU64,
}

// SAFETY: the texture's D3D11 and D3D12 objects are free-threaded resources (no context
// state), and the rest is `Shared` (Send + Sync) and atomics.
unsafe impl Send for SlotSync {}
// SAFETY: as above.
unsafe impl Sync for SlotSync {}

impl fmt::Debug for SlotSync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotSync")
            .field("released", &self.released.load(Ordering::Relaxed))
            .field("written", &self.written.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl FrameSync for SlotSync {
    fn stage(&self, queue: &wgpu::Queue) -> Result<(), PlatformError> {
        // SAFETY: the hal queue is used only to compare its raw queue's identity and to
        // stage fence operations that wgpu applies around its next submit; the raw queue
        // is not used to submit.
        let hal_queue = unsafe { queue.as_hal::<Dx12>() }.ok_or(PlatformError::InvalidState {
            what: "FrameSync::stage",
            state: "the queue is not a DX12 queue",
        })?;
        if hal_queue.as_raw().as_raw() != self.shared.raw_queue.as_raw() {
            return Err(PlatformError::InvalidState {
                what: "FrameSync::stage",
                state: "the queue belongs to another device than the frame's context",
            });
        }
        let wait = self.released.load(Ordering::Acquire);
        let signal = self.shared.next_value();
        hal_queue.add_wait_fence(self.shared.release.d3d12.clone(), wait);
        hal_queue.add_signal_fence(self.shared.fence.d3d12.clone(), signal);
        self.written.store(signal, Ordering::Release);
        Ok(())
    }

    /// The encoders recognise encode targets by this (`EncodeGpu::copy`).
    fn platform(&self) -> Option<&dyn Any> {
        Some(self)
    }
}

/// Platform tests on a real GPU (R-TEST-004): behind `hw-tests` and `#[ignore]`d, because
/// CI machines have no GPU. Run them on a Windows machine with a DX12 GPU:
/// `cargo test -p jstream-platform-windows --features hw-tests -- --ignored`.
#[cfg(all(test, feature = "hw-tests"))]
mod device_tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use jstream_platform::GpuInterop;
    use jstream_platform::media::FrameSize;

    use super::{Shared, WindowsGpu};

    #[test]
    #[ignore = "needs a DX12 GPU with NV12 textures"]
    fn renders_into_a_shared_encode_target_and_signals_the_fence() {
        let gpu = WindowsGpu::new();
        let ctx = gpu.open_device().expect("open the media adapter's device");
        assert!(ctx.adapter_id().luid.is_some());
        let shared = ctx.platform::<Arc<Shared>>().expect("our context").clone();
        let frame = gpu
            .encode_target(&ctx, FrameSize::new(64, 32).expect("size"))
            .expect("encode target");
        assert_eq!(frame.info().size.width(), 64);
        // A queue of another device is refused, even though wgpu's own ids would match.
        let other = gpu.open_device().expect("a second context");
        assert!(matches!(
            frame.stage(other.queue()),
            Err(jstream_platform::PlatformError::InvalidState { .. })
        ));
        drop(other);
        let device = ctx.device();
        let plane = |aspect, format| {
            frame.texture().create_view(&wgpu::TextureViewDescriptor {
                label: Some("nv12 plane"),
                format: Some(format),
                aspect,
                ..Default::default()
            })
        };
        let y = plane(wgpu::TextureAspect::Plane0, wgpu::TextureFormat::R8Unorm);
        let uv = plane(wgpu::TextureAspect::Plane1, wgpu::TextureFormat::Rg8Unorm);
        // Two uses of the same target in a row: the second waits for nothing the D3D11
        // side has to release (it hasn't read yet), and both must reach the fence.
        for round in 0..2 {
            let mut enc = device.create_command_encoder(&Default::default());
            for view in [&y, &uv] {
                let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear nv12 plane"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.5,
                                g: 0.5,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            }
            // Back to COMMON for D3D11, before the staged signal (GpuFrame::stage).
            enc.transition_resources(
                std::iter::empty(),
                std::iter::once(wgpu::TextureTransition {
                    texture: frame.texture(),
                    selector: None,
                    state: wgpu::TextureUses::PRESENT,
                }),
            );
            frame.stage(ctx.queue()).expect("stage");
            ctx.queue().submit([enc.finish()]);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(5)),
                })
                .expect("the submit completes");
            let sync = frame.sync();
            let written = format!("{sync:?}");
            // SAFETY: plain COM call on the live shared fence.
            let completed = unsafe { shared.fence.d3d12.GetCompletedValue() };
            assert!(
                completed >= shared.last_value.load(Ordering::Relaxed),
                "round {round}: fence at {completed}, {written}"
            );
        }
    }
}
