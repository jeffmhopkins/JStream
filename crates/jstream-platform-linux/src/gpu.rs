//! GPU interop on Linux (`jstream-platform` README › GPU frames, ADR-0060 §3, ADR-0004):
//! the engine's wgpu device on Vulkan, with DMA-BUF import where the driver has it, so
//! the ScreenCast portal's PipeWire frames reach the compositor without a CPU copy.
//!
//! - [`LinuxGpu::open_device`] opens a Vulkan device on a hardware adapter, asking for
//!   wgpu's `VULKAN_EXTERNAL_MEMORY_DMA_BUF` (`VK_EXT_external_memory_dma_buf` and
//!   `VK_EXT_image_drm_format_modifier`) where the adapter has it, and records which
//!   DRM format modifiers it can import and sample for each format PipeWire offers
//!   ([`dmabuf::importable_modifiers`]).
//! - It also records which formats it imports in the `LINEAR` layout V4L2 buffers have
//!   ([`dmabuf::importable_linear`]), for the webcams' GPU path (`V4l2Devices::on_context`,
//!   `crate::v4l2`), which imports each driver buffer it exports the same way and copies
//!   it into the same kind of ring.
//! - Capture reaches the context through `PortalCapture::on_context`. Its PipeWire
//!   stream offers those modifiers, imports each DMA-BUF it gets as a Vulkan image
//!   ([`dmabuf::import`]), and copies it on the context's queue into a texture of its
//!   own ([`blit::Ring`]), which is the frame render samples. The PipeWire buffer goes
//!   back to the compositor once that copy is done, so render never holds one. A copy
//!   that hasn't finished after `COPY_WAIT` ends the GPU path, and that one buffer goes
//!   back while the GPU may still read it, so the last frame can tear.
//! - Everything runs on the context's one queue, so a frame needs no fence: wgpu orders
//!   the copy before every later submit that samples the texture. [`QueueOrder`] is the
//!   frames' [`FrameSync`], whose `stage` only checks the queue.
//! - Encode targets ([`LinuxGpu::encode_target`]) are NV12 images exported as
//!   DMA-BUFs for the VA-API encoder, on a device that can export them
//!   ([`export`]); elsewhere they are `Unsupported`, and the encoders take CPU frames.

pub(crate) mod blit;
pub(crate) mod dmabuf;
pub(crate) mod export;

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Waker};

use jstream_platform::media::FrameSize;
use jstream_platform::{
    AdapterId, FrameSync, GpuContext, GpuFrame, GpuInterop, PlatformError, SubmitLock,
};
use wgpu::hal::api::Vulkan;

use crate::spa::SpaVideoFormat;

/// GPU interop through Vulkan (wgpu), with DMA-BUF import for capture.
#[derive(Debug, Default)]
pub struct LinuxGpu {
    /// Whether a software adapter (lavapipe) may be opened. Only tests set it: the
    /// engine's own fallback is a software device without the platform's interop.
    software: bool,
}

impl LinuxGpu {
    /// The backend. Opening nothing yet, it can't fail.
    pub fn new() -> Self {
        Self::default()
    }

    /// A backend that also opens a software adapter, for tests on machines without a
    /// GPU.
    #[cfg(test)]
    pub(crate) fn with_software() -> Self {
        Self { software: true }
    }
}

/// The platform's state for one [`GpuContext`].
pub(crate) struct Shared {
    /// For each format PipeWire may send, the modifiers this device can import as a
    /// single-plane DMA-BUF and sample. Empty without DMA-BUF import.
    pub(crate) modifiers: Vec<(SpaVideoFormat, Vec<u64>)>,
    /// The formats this device can import a V4L2 buffer plane as, in the `LINEAR` layout
    /// ([`dmabuf::importable_linear`]). Empty without DMA-BUF import.
    pub(crate) linear: Vec<wgpu::TextureFormat>,
    /// The device's raw queue, to recognise it in [`FrameSync::stage`]. (Comparing
    /// `wgpu::Queue`s doesn't work: wgpu-core ids restart in every `Instance`.)
    raw_queue: u64,
    /// The encode targets' export state, when the device can export them. Declared
    /// before `device`, so its raw objects go first.
    pub(crate) export: Option<export::Export>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    /// The context's submit lock, set by [`LinuxGpu::open_device`] once the context
    /// exists. Read it through [`Self::submit_lock`].
    submit: OnceLock<SubmitLock>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("modifiers", &self.modifiers)
            .field("linear", &self.linear)
            .field("export", &self.export)
            .finish_non_exhaustive()
    }
}

