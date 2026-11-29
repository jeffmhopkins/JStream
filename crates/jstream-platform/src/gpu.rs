//! Frames that stay on the GPU (README › GPU frames): the device the platform opens for
//! the engine, shared textures, and the fence staging around a submit.
//!
//! The types use `wgpu` (ADR-0004). Platform crates implement them with wgpu-hal, whose
//! `unsafe` calls they are allowed to make (R-UNSAFE-001); the engine and `jstream-render`
//! only call the safe methods here.

use std::any::Any;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use jstream_media::{FrameSize, VideoFrameInfo};

use crate::PlatformError;

/// The allocator hint every wgpu device the engine opens takes: the render device and
/// each platform's (README › GPU frames, ADR-0272).
///
/// The allocator suballocates textures and buffers from blocks of 8 MiB, growing to
/// 16 MiB (half that for memory the CPU can see). Anything larger gets memory of its own
/// that is released when it is freed, and a block a few live textures still pin holds at
/// most 16 MiB. wgpu's `MemoryUsage` hint uses blocks of up to 64 MiB, and its default up
/// to 256 MiB, so the targets of a 3D option turned off left blocks behind that the
/// textures made meanwhile kept alive. On a Radeon 780M (DX12, 1080p, `cargo xtask
/// perf3d`) the process held about 1.4 GB more after the extras went off with
/// `MemoryUsage`, and about 0.7 GB more with these. Blocks of 4 to 8 MiB held the same
/// but made small textures 50% slower to create; these make them about 20% slower.
/// Metal has no suballocator and ignores it.
pub fn memory_hints() -> wgpu::MemoryHints {
    const MIB: u64 = 1 << 20;
    wgpu::MemoryHints::Manual {
        suballocated_device_memory_block_size: 8 * MIB..16 * MIB,
    }
}

/// Which GPU a device is on, so encoders can be matched to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AdapterId {
    /// The adapter's locally unique ID (a LUID on Windows), when the OS has one.
    pub luid: Option<u64>,
    /// The PCI vendor ID, for matching encoders that don't report the LUID (AMD's
    /// encoder MFTs, per spike S1).
    pub vendor: u32,
}

/// The wgpu device the platform opened for the engine: on the **media adapter**, the
/// one that drives the captured display and that capture and encoders use, so frames
/// never cross adapters.
///
/// Clones are the same context: they share the device, the [`ContextKey`], the
/// [`SubmitLock`] and the platform's state, so the engine opens one and lends it to every
/// compositor and to the browser engine (ADR-0117 §5).
///
/// Fields drop in declaration order: the platform's own state (which may hold raw
/// objects taken from the device) goes first, before the queue, device and adapter, as
/// ARCH › GPU pipeline step 2 requires. Clones share that state, so it drops with the
/// last clone, which still holds the device then.
#[derive(Clone)]
pub struct GpuContext {
    platform: Option<Arc<dyn Any + Send + Sync>>,
    watch: Arc<OnceLock<Arc<dyn Any + Send + Sync>>>,
    queue: wgpu::Queue,
    device: wgpu::Device,
    adapter: wgpu::Adapter,
    id: AdapterId,
    key: ContextKey,
    submit: SubmitLock,
}

/// Which [`GpuContext`] something was made on: equal only for the same context.
///
/// `wgpu::Device`'s own equality compares IDs that each wgpu instance numbers from
/// zero, so devices of two instances can compare equal. A texture is only valid on its
/// own device, so code that must not sample another context's texture compares these.
#[derive(Clone)]
pub struct ContextKey(Arc<()>);

impl PartialEq for ContextKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ContextKey {}

impl fmt::Debug for ContextKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContextKey({:p})", Arc::as_ptr(&self.0))
    }
}

/// Orders the submits on a queue that [`FrameSync::stage`] is used on.
///
/// A staged wait and signal attach to the queue's **next** submit, whichever thread
/// makes it. So the thread that stages holds this lock from its first `stage` through
/// its submit, and every other thread that submits on the same queue holds it around
/// its submit. Then no other submit can come between them and take what was staged.
/// Clones share one lock; a context's is [`GpuContext::submit_lock`].
///
/// A guard is held only while recording and submitting, never across a wait for the
/// GPU.
#[derive(Clone, Default)]
pub struct SubmitLock(Arc<Mutex<()>>);

impl SubmitLock {
    /// A lock of its own, for a queue nothing else shares.
    pub fn new() -> Self {
        Self::default()
    }

    /// Holds the lock until the guard drops. It guards no data, so a lock poisoned by
    /// a panicking holder is taken as it is.
    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock if it is free now, without waiting; `None` while another holder has
    /// it.
    pub fn try_lock(&self) -> Option<MutexGuard<'_, ()>> {
        match self.0.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }
}

impl fmt::Debug for SubmitLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SubmitLock({:p})", Arc::as_ptr(&self.0))
    }
}

