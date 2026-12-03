//! Opening a wgpu device. The platform's [`GpuContext`](jstream_platform::GpuContext) is
//! preferred; this module is the path when interop is absent (the fakes, CI, a headless
//! machine). `Compositor::on_context` does not search: it uses the context it is given.
//!
//! **Backends.** Vulkan, DX12 and Metal, on one `wgpu` pin. No GLES: lavapipe covers Linux
//! without an EGL stack. Instance flags start empty and read the environment, so a debug
//! build does not need the Khronos validation layer; `WGPU_VALIDATION` still opts in.
//!
//! **Adapter order.** With [`OpenOptions::hardware`] (the default, which the engine's
//! render, snapshot and preview threads, the tests and the benchmarks use): on Windows a
//! D3D12 hardware adapter first, since the platform's capture, interop and encoders are
//! D3D11 and D3D12 and wgpu's own pick may be Vulkan (one that won't open is logged and
//! skipped, and so is WARP); then, everywhere, the high-performance adapter, then the
//! software adapter, then [`RenderError::NoAdapter`]. A hardware device that refuses to
//! open falls back to the software adapter, and the error names both when that fails too.
//! With [`OpenOptions::headless`]: the fallback adapter first (lavapipe, WARP), then any
//! adapter. So a machine with no GPU still runs, on lavapipe or WARP. On Linux the software
//! adapter is Mesa's lavapipe: without it there is no adapter at all, and the error ends
//! with [`NO_ADAPTER_HINT`](crate::NO_ADAPTER_HINT), which names the package to install.
//!
//! **Features.** The device asks for `TIMESTAMP_QUERY` and
//! `TIMESTAMP_QUERY_INSIDE_ENCODERS` (GPU time of pack passes and frame units, the second
//! so a stamp is a bare write), `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`,
//! `TEXTURE_COMPRESSION_BC` (a model's textures uploaded as the loader compressed them) and
//! `RG11B10UFLOAT_RENDERABLE` (packed layers), each only when the adapter has it, as the
//! platform crates' devices do, and no other optional feature. It takes
//! `jstream_platform::memory_hints`: allocator blocks of 8 to 16 MiB, so a large target
//! gets memory of its own that goes back when it is freed, rather than staying reserved in
//! a large block other textures moved into.
//!
//! **A lost device** (a driver reset after a hang, a removed GPU). Every compositor sets
//! wgpu's device-lost callback and uncaptured-error handler on its device (one of each per
//! device, so compositors on one context share them through its watch). wgpu's default
//! handler panics on every uncaptured error, and a lost device raises them on each later
//! call, so the handler keeps the first error instead (`Compositor::take_error`), and
//! `render` fails with `RenderError::Uncaptured` while one is pending. Nothing on a lost
//! device comes back: the caller opens a new compositor. The next poll of a lost device
//! frees every buffer made on it, mapped ones too, so a read of a mapped buffer holds a
//! per-device lock and reads nothing once the device is lost. A deliberate loss goes
//! through `Compositor::destroy_device`, which records it first.
//!
//! [`submits_on_this_thread`] counts the submits this crate made on the calling thread,
//! for `profile.get`: each submit costs its thread a fixed time in wgpu and the driver.

use std::cell::Cell;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::task::{Context, Poll, Waker};

use jstream_platform::{ContextKey, GpuContext, SubmitLock};

use crate::error::RenderError;
use crate::pipelines::Built;

/// How [`crate::Compositor::open`] chooses an adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenOptions {
    /// Try a software adapter first (lavapipe, WARP), then any adapter. When `false`,
    /// a hardware adapter first, then the software one.
    pub software: bool,
}

impl OpenOptions {
    /// Software adapter first, for a caller that wants CPU rasterisation even on a
    /// machine with a GPU. ARCH principle 7 needs only that the engine *can* run on one,
    /// which [`Self::hardware`]'s fallback already gives.
    pub const fn headless() -> Self {
        Self { software: true }
    }

    /// A hardware adapter first (the high-performance one when there are several),
    /// then the software adapter, so a machine with no GPU still runs; a hardware
    /// adapter whose device won't open falls back to software as well. The default: on
    /// WARP a 720p program ran at about 10 fps.
    pub const fn hardware() -> Self {
        Self { software: false }
    }
}

/// Hardware first: the engine accelerates everything it can, and the software adapter is
/// the fallback.
impl Default for OpenOptions {
    fn default() -> Self {
        Self::hardware()
    }
}