impl Shared {
    /// The state of `context`, which must have been opened by [`LinuxGpu`].
    ///
    /// # Errors
    /// [`PlatformError::InvalidState`] for a context another backend opened.
    pub(crate) fn of(context: &GpuContext, what: &'static str) -> Result<Arc<Self>, PlatformError> {
        context
            .platform::<Arc<Self>>()
            .cloned()
            .ok_or(PlatformError::InvalidState {
                what,
                state: "the context was not opened by the Linux GPU interop",
            })
    }

    /// The lock that orders submits on the context's queue
    /// ([`GpuContext::submit_lock`]): taken around every submit this crate makes on
    /// it, so none comes between render's staging of a frame and render's submit
    /// (#667).
    pub(crate) fn submit_lock(&self) -> &SubmitLock {
        // `open_device`, the only constructor of the state, sets it before the
        // context is handed out, so the fallback is never reached; it only keeps this
        // method total.
        self.submit.get_or_init(SubmitLock::new)
    }

    /// Whether this device imports DMA-BUFs in any format PipeWire may send.
    pub(crate) fn imports_dma_bufs(&self) -> bool {
        self.modifiers.iter().any(|(_, m)| !m.is_empty())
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

/// The adapter's raw `VkQueue` handle.
fn raw_queue(queue: &wgpu::Queue) -> Option<u64> {
    use ash::vk::Handle;
    // SAFETY: only the queue's handle is read, to compare queues; it is never used to
    // submit.
    let hal = unsafe { queue.as_hal::<Vulkan>() }?;
    Some(hal.as_raw().as_raw())
}

/// Orders adapters for the media device: those that import DMA-BUFs first, then
/// integrated before discrete GPUs (on a laptop with both, the desktop usually runs on
/// the integrated one, and its frames import there without crossing adapters), then
/// the rest. Software adapters only when `software` is set.
fn rank(device_type: wgpu::DeviceType, dma_buf: bool, software: bool) -> Option<u8> {
    let kind = match device_type {
        wgpu::DeviceType::IntegratedGpu => 0,
        wgpu::DeviceType::DiscreteGpu => 1,
        wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => 2,
        wgpu::DeviceType::Cpu if software => 3,
        wgpu::DeviceType::Cpu => return None,
    };
    Some(if dma_buf { kind } else { kind + 4 })
}

impl GpuInterop for LinuxGpu {
    /// Opens a Vulkan device on the media adapter: the first hardware adapter, those
    /// that import DMA-BUFs first, then integrated before discrete GPUs, with DMA-BUF
    /// import when it has it. The desktop doesn't say which GPU
    /// it composites on, so this is a guess; a frame that doesn't import ends the GPU
    /// path for its capture, which then copies on the CPU.
    fn open_device(&self) -> Result<GpuContext, PlatformError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = ready(instance.enumerate_adapters(wgpu::Backends::VULKAN))
            .ok_or_else(|| not_ready("enumerate_adapters"))?;
        let dma_buf = |a: &wgpu::Adapter| {
            a.features()
                .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
        };
        let adapter = adapters
            .into_iter()
            .filter_map(|a| {
                rank(a.get_info().device_type, dma_buf(&a), self.software).map(|r| (r, a))
            })
            .min_by_key(|(r, _)| *r)
            .map(|(_, a)| a)
            .ok_or_else(|| PlatformError::Unsupported {
                what: "GPU interop: no Vulkan hardware adapter".into(),
            })?;
        let imports = dma_buf(&adapter);
        let render_node = export::exportable(&adapter);
        let mut required_features = wgpu::Features::empty();
        if imports {
            required_features |= wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
        }
        if render_node.is_some() {
            required_features |= wgpu::Features::TEXTURE_FORMAT_NV12;
        }
        // So the compositor can time effect-pack passes on this device (#349) and stamp a
        // frame's spans without a pass (`spans.rs` in jstream-render), draw models with
        // every sample count the adapter can (ADR-0242), upload a model's compressed
        // textures as they are (ADR-0269), and pack a sky's bake (ADR-0270).
        required_features |= adapter.features()
            & (wgpu::Features::TIMESTAMP_QUERY
                | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
                | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
                | wgpu::Features::TEXTURE_COMPRESSION_BC
                | wgpu::Features::RG11B10UFLOAT_RENDERABLE);
        let (device, queue) = ready(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("jstream"),
            required_features,
            // The engine's one allocator hint, as every device it opens takes (ADR-0272).
            memory_hints: jstream_platform::memory_hints(),
            ..Default::default()
        }))
        .ok_or_else(|| not_ready("request_device"))?
        .map_err(|e| PlatformError::Os {
            call: "wgpu::Adapter::request_device",
            code: None,
            message: e.to_string(),
        })?;
        let (modifiers, linear) = if imports {
            (
                dmabuf::importable_modifiers(&adapter),
                dmabuf::importable_linear(&adapter),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let raw_queue = raw_queue(&queue).ok_or_else(|| PlatformError::Os {
            call: "wgpu::Queue::as_hal",
            code: None,
            message: "the queue is not Vulkan".into(),
        })?;
        let id = AdapterId {
            luid: None,
            vendor: adapter.get_info().vendor,
        };
        // Without the semaphore there are no encode targets; capture still works.
        let export = render_node.and_then(|node| export::Export::new(&device, node).ok());
        let shared = Arc::new(Shared {
            modifiers,
            linear,
            raw_queue,
            export,
            device: device.clone(),
            queue: queue.clone(),
            submit: OnceLock::new(),
        });
        let context = GpuContext::new(
            adapter,
            device,
            queue,
            id,
            Some(Box::new(Arc::clone(&shared))),
        );
        // The context makes its lock, so the platform's state takes a clone of it here,
        // before anything can submit.
        shared
            .submit
            .set(context.submit_lock().clone())
            .expect("set once, on a state only this call holds");
        Ok(context)
    }

    /// An NV12 image in the `LINEAR` DRM layout, exported as a DMA-BUF, which render
    /// draws and VA-API encodes. `Unsupported` on a device that can't export one for
    /// VA-API (no render node, Vulkan before 1.2, no NV12 or DMA-BUF export).
    fn encode_target(
        &self,
        context: &GpuContext,
        size: FrameSize,
    ) -> Result<GpuFrame, PlatformError> {
        export::target(&Shared::of(context, "encode_target")?, size)
    }
}

/// The [`FrameSync`] of a captured frame on the context's device: the frame was
/// written by a submit on the context's own queue, so wgpu already orders it before
/// every later use, and staging only checks that the queue is that one.
#[derive(Debug)]
pub(crate) struct QueueOrder {
    shared: Arc<Shared>,
}

impl QueueOrder {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

impl FrameSync for QueueOrder {
    fn stage(&self, queue: &wgpu::Queue) -> Result<(), PlatformError> {
        if raw_queue(queue) == Some(self.shared.raw_queue) {
            Ok(())
        } else {
            Err(PlatformError::InvalidState {
                what: "FrameSync::stage",
                state: "the queue belongs to another device than the frame's context",
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use jstream_platform::media::FrameSize;
    use jstream_platform::{GpuInterop, PlatformError};

    use super::{LinuxGpu, Shared, rank};

    #[test]
    fn adapters_rank_by_import_then_kind() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other};
        let order: Vec<Option<u8>> = [
            (IntegratedGpu, true),
            (DiscreteGpu, true),
            (Other, true),
            (IntegratedGpu, false),
            (DiscreteGpu, false),
        ]
        .into_iter()
        .map(|(kind, dma)| rank(kind, dma, false))
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        assert_eq!(rank(Cpu, true, false), None, "no software adapter");
        assert!(rank(Cpu, true, true) > rank(Other, true, true));
    }

    /// On any machine: a Vulkan device opens (a software one here, if that is all there
    /// is) or the backend says there is none; either way it never panics. The context
    /// is recognised as ours. A device without a render node to name to VA-API (a
    /// software one) has no encode targets.
    #[test]
    fn a_context_opens_or_is_unsupported() {
        let gpu = LinuxGpu::with_software();
        let context = match gpu.open_device() {
            Ok(context) => context,
            Err(PlatformError::Unsupported { .. }) => return,
            Err(e) => panic!("{e}"),
        };
        let shared = Shared::of(&context, "test").expect("our context");
        let size = FrameSize::new(64, 64).expect("size");
        if shared.export.is_none() {
            assert!(matches!(
                gpu.encode_target(&context, size),
                Err(PlatformError::Unsupported { .. })
            ));
        }
        // Whatever modifiers there are, each format is listed once.
        let mut formats: Vec<_> = shared.modifiers.iter().map(|(f, _)| *f).collect();
        formats.dedup();
        assert_eq!(formats.len(), shared.modifiers.len());
    }
}