impl GpuContext {
    /// Bundles a device the platform opened. `platform` is the platform's own state for
    /// this device, which only that platform reads back ([`platform`](Self::platform)).
    pub fn new(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        id: AdapterId,
        platform: Option<Box<dyn Any + Send + Sync>>,
    ) -> Self {
        Self {
            platform: platform.map(Arc::from),
            watch: Arc::default(),
            queue,
            device,
            adapter,
            id,
            key: ContextKey(Arc::new(())),
            submit: SubmitLock::new(),
        }
    }

    /// The lock that orders submits on this context's queue ([`SubmitLock`]): taken by
    /// render from staging through its submit, and by any other thread around its own
    /// submit. Code that keeps a clone of the queue keeps a clone of this too.
    pub fn submit_lock(&self) -> &SubmitLock {
        &self.submit
    }

    /// The adapter.
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// The device, which `jstream-render` uses instead of creating its own.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The device's queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Which adapter this is.
    pub fn adapter_id(&self) -> AdapterId {
        self.id
    }

    /// This context's key, the same for nothing else.
    pub fn key(&self) -> ContextKey {
        self.key.clone()
    }

    /// The platform's state, if it is of type `T`. A platform uses this to recognise its
    /// own contexts; another platform's context gives `None`.
    pub fn platform<T: Any>(&self) -> Option<&T> {
        self.platform.as_deref()?.downcast_ref()
    }

    /// What watches the device for a loss, made by the first call's `init` and shared by
    /// every clone and every later call. wgpu keeps one device-lost callback and one
    /// error handler per device, so every compositor on the context shares the watch that
    /// installs them, instead of each replacing the last one's (`jstream-render`). `None`
    /// when the watch already made is not a `T`. `jstream-render` keeps what else its
    /// compositors on the device share in the same value (the pipelines they made).
    pub fn watch<T: Any + Send + Sync>(&self, init: impl FnOnce() -> T) -> Option<Arc<T>> {
        let made = self.watch.get_or_init(|| Arc::new(init()));
        Arc::clone(made).downcast().ok()
    }
}

impl fmt::Debug for GpuContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuContext")
            .field("adapter", &self.adapter.get_info().name)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The platform's GPU interop: opens the engine's device and allocates the textures it
/// shares with capture and the encoders.
///
/// Shared (`Arc<dyn GpuInterop>`), so it is `Send + Sync`.
pub trait GpuInterop: Send + Sync {
    /// Opens the wgpu device on the media adapter.
    ///
    /// When this fails, the engine falls back to a device of its own (a software adapter
    /// in tests and on headless machines, ARCH principle 7) and the CPU frame paths
    /// (ARCH › GPU pipeline step 6).
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] when the platform has no GPU interop or no suitable
    /// adapter (for example, none with NV12 textures), and [`PlatformError::Os`] when the
    /// driver refuses.
    fn open_device(&self) -> Result<GpuContext, PlatformError>;

    /// Allocates an NV12 frame of `size` that the platform's encoders and virtual
    /// camera can read, as a frame the engine writes into. It is either one native
    /// `NV12` texture ([`GpuFrame::new`]) or a two-plane frame ([`GpuFrame::planar`]): an
    /// `R8Unorm` Y texture and a half-size `Rg8Unorm` CbCr texture over the two planes
    /// of one platform surface, for a backend with no NV12 texture format (wgpu's Metal
    /// backend). Every texture has `RENDER_ATTACHMENT`. Each use is staged with
    /// [`GpuFrame::stage`]. The frame's `pts` is a placeholder; the engine sets the real
    /// one with [`GpuFrame::with_pts`] before handing it on.
    ///
    /// # Errors
    /// [`PlatformError::InvalidState`] for a context this platform didn't open,
    /// [`PlatformError::Unsupported`] for a size the adapter can't allocate, and
    /// [`PlatformError::Os`] when the driver refuses.
    fn encode_target(
        &self,
        context: &GpuContext,
        size: FrameSize,
    ) -> Result<GpuFrame, PlatformError>;
}