pub(crate) struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: wgpu::Adapter,
    pub max_texture_dimension_2d: u32,
    pub max_buffer_size: u64,
    /// The most bytes one storage-buffer binding may cover, which a shader that reads a
    /// whole buffer (the ingest pass) is held to as well as `max_buffer_size`.
    pub max_storage_binding: u64,
    /// Whether the device is a software rasterizer (llvmpipe, WARP), which pays for a
    /// clear texel by texel, where a GPU clears a whole target for little.
    pub software: bool,
    /// The platform context the device came from, or `None` for a device of its own.
    pub context: Option<ContextKey>,
    /// How the device has failed ([`watch`]).
    pub faults: Arc<Faults>,
    /// Held from staging a frame through the submit it arms: the context's, which
    /// platform threads that submit on the same queue take too, or one of its own.
    pub submit: SubmitLock,
    /// The GPU time of the drawer's units of work (`spans.rs`).
    pub spans: Arc<crate::spans::Spans>,
    /// The pipelines made on the device, by this compositor or another on the same
    /// context (`pipelines.rs`).
    pub built: Arc<Built>,
}

/// What wgpu reported about a device outside any call's result.
#[derive(Default)]
pub(crate) struct Faults {
    /// Why the device was lost: set once, by wgpu's device-lost callback or by
    /// [`crate::Compositor::destroy_device`], always through [`Self::mark_lost`].
    pub lost: OnceLock<String>,
    /// The first uncaptured error since the compositor last took it.
    pub error: Mutex<Option<String>>,
    /// Held to read from a mapped buffer ([`Self::read_mapped`]), and taken to mark the
    /// device lost. Once a device is lost, the next poll of it on any thread frees every
    /// buffer made on it, mapped or not, so a read of a mapped buffer on another thread
    /// (the `jstream-readback` copier, or a compositor on the same context) would read
    /// freed memory. Marking the loss waits for every read under way, and a read after
    /// it sees the loss and reads nothing.
    mapped: RwLock<()>,
}

impl Faults {
    /// Records why the device was lost, once every read of a mapped buffer under way has
    /// finished. The first reason is kept.
    pub(crate) fn mark_lost(&self, why: String) {
        let _no_reads = self.mapped.write().unwrap_or_else(PoisonError::into_inner);
        let _ = self.lost.set(why);
    }

    /// Runs `read` on `buffer`'s mapped bytes, or returns `None` when they can't be read:
    /// the buffer isn't mapped, or the device is lost, so wgpu may already have freed
    /// it. The device can't be marked lost while `read` runs.
    pub(crate) fn read_mapped<R>(
        &self,
        buffer: &wgpu::Buffer,
        read: impl FnOnce(&[u8]) -> R,
    ) -> Option<R> {
        // The view first, outside the lock: wgpu takes locks of its own for it, and a
        // loss's callback waits for this lock while wgpu holds them.
        let view = buffer.slice(..).get_mapped_range().ok()?;
        let _reading = self.mapped.read().unwrap_or_else(PoisonError::into_inner);
        if self.lost.get().is_some() {
            return None;
        }
        Some(read(&view))
    }
}

/// Watches `device` for a loss and for uncaptured errors, instead of wgpu's default
/// handler, which panics on every uncaptured error. A device can be lost on any call
/// (a driver reset after a hang, Windows' TDR, a removed GPU), and every resource made
/// on it afterwards is invalid, so each later use is an uncaptured error. wgpu reports
/// the loss itself on a later poll, so the errors can come first, and a panic there
/// would end the render thread instead of letting it open a new device. The
/// first error is kept for [`crate::Compositor::take_error`] and logged once until it is
/// taken, which `render` does each frame.
///
/// wgpu keeps one callback and one handler per device. The compositor is the only code
/// that sets them: on its own device, and once per platform context, whose compositors
/// (the program stage, the preview, snapshots) share that watch
/// ([`GpuContext::watch`]), so each of them sees the context's loss.
fn watch(device: &wgpu::Device) -> Arc<Faults> {
    let faults = Arc::new(Faults::default());
    let cell = Arc::clone(&faults);
    device.set_device_lost_callback(move |reason, message| {
        let why = match reason {
            wgpu::DeviceLostReason::Destroyed => "destroyed",
            wgpu::DeviceLostReason::Unknown => "lost by the driver",
        };
        let why = if message.is_empty() {
            why.to_owned()
        } else {
            format!("{why}: {message}")
        };
        tracing::warn!(reason = %why, "the compositor's GPU device was lost");
        cell.mark_lost(why);
    });
    let cell = Arc::clone(&faults);
    device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
        let mut first = cell.error.lock().unwrap_or_else(PoisonError::into_inner);
        if first.is_none() {
            let error = error.to_string();
            if cell.lost.get().is_none() {
                tracing::error!(%error, "uncaptured wgpu error");
            }
            *first = Some(error);
        }
    }));
    faults
}

