//! The Spout receiver (ADR-0317): the sender list that `Capture::targets` reports, and
//! one stream per received sender, on the GPU path.
//!
//! A stream's thread polls the sender's shared memory, opens its texture on the
//! context's D3D11 device by its share handle, and copies each frame on the GPU into the
//! stream's ring of shared textures (`gpu::CaptureRing`), as WGC's GPU path does. No
//! pixel goes through the CPU.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jstream_platform::mailbox::Mailbox;
use jstream_platform::media::FrameSize;
use jstream_platform::{CaptureStats, CaptureStream, MediaClock, PlatformError, VideoSurface};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::Threading::{
    OpenMutexW, OpenSemaphoreW, ReleaseMutex, ReleaseSemaphore, SEMAPHORE_MODIFY_STATE,
    SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{HRESULT, HSTRING, Interface};

use super::{Layout, SenderInfo, names, slot_name};
use crate::QpcClock;
use crate::com::OsResult;
use crate::gpu::{CaptureGpu, CaptureRing, RingFormat};

/// How long a receiver waits for a lock the sender holds, as Spout's receivers do: four
/// frames at 60 fps.
const LOCK_MS: u32 = 67;

/// The poll interval of a sender with a frame counter: only a new frame is copied, so it
/// can be short.
const POLL_COUNTED: Duration = Duration::from_millis(2);

/// The poll interval of a sender without one: every poll copies, at about 120 a second,
/// so a 60 fps sender's frames are picked up within half a frame.
const POLL_UNCOUNTED: Duration = Duration::from_millis(8);

/// How long the sender's texture may fail to open before the stream fails: a sender that
/// resizes releases its old texture before it writes the new handle, so one poll can find
/// a handle that no longer opens.
const OPEN_GRACE: Duration = Duration::from_secs(1);

/// One sender as the list reports it.
pub(crate) struct Sender {
    /// Its name, decoded from the ANSI code page.
    pub(crate) name: String,
    /// Its texture's size, `None` before it has one.
    pub(crate) size: Option<FrameSize>,
    /// Whether it is the active sender.
    pub(crate) active: bool,
}

/// The running senders, in the list's order. A name whose shared memory is gone (a sender
/// that crashed without taking its name off the list) is left out. No list is no senders.
///
/// # Errors
/// [`PlatformError::Os`] when a mapping that exists can't be read.
pub(crate) fn senders() -> Result<Vec<Sender>, PlatformError> {
    let Some(list) = Mapping::open("SpoutSenderNames")? else {
        return Ok(Vec::new());
    };
    // The list is only a picker's: read it under its lock when the lock comes, else as it
    // is, since a torn name just fails to open below.
    let listed: Vec<String> = {
        let _lock = Lock::take("SpoutSenderNames_mutex");
        names(list.bytes()).into_iter().map(decode).collect()
    };
    let active = Mapping::open("ActiveSenderName")?
        .and_then(|m| slot_name(m.bytes()).map(decode))
        .unwrap_or_default();
    let mut senders = Vec::with_capacity(listed.len());
    for name in listed {
        let Read::Info(info) = read_info(&name)? else {
            continue;
        };
        senders.push(Sender {
            active: name == active,
            size: info
                .has_texture()
                .then(|| FrameSize::new(info.width, info.height).ok())
                .flatten(),
            name,
        });
    }
    Ok(senders)
}

/// A sender name's bytes, in the ANSI code page as Spout writes them (its objects are
/// created with the `A` calls), decoded to text; the `W` calls given this text open the
/// same objects.
fn decode(bytes: &[u8]) -> String {
    let mut wide = vec![0u16; bytes.len()];
    // SAFETY: both slices are valid for their lengths; the call writes at most
    // `wide.len()` units and returns how many.
    let n = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        )
    };
    match usize::try_from(n) {
        Ok(n) if n > 0 => String::from_utf16_lossy(&wide[..n]),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// What reading a sender's shared memory found.
enum Read {
    Info(SenderInfo),
    /// The sender is gone: its shared memory isn't there.
    Gone,
    /// The sender held its lock past [`LOCK_MS`]; try again on the next poll.
    Busy,
}

/// Reads the sender's `SharedTextureInfo` under its lock.
fn read_info(name: &str) -> Result<Read, PlatformError> {
    // Opened and closed on each read, as Spout's receivers do: a mapping held open would
    // outlive the sender and keep its stale entry alive for every other receiver.
    let Some(mapping) = Mapping::open(name)? else {
        return Ok(Read::Gone);
    };
    let lock = Lock::take(&format!("{name}_mutex"));
    if matches!(lock, Lock::TimedOut) {
        return Ok(Read::Busy);
    }
    Ok(SenderInfo::read(mapping.bytes()).map_or(Read::Gone, Read::Info))
}

/// A file mapping opened read-only and mapped whole.
struct Mapping {
    /// Held while the view is mapped.
    _handle: Handle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl Mapping {
    /// The mapping named `name`, `None` when there is none.
    fn open(name: &str) -> Result<Option<Self>, PlatformError> {
        // SAFETY: plain call; the name is a valid wide string for its duration.
        let Ok(handle) =
            (unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name)) })
        else {
            // Not found, or not ours to read: either way not a sender this process sees.
            return Ok(None);
        };
        let handle = Handle(handle);
        // SAFETY: `handle` is a live section handle; 0 maps the whole section.
        let view = unsafe { MapViewOfFile(handle.0, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            return Err(PlatformError::Os {
                call: "MapViewOfFile (Spout)",
                code: None,
                message: windows::core::Error::from_thread().message(),
            });
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: `view` is a live mapping in this process; `info` is writable for its
        // size.
        let got = unsafe {
            VirtualQuery(
                Some(view.Value.cast_const()),
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        let mapping = Self {
            _handle: handle,
            view,
            len: if got == 0 { 0 } else { info.RegionSize },
        };
        Ok(Some(mapping))
    }

    /// The mapped bytes. Another process writes them: a read can be torn, so callers read
    /// under the sender's lock, and every layout read from them is plain bytes.
    fn bytes(&self) -> &[u8] {
        // SAFETY: the view is `len` readable bytes (the region `VirtualQuery` reported,
        // which a read-only view of the section spans), mapped until `self` drops. `u8`
        // has no invalid values, so the other process writing them is sound to read.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast::<u8>(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: unmapped exactly once, before the handle closes; no `bytes()` borrow
        // outlives `self`.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
        // The handle closes after this, as its field drops.
    }
}

/// Closes a handle on drop.
struct Handle(HANDLE);

// SAFETY: a handle names a kernel object; waiting on it and closing it from any thread is
// sound (a mutex is only released on the thread that took it, which `Lock` keeps to).
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// A named mutex taken for as long as it lives.
enum Lock {
    /// Taken (or abandoned by a holder that exited, which hands it over all the same).
    Held(Handle),
    /// No such mutex: nothing to order with (a Spout 1 sender), so go ahead.
    Absent,
    /// Its holder kept it past [`LOCK_MS`].
    TimedOut,
}

impl Lock {
    fn take(name: &str) -> Self {
        // SAFETY: plain call; the name is a valid wide string for its duration.
        let Ok(handle) =
            (unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(name)) })
        else {
            return Self::Absent;
        };
        let handle = Handle(handle);
        if waited(&handle, LOCK_MS) {
            Self::Held(handle)
        } else {
            Self::TimedOut
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if let Self::Held(handle) = self {
            // SAFETY: this thread owns the mutex (the wait in `take` gave it): a `Lock`
            // lives only inside the function that took it, so it is released on the
            // thread that took it.
            unsafe {
                let _ = ReleaseMutex(handle.0);
            }
        }
    }
}

/// Waits up to `ms` for `handle`; whether it was taken.
fn waited(handle: &Handle, ms: u32) -> bool {
    // SAFETY: plain call on a live handle.
    let result: WAIT_EVENT = unsafe { WaitForSingleObject(handle.0, ms) };
    result == WAIT_OBJECT_0 || result == WAIT_ABANDONED
}

/// What the stream's thread and the stream share.
struct Shared {
    mailbox: Mailbox<VideoSurface>,
    /// Set once, by the first failure: the sender closed, or a copy failed.
    failure: OnceLock<PlatformError>,
    captured: AtomicU64,
    /// Frames replaced in the mailbox, plus frames dropped because every slot of the ring
    /// was held.
    skipped: AtomicU64,
    /// Asks the thread to end.
    stop: AtomicBool,
}

/// One received sender: its thread polls and copies, and `latest` takes from its mailbox.
pub(crate) struct SpoutStream {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl SpoutStream {
    /// Starts receiving the sender `name` on `gpu`'s device.
    ///
    /// # Errors
    /// [`PlatformError::NotFound`] when no sender has that name now, and
    /// [`PlatformError::Os`] when the receiving thread can't start.
    ///
    /// With `premultiplied`, its frames are `Unorm` rather than `UnormSrgb`, for a
    /// consumer that reads the sender's colour as already multiplied by its alpha.
    pub(crate) fn start(
        name: &str,
        gpu: &CaptureGpu,
        premultiplied: bool,
    ) -> Result<Self, PlatformError> {
        if matches!(read_info(name)?, Read::Gone) {
            return Err(PlatformError::NotFound {
                kind: "Spout sender",
                id: name.to_owned(),
            });
        }
        let shared = Arc::new(Shared {
            mailbox: Mailbox::new(),
            failure: OnceLock::new(),
            captured: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let mut receiver = Receiver {
            name: name.to_owned(),
            device: gpu.d3d11()?,
            gpu: gpu.clone(),
            clock: QpcClock::new()?,
            shared: Arc::clone(&shared),
            texture: None,
            access: None,
            count: None,
            ring: None,
            srgb: !premultiplied,
            failing_since: None,
        };
        let on_thread = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("jstream-spout".into())
            .spawn(move || {
                // Nothing may unwind out of the thread unnoticed (R-UNSAFE-005): a panic
                // ends the stream as a failure.
                let ran = catch_unwind(AssertUnwindSafe(|| receiver.run()));
                if ran.is_err() {
                    let _ = on_thread.failure.set(PlatformError::InvalidState {
                        what: "Spout receiver",
                        state: "the receiving thread panicked",
                    });
                }
            })
            .map_err(|e| PlatformError::Os {
                call: "std::thread::spawn (Spout receiver)",
                code: None,
                message: e.to_string(),
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }
}

impl CaptureStream for SpoutStream {
    /// Never blocks: a swap of the mailbox's pointer, and a read of the failure cell.
    fn latest(&mut self) -> Result<Option<VideoSurface>, PlatformError> {
        if let Some(e) = self.shared.failure.get() {
            return Err(e.clone());
        }
        Ok(self.shared.mailbox.take())
    }

    fn stats(&self) -> CaptureStats {
        CaptureStats {
            frames_captured: self.shared.captured.load(Ordering::Relaxed),
            frames_skipped: self.shared.skipped.load(Ordering::Relaxed),
            frames_undecodable: 0,
        }
    }
}

impl Drop for SpoutStream {
    /// Waits for the thread to end, at most one poll and one lock wait, so its texture,
    /// ring and handles are released on this thread's watch.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
        // A frame no one took holds a slot's texture and the GPU context's device.
        drop(self.shared.mailbox.take());
    }
}

/// The sender's texture, opened on the context's device.
struct Opened {
    /// The share handle it was opened from.
    handle: u32,
    texture: ID3D11Texture2D,
    size: FrameSize,
    format: RingFormat,
    /// The texture's keyed mutex, when it has one: then it orders access, not the
    /// sender's named mutex.
    keyed: Option<IDXGIKeyedMutex>,
}

/// The receiving thread's state.
struct Receiver {
    name: String,
    device: ID3D11Device,
    gpu: CaptureGpu,
    clock: QpcClock,
    shared: Arc<Shared>,
    texture: Option<Opened>,
    /// The sender's access mutex, once opened.
    access: Option<Handle>,
    /// The sender's frame counter and the count last copied, once opened.
    count: Option<(Handle, i32)>,
    ring: Option<CaptureRing>,
    /// Whether the ring's slots are `UnormSrgb` (`Unorm` for premultiplied frames).
    srgb: bool,
    /// When the texture first failed to open, while it keeps failing.
    failing_since: Option<Instant>,
}

impl Receiver {
    fn run(&mut self) {
        while !self.shared.stop.load(Ordering::Relaxed) {
            if let Err(e) = self.poll() {
                let _ = self.shared.failure.set(e);
                return;
            }
            let interval = if self.count.is_some() {
                POLL_COUNTED
            } else {
                POLL_UNCOUNTED
            };
            std::thread::park_timeout(interval);
        }
    }

    /// One poll: reads the sender's info, opens a new texture, and copies a new frame.
    fn poll(&mut self) -> Result<(), PlatformError> {
        let info = match read_info(&self.name)? {
            Read::Info(info) => info,
            Read::Busy => return Ok(()),
            Read::Gone => {
                return Err(PlatformError::DeviceLost {
                    what: format!("Spout sender {}", self.name),
                    reason: "the sender closed".into(),
                });
            }
        };
        if !info.has_texture() {
            return Ok(());
        }
        if self
            .texture
            .as_ref()
            .is_none_or(|t| t.handle != info.handle)
        {
            self.texture = None;
            match self.open(&info) {
                Ok(opened) => {
                    self.failing_since = None;
                    self.texture = Some(opened);
                    // Opened again for each texture: a sender that turns frame counting
                    // or its mutex on (or restarts) makes them then.
                    self.access = open_named(&format!("{}_SpoutAccessMutex", self.name), false);
                    self.count =
                        open_named(&format!("{}_Count_Semaphore", self.name), true).map(|h| (h, 0));
                }
                Err(e) => {
                    let since = *self.failing_since.get_or_insert_with(Instant::now);
                    return if since.elapsed() < OPEN_GRACE {
                        Ok(())
                    } else {
                        Err(e)
                    };
                }
            }
        }
        let Some(count) = self.new_frame() else {
            return Ok(());
        };
        let Some(opened) = &self.texture else {
            return Ok(());
        };
        let Some(_access) = Access::take(opened, self.access.as_ref()) else {
            return Ok(());
        };
        let wanted = (opened.format, self.srgb);
        if self.ring.as_ref().is_none_or(|r| r.format() != wanted) {
            self.ring = Some(self.gpu.ring_of(opened.format, self.srgb)?);
        }
        let Some(ring) = self.ring.as_mut() else {
            return Ok(());
        };
        let pts = self.clock.now();
        // The copy is queued and flushed under the sender's lock, as Spout's receivers do.
        let copied = ring.copy(&opened.texture, opened.size, pts)?;
        // Counted as copied only now: a poll that found the sender's lock held copies the
        // same frame on the next one.
        if let (Some((_, last)), Some(count)) = (&mut self.count, count) {
            *last = count;
        }
        match copied {
            Some(frame) => {
                self.shared.captured.fetch_add(1, Ordering::Relaxed);
                if self.shared.mailbox.put(VideoSurface::Gpu(frame)).is_some() {
                    self.shared.skipped.fetch_add(1, Ordering::Relaxed);
                }
            }
            None => {
                self.shared.skipped.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// Opens the sender's texture from its share handle.
    fn open(&self, info: &SenderInfo) -> Result<Opened, PlatformError> {
        let handle = HANDLE(info.handle_value() as *mut c_void);
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: `OpenSharedResource` takes any handle value: one that names no shared
        // resource fails, which is checked. `texture` is a valid out-pointer.
        unsafe { self.device.OpenSharedResource(handle, &mut texture) }
            .os("ID3D11Device::OpenSharedResource (Spout)")?;
        let texture = texture.ok_or_else(|| PlatformError::Os {
            call: "ID3D11Device::OpenSharedResource",
            code: None,
            message: "returned no texture".into(),
        })?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: plain COM call on a live texture; `desc` is a valid out-pointer.
        unsafe { texture.GetDesc(&mut desc) };
        let format = match Layout::of_dxgi(desc.Format.0.cast_unsigned()) {
            Some(Layout::Bgra) => RingFormat::Bgra,
            Some(Layout::Rgba) => RingFormat::Rgba,
            None => {
                return Err(PlatformError::Unsupported {
                    what: format!(
                        "Spout sender {}'s texture format (DXGI_FORMAT {}); JStream receives \
                         8-bit BGRA and RGBA",
                        self.name, desc.Format.0
                    ),
                });
            }
        };
        let size =
            FrameSize::new(desc.Width, desc.Height).map_err(|_| PlatformError::Unsupported {
                what: format!(
                    "Spout sender {}'s {}x{} texture",
                    self.name, desc.Width, desc.Height
                ),
            })?;
        let keyed = (desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0.cast_unsigned() != 0)
            .then(|| texture.cast::<IDXGIKeyedMutex>().ok())
            .flatten();
        Ok(Opened {
            handle: info.handle,
            texture,
            size,
            format,
            keyed,
        })
    }

    /// Whether the sender has a frame not copied yet: `Some` with its count (`None`
    /// without a frame counter, which is always a new frame), `None` when it hasn't.
    #[expect(
        clippy::option_option,
        reason = "no new frame, or a new frame with or without its count"
    )]
    fn new_frame(&self) -> Option<Option<i32>> {
        let Some((semaphore, last)) = &self.count else {
            return Some(None);
        };
        // Take one and give it back: the count before the give is the sender's.
        if !waited(semaphore, 0) {
            return Some(None);
        }
        let mut count = 0i32;
        // SAFETY: plain call on a live semaphore handle; `count` is a valid out-pointer.
        if unsafe { ReleaseSemaphore(semaphore.0, 1, Some(&mut count)) }.is_err() {
            return Some(None);
        }
        // A count of 0 is a sender that doesn't count, or hasn't sent its first counted
        // frame (the semaphore starts at 1, and taking one reads one less): copied on
        // every poll, as Spout's own receivers do.
        if count != 0 && count == *last {
            return None;
        }
        Some(Some(count))
    }
}

// SAFETY: the D3D11 device is the context's, created multithread-protected; the texture
// and keyed mutex are free-threaded COM objects; handles are kernel objects; the ring is
// `Send`. The receiver moves to its thread once and is used only there.
unsafe impl Send for Receiver {}

/// Opens the sender's named mutex (`semaphore` false) or semaphore, `None` when it has
/// none.
fn open_named(name: &str, semaphore: bool) -> Option<Handle> {
    let name = HSTRING::from(name);
    // SAFETY: plain calls; the name is a valid wide string for their duration.
    let opened = unsafe {
        if semaphore {
            OpenSemaphoreW(
                SYNCHRONIZATION_SYNCHRONIZE | SEMAPHORE_MODIFY_STATE,
                false,
                &name,
            )
        } else {
            OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name)
        }
    };
    opened.ok().map(Handle)
}

/// Access to the sender's texture, for as long as it lives.
enum Access<'a> {
    Keyed(&'a IDXGIKeyedMutex),
    Named(&'a Handle),
    Free,
}

impl<'a> Access<'a> {
    /// Takes the texture's keyed mutex, else the sender's access mutex, else nothing (a
    /// sender without one). `None` when the sender held it past [`LOCK_MS`].
    fn take(opened: &'a Opened, access: Option<&'a Handle>) -> Option<Self> {
        if let Some(keyed) = &opened.keyed {
            // The raw call, since its wait timeout is a success code (`WAIT_TIMEOUT`)
            // that the wrapper's `Result` would read as taken.
            // SAFETY: plain COM call through the live interface's own vtable.
            let hr: HRESULT = unsafe {
                (Interface::vtable(keyed).AcquireSync)(Interface::as_raw(keyed), 0, LOCK_MS)
            };
            return (hr.is_ok()
                && hr.0.cast_unsigned() != WAIT_TIMEOUT.0
                && hr.0 != WAIT_ABANDONED.0.cast_signed())
            .then_some(Self::Keyed(keyed));
        }
        match access {
            Some(handle) => waited(handle, LOCK_MS).then_some(Self::Named(handle)),
            None => Some(Self::Free),
        }
    }
}

impl Drop for Access<'_> {
    fn drop(&mut self) {
        match self {
            // SAFETY: plain COM call; this thread took key 0 in `take`.
            Self::Keyed(keyed) => unsafe {
                let _ = keyed.ReleaseSync(0);
            },
            // SAFETY: this thread owns the mutex: the wait in `take` gave it.
            Self::Named(handle) => unsafe {
                let _ = ReleaseMutex(handle.0);
            },
            Self::Free => {}
        }
    }
}

#[cfg(all(test, feature = "hw-tests"))]
mod hw_tests;