/// The platform's hold on a shared texture's synchronisation. Each
/// [`stage`](FrameSync::stage) is one use.
///
/// The rules for implementations (README › GPU frames):
/// - [`stage`](FrameSync::stage) stages a wait for the value that makes the texture ready
///   and a signal for the value that releases it, around the queue's next submit.
/// - A hold that is dropped without being staged releases its texture at once, since no
///   GPU work references it.
/// - An implementation that holds raw driver objects also holds a `wgpu::Device` clone,
///   dropped after them, so the driver can't be unloaded first.
pub trait FrameSync: Send + Sync + fmt::Debug {
    /// Stages this frame's wait and signal around the next submit on `queue`. Called by
    /// the engine for every frame that submit reads or writes, before submitting. Each
    /// call is one use: an encode target written every tick is staged every tick.
    ///
    /// Stage right before a submit that will happen. The staged wait and signal attach to
    /// the queue's next submit, whichever it is, so a submit that is skipped or fails
    /// validation moves them to the one after. Whichever thread makes that submit takes
    /// them, so on a context's queue the caller holds the context's [`SubmitLock`] from
    /// the first stage through the submit.
    ///
    /// That submit must end by transitioning the texture (both plane textures of a
    /// two-plane frame) to `wgpu::TextureUses::PRESENT`
    /// (`CommandEncoder::transition_resources`): on D3D12 that is the `COMMON` state the
    /// platform's other APIs expect a shared texture in.
    ///
    /// # Errors
    /// [`PlatformError::InvalidState`] for a queue of another device or backend, and
    /// [`PlatformError::Os`] when the driver refuses.
    fn stage(&self, queue: &wgpu::Queue) -> Result<(), PlatformError>;

    /// The implementation, for the platform that made the hold to recognise its own, as
    /// [`GpuContext::platform`] does for contexts: an encoder reading a frame on the
    /// platform's other API finds the texture's raw objects through it. `None`, the
    /// default, for a hold no platform reads back.
    fn platform(&self) -> Option<&dyn Any> {
        None
    }
}

/// A frame in a texture shared with the platform: what capture delivers on the GPU path,
/// and what the encoders and virtual camera take (`VideoSurface::Gpu`).
///
/// A frame is one texture ([`new`](Self::new)), or an NV12 frame as two plane textures
/// over one platform surface ([`planar`](Self::planar)), which only encode targets are.
///
/// Clones share the textures and the [`FrameSync`] hold. Two frames are equal when they
/// are the same textures (both planes of a two-plane frame) and hold, with the same info.
#[derive(Clone, Debug)]
pub struct GpuFrame {
    // The hold drops before the textures: they may keep the device (and its driver)
    // alive for the hold's raw objects.
    sync: Arc<dyn FrameSync>,
    texture: wgpu::Texture,
    /// The CbCr plane of a two-plane frame, whose Y plane is `texture`.
    chroma: Option<wgpu::Texture>,
    info: VideoFrameInfo,
}

impl GpuFrame {
    /// A frame in `texture`, described by `info`, with the platform's `sync` hold.
    pub fn new(texture: wgpu::Texture, info: VideoFrameInfo, sync: Arc<dyn FrameSync>) -> Self {
        Self {
            sync,
            texture,
            chroma: None,
            info,
        }
    }

    /// A two-plane NV12 frame: `y`, the Y plane (`R8Unorm`, the frame's size), and `uv`,
    /// the interleaved CbCr plane (`Rg8Unorm`, half the size on each side), two textures
    /// over the planes of one platform surface with the one `sync` hold. This is an
    /// encode target on a backend with no NV12 texture format (wgpu's Metal backend);
    /// `jstream-render` checks the formats and sizes when it renders into one.
    pub fn planar(
        y: wgpu::Texture,
        uv: wgpu::Texture,
        info: VideoFrameInfo,
        sync: Arc<dyn FrameSync>,
    ) -> Self {
        Self {
            sync,
            texture: y,
            chroma: Some(uv),
            info,
        }
    }

    /// The texture; for a two-plane frame, its Y plane. Code that may be given a
    /// two-plane frame asks [`planes`](Self::planes) first.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// The Y and CbCr textures of a two-plane frame ([`planar`](Self::planar)); `None`
    /// for a frame in one texture.
    pub fn planes(&self) -> Option<(&wgpu::Texture, &wgpu::Texture)> {
        self.chroma.as_ref().map(|uv| (&self.texture, uv))
    }

    /// Size, pixel format, colour and presentation time.
    pub fn info(&self) -> &VideoFrameInfo {
        &self.info
    }

    /// The same frame with another presentation time.
    pub fn with_pts(mut self, pts: jstream_media::MediaTime) -> Self {
        self.info.pts = pts;
        self
    }

    /// The platform's synchronisation hold, for implementations that recognise their own.
    pub fn sync(&self) -> &Arc<dyn FrameSync> {
        &self.sync
    }

    /// Stages this frame's wait and signal around the next submit on `queue`
    /// ([`FrameSync::stage`]).
    ///
    /// # Errors
    /// As for [`FrameSync::stage`].
    pub fn stage(&self, queue: &wgpu::Queue) -> Result<(), PlatformError> {
        self.sync.stage(queue)
    }
}

impl PartialEq for GpuFrame {
    fn eq(&self, other: &Self) -> bool {
        self.texture == other.texture
            && self.chroma == other.chroma
            // The data pointers only: the same hold behind two vtables is still one hold.
            && std::ptr::addr_eq(Arc::as_ptr(&self.sync), Arc::as_ptr(&other.sync))
            && self.info == other.info
    }
}

impl Eq for GpuFrame {}