/// What every compositor on one context shares, kept in the context
/// ([`GpuContext::watch`]). The pipelines hold the device, so they are kept beside the
/// watch and not in it: the device holds the watch.
struct Shared {
    faults: Arc<Faults>,
    built: Arc<Built>,
}

impl Shared {
    fn of(ctx: &GpuContext) -> Option<Arc<Self>> {
        ctx.watch(|| Self {
            faults: watch(ctx.device()),
            built: Arc::default(),
        })
    }
}

/// The watch and the pipelines every compositor on `ctx` shares, installed by the first.
fn context_shared(ctx: &GpuContext) -> (Arc<Faults>, Arc<Built>) {
    match Shared::of(ctx) {
        Some(shared) => (Arc::clone(&shared.faults), Arc::clone(&shared.built)),
        // Only jstream-render installs a context's watch, so this doesn't happen; a
        // watch of its own still sees errors, if not every compositor's.
        None => (watch(ctx.device()), Arc::default()),
    }
}

/// Why `ctx`'s device was lost, as its compositors' shared watch saw it (polling the
/// device once, without waiting), or `None` while it is usable. The watch is installed
/// here if no compositor has been opened on the context yet. The engine asks this before
/// lending a context it opened earlier again.
pub fn context_lost(ctx: &GpuContext) -> Option<String> {
    let faults = Arc::clone(&Shared::of(ctx)?.faults);
    if faults.lost.get().is_none() {
        let _ = ctx.device().poll(wgpu::PollType::Poll);
    }
    faults.lost.get().cloned()
}

/// Whether any wgpu backend offers an adapter, hardware or software, without opening a
/// device. A host checks it at startup to warn that compositing will fail
/// ([`NO_ADAPTER_HINT`](crate::error::NO_ADAPTER_HINT)) before the first frame
/// is asked for.
pub fn adapter_available() -> bool {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.flags = wgpu::InstanceFlags::empty().with_env();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    ready(instance.enumerate_adapters(wgpu::Backends::all()))
        .is_none_or(|adapters| !adapters.is_empty())
}

thread_local! {
    /// The submits this thread has made through this crate.
    static SUBMITS: Cell<u64> = const { Cell::new(0) };
}

/// How many submits this crate has made to a GPU queue on the calling thread, since the
/// thread started. A drawing thread reads it at the end of each frame, and the
/// difference is what the frame cost in submits: each one is a fixed cost on the
/// thread and in the driver, however little work it carries. Submits other crates make
/// on a queue of their own accord are not counted.
pub fn submits_on_this_thread() -> u64 {
    SUBMITS.get()
}

/// Counts one submit this thread is making ([`submits_on_this_thread`]).
pub(crate) fn count_submit() {
    SUBMITS.set(SUBMITS.get().saturating_add(1));
}

/// A command encoder for the compositor's own work, from [`Gpu::work_encoder`], which
/// [`Gpu::submit_work`] submits. While the drawer times a unit (`spans.rs`), it opens
/// with the write of its span's first timestamp and the submit closes it with the
/// second, so the span rides in the work's own command buffer: every encoder a frame
/// uses is one more the device keeps in its pool, each holding the most commands it
/// ever recorded, so a span costs no encoders of its own.
pub(crate) struct WorkEncoder {
    encoder: wgpu::CommandEncoder,
    span: Option<OpenSpan>,
}

/// A span a [`WorkEncoder`] opened: let go ([`crate::spans::Spans::abandon`]) if the
/// encoder is dropped before [`Gpu::submit_work`] closes it.
struct OpenSpan {
    span: crate::spans::Span,
    spans: Arc<crate::spans::Spans>,
    closed: bool,
}

impl Drop for OpenSpan {
    fn drop(&mut self) {
        if !self.closed {
            self.spans.abandon(&self.span);
        }
    }
}

impl std::ops::Deref for WorkEncoder {
    type Target = wgpu::CommandEncoder;

    fn deref(&self) -> &wgpu::CommandEncoder {
        &self.encoder
    }
}

impl std::ops::DerefMut for WorkEncoder {
    fn deref_mut(&mut self) -> &mut wgpu::CommandEncoder {
        &mut self.encoder
    }
}

impl Gpu {
    /// An encoder for work [`Self::submit_work`] will submit, labelled `label`. Make it
    /// right before recording the work: the span it times belongs to the unit (and part)
    /// the drawer names now. One dropped unsubmitted lets its span go, so it counts no
    /// time.
    pub(crate) fn work_encoder(&self, label: &str) -> WorkEncoder {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        let span = self.spans.span().map(|span| {
            span.stamp(
                &mut encoder,
                crate::spans::stamps_without_pass(&self.device),
                0,
            );
            OpenSpan {
                span,
                spans: Arc::clone(&self.spans),
                closed: false,
            }
        });
        WorkEncoder { encoder, span }
    }

    /// Submits `work`, an encoder from [`Self::work_encoder`], closing the span it
    /// opened with, if any (`spans.rs`). The caller holds the submit lock, as for any
    /// submit.
    pub(crate) fn submit_work(&self, work: WorkEncoder) -> wgpu::SubmissionIndex {
        count_submit();
        let WorkEncoder { mut encoder, span } = work;
        if let Some(mut open) = span {
            open.span.stamp(
                &mut encoder,
                crate::spans::stamps_without_pass(&self.device),
                1,
            );
            open.closed = true;
        }
        self.queue.submit([encoder.finish()])
    }

    pub(crate) fn open(options: OpenOptions) -> Result<Self, RenderError> {
        // Debug builds would otherwise require the Khronos validation layer, which CI
        // does not install. `with_env` still honours `WGPU_VALIDATION` and the other
        // `WGPU_*` flags when a developer sets them.
        let instance = |backends: wgpu::Backends| {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.flags = wgpu::InstanceFlags::empty().with_env();
            desc.backends = backends;
            wgpu::Instance::new(desc)
        };
        // On Windows a hardware adapter is D3D12 first: the platform's capture, interop
        // and encoders are D3D11/D3D12, and wgpu's own pick there was Vulkan. A
        // D3D12 device that won't open goes on to the other backends, and so does WARP
        // (the D3D12 pick when there is no D3D12 GPU), so a GPU reachable only through
        // another backend still comes first.
        if cfg!(windows)
            && !options.software
            && let Ok(adapter) = request(&instance(wgpu::Backends::DX12), false)
            && adapter.get_info().device_type != wgpu::DeviceType::Cpu
        {
            match Self::from_adapter(adapter) {
                Ok(gpu) => return Ok(gpu),
                Err(error) => tracing::warn!(
                    %error,
                    "the D3D12 adapter's device did not open; trying the other backends"
                ),
            }
        }
        let instance = instance(wgpu::Backends::all());
        let adapter = pick_adapter(&instance, options.software)?;
        // Without a GPU the hardware pick already returned the software adapter, and
        // asking for it again would only fail the same way.
        let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        let opened = Self::from_adapter(adapter);
        if options.software || software {
            return opened;
        }
        // A hardware adapter can be returned and still refuse its device (limits below
        // the defaults, a removed or hung GPU), so that falls back to software too. There
        // is an adapter then, so a missing software one is a device failure, not
        // `NoAdapter`, and carries no driver hint.
        or_software(opened, || {
            let adapter = request(&instance, true).map_err(|detail| RenderError::Device {
                detail: format!("no software adapter: {detail}"),
            })?;
            Self::from_adapter(adapter)
        })
    }

    pub(crate) fn from_context(ctx: &GpuContext) -> Self {
        let adapter = ctx.adapter().clone();
        let (faults, built) = context_shared(ctx);
        let mut gpu = Self::with_faults(adapter, ctx.device().clone(), ctx.queue().clone(), faults);
        gpu.built = built;
        gpu.context = Some(ctx.key());
        gpu.submit = ctx.submit_lock().clone();
        gpu.log_open("platform context");
        gpu
    }

    fn from_adapter(adapter: wgpu::Adapter) -> Result<Self, RenderError> {
        let (device, queue) = ready(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("jstream-render"),
            // The engine's one allocator hint, as every device it opens takes.
            memory_hints: jstream_platform::memory_hints(),
            // Times effect-pack passes where the adapter can (`timer.rs`), stamps
            // a frame's spans without a pass (`spans.rs`), and draws models with every
            // sample count it can.
            required_features: adapter.features()
                & (wgpu::Features::TIMESTAMP_QUERY
                    | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
                    | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
                    // A model's textures are block compressed where it can (`model/bc.rs`).
                    | wgpu::Features::TEXTURE_COMPRESSION_BC
                    // A compact sky bake is packed where it can (`sky.rs`).
                    | wgpu::Features::RG11B10UFLOAT_RENDERABLE),
            ..Default::default()
        }))
        .ok_or_else(|| RenderError::Device {
            detail: "request_device did not finish on the native backend".into(),
        })?
        .map_err(|e| RenderError::Device {
            detail: e.to_string(),
        })?;
        let gpu = Self::bundle(adapter, device, queue);
        gpu.log_open("own device");
        Ok(gpu)
    }

    fn bundle(adapter: wgpu::Adapter, device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let faults = watch(&device);
        Self::with_faults(adapter, device, queue, faults)
    }

    fn with_faults(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        faults: Arc<Faults>,
    ) -> Self {
        let limits = device.limits();
        let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        let spans = Arc::new(crate::spans::Spans::new(&device, &queue));
        Self {
            device,
            queue,
            adapter,
            software,
            max_texture_dimension_2d: limits.max_texture_dimension_2d,
            max_buffer_size: limits.max_buffer_size,
            max_storage_binding: limits.max_storage_buffer_binding_size,
            context: None,
            spans,
            faults,
            built: Arc::default(),
            submit: SubmitLock::new(),
        }
    }

    fn log_open(&self, source: &str) {
        let info = self.adapter.get_info();
        tracing::info!(
            source,
            name = %info.name,
            backend = ?info.backend,
            device_type = ?info.device_type,
            "opened compositor device"
        );
    }

    pub(crate) fn description(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
    }
}

/// `hardware`, or when it failed, what `software` opens. Both failures are reported
/// when both fail.
fn or_software<T>(
    hardware: Result<T, RenderError>,
    software: impl FnOnce() -> Result<T, RenderError>,
) -> Result<T, RenderError> {
    let hardware_err = match hardware {
        Ok(opened) => return Ok(opened),
        Err(err) => err,
    };
    tracing::warn!(
        error = %hardware_err,
        "the hardware adapter's device did not open; trying the software adapter"
    );
    software().map_err(|software_err| RenderError::Device {
        detail: format!("hardware: {hardware_err}; software: {software_err}"),
    })
}

fn pick_adapter(instance: &wgpu::Instance, software: bool) -> Result<wgpu::Adapter, RenderError> {
    // The preferred kind first, then the other.
    let (first, second) = if software {
        (true, false)
    } else {
        (false, true)
    };
    match request(instance, first) {
        Ok(adapter) => Ok(adapter),
        Err(first_err) => request(instance, second).map_err(|second_err| RenderError::NoAdapter {
            detail: if software {
                format!("software adapter: {first_err}; any adapter: {second_err}")
            } else {
                format!("hardware adapter: {first_err}; software adapter: {second_err}")
            },
        }),
    }
}

fn request(instance: &wgpu::Instance, fallback: bool) -> Result<wgpu::Adapter, String> {
    let options = wgpu::RequestAdapterOptions {
        power_preference: if fallback {
            wgpu::PowerPreference::LowPower
        } else {
            wgpu::PowerPreference::HighPerformance
        },
        force_fallback_adapter: fallback,
        compatible_surface: None,
        apply_limit_buckets: false,
    };
    match ready(instance.request_adapter(&options)) {
        Some(Ok(adapter)) => Ok(adapter),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("the adapter request did not finish on the native backend".into()),
    }
}

/// The error `scope` caught, popping it, as text.
pub(crate) fn scope_error(scope: wgpu::ErrorScopeGuard) -> Option<String> {
    ready(scope.pop()).flatten().map(|error| error.to_string())
}

/// Polls a future that native wgpu completes on the first poll. `None` when it doesn't.
fn ready<F: Future>(future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

#[cfg(test)]
mod tests {
    use super::or_software;
    use crate::RenderError;

    fn device(detail: &str) -> RenderError {
        RenderError::Device {
            detail: detail.into(),
        }
    }

    /// A hardware device that won't open falls back to the software one, and an error
    /// names both when neither opens.
    #[test]
    fn a_hardware_device_that_fails_falls_back_to_software() {
        assert!(matches!(or_software(Ok(1), || Ok(2)), Ok(1)));
        assert!(matches!(
            or_software(Err(device("limits")), || Ok(2)),
            Ok(2)
        ));
        let both = or_software::<u8>(Err(device("hung")), || Err(device("none")))
            .expect_err("neither opens");
        let text = both.to_string();
        assert!(text.contains("hung") && text.contains("none"), "{text}");
    }

    /// The count is the calling thread's own: another thread's submits don't move it.
    #[test]
    fn submits_are_counted_on_the_thread_that_makes_them() {
        let before = super::submits_on_this_thread();
        super::count_submit();
        super::count_submit();
        std::thread::spawn(super::count_submit)
            .join()
            .expect("the other thread counts");
        assert_eq!(super::submits_on_this_thread(), before + 2);
    }
}
