//! Video capture: displays, windows and, on Windows, Spout senders.

use std::sync::Arc;

use jstream_media::FrameSize;

use crate::{
    CaptureCursor, CursorCapture, DeviceId, GpuContext, PlatformError, PointerPosition,
    VideoSurface,
};

/// What to capture.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CaptureTarget {
    /// A whole display (Windows.Graphics.Capture `CreateForMonitor` on Windows).
    Display(DeviceId),
    /// One top-level window.
    Window(DeviceId),
    /// A Spout sender: another program's video, shared as a D3D11 texture (Windows
    /// only, ADR-0317). Its ID names the sender, which can close and come back under the
    /// same name.
    Spout(DeviceId),
}

/// How [`Capture::start_with`] starts a capture, beyond its target. The default is what
/// [`Capture::start`] does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CaptureOptions {
    /// The source the capture is for (its ID in the collection), or `None` for a capture
    /// no source owns.
    pub source: Option<String>,
    /// How the pointer is captured: drawn into the frames (the default), or sent beside
    /// them for the consumer to draw.
    pub cursor: CursorCapture,
    /// Whether the consumer reads the frames as sRGB code values already multiplied by
    /// their alpha (a Spout sender that sends premultiplied colour, ADR-0317). Then a
    /// backend that delivers GPU frames gives them a `Unorm` format rather than
    /// `UnormSrgb`, so sampling returns the code values as they are. Only the Spout
    /// receiver reads it; every other capture's alpha is ignored.
    pub premultiplied: bool,
}

impl CaptureOptions {
    /// The default options, for the source with ID `source`.
    pub fn for_source(source: impl Into<String>) -> Self {
        Self {
            source: Some(source.into()),
            ..Self::default()
        }
    }

    /// These options with the pointer captured as `cursor` says.
    #[must_use]
    pub fn with_cursor(mut self, cursor: CursorCapture) -> Self {
        self.cursor = cursor;
        self
    }

    /// These options with the frames read as premultiplied, as
    /// [`premultiplied`](Self::premultiplied) says.
    #[must_use]
    pub fn with_premultiplied(mut self, premultiplied: bool) -> Self {
        self.premultiplied = premultiplied;
        self
    }
}

/// A capture target as [`Capture::targets`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureTargetInfo {
    /// The target, to pass to [`Capture::start`].
    pub target: CaptureTarget,
    /// A human-readable name: the display's name, the window's title (on macOS, its
    /// application's name when it has no usable title), or the Spout sender's name.
    pub name: String,
    /// The current size, when the backend knows it without starting a capture.
    pub size: Option<FrameSize>,
    /// Whether this is the primary display, or the active Spout sender (the one Spout
    /// marks as the sender a receiver takes when it names none). Always `false` for
    /// windows.
    pub primary: bool,
}

/// The video-capture backend: lists what can be captured and starts captures.
///
/// Shared (`Arc<dyn Capture>`) and called from the control thread, so it is
/// `Send + Sync`.
pub trait Capture: Send + Sync {
    /// The displays, windows and Spout senders that can be captured now.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the OS refuses to enumerate them.
    fn targets(&self) -> Result<Vec<CaptureTargetInfo>, PlatformError>;

    /// Starts capturing `target`. Frames arrive on the backend's own capture thread and
    /// are read through the returned stream. Dropping the stream stops the capture.
    ///
    /// # Errors
    /// [`PlatformError::NotFound`] when the target is gone,
    /// [`PlatformError::Unsupported`] when the backend can't capture that kind of
    /// target, and [`PlatformError::Os`] when the OS refuses.
    fn start(&self, target: &CaptureTarget) -> Result<Box<dyn CaptureStream>, PlatformError>;

    /// Starts capturing `target` as `options` say: for one source, so a backend that
    /// keeps a grant per source keeps each source's apart (the ScreenCast portal's
    /// restore token, which reopens the screen or window that source was given without
    /// asking again, ADR-0060 §3). The default ignores the options and calls
    /// [`start`](Capture::start); `start` is `start_with` with the default options.
    ///
    /// # Errors
    /// As [`start`](Capture::start).
    fn start_with(
        &self,
        target: &CaptureTarget,
        options: &CaptureOptions,
    ) -> Result<Box<dyn CaptureStream>, PlatformError> {
        let _ = options;
        self.start(target)
    }

    /// Forgets what the backend keeps for `source`, such as its restore token, once the
    /// source is deleted, including what a capture of it that is still starting would
    /// keep. The default keeps nothing, so has nothing to forget. Best effort: a grant
    /// whose file can't be removed stays, and a new source given the same ID would
    /// reopen it, so call it once the source's captures have stopped.
    fn forget_source(&self, source: &str) {
        let _ = source;
    }

    /// This backend on `context`'s device: its captures deliver `VideoSurface::Gpu`
    /// frames that render samples without a CPU copy (README › GPU frames). `Ok(None)`,
    /// the default, when the backend has no GPU path; the engine then keeps this
    /// backend and its CPU frames.
    ///
    /// # Errors
    /// [`PlatformError::InvalidState`] for a context another platform opened.
    fn on_context(&self, context: &GpuContext) -> Result<Option<Arc<dyn Capture>>, PlatformError> {
        let _ = context;
        Ok(None)
    }
}

/// One running capture, read by the render thread.
///
/// The backend's capture thread writes into a single-slot "latest frame" mailbox
/// (docs/ARCHITECTURE.md#threading), and [`latest`](CaptureStream::latest) takes from it,
/// so a slow reader never queues frames: it skips to the newest. The stream moves to the
/// render thread, so it is `Send`. Dropping it stops the capture and releases its
/// resources.
pub trait CaptureStream: Send {
    /// The newest frame delivered since the last call, or `None` if there is none (the
    /// screen did not change; the render loop repeats the last frame). The frame's `pts`
    /// is on the [`MediaClock`](crate::MediaClock). Its size can change between frames,
    /// for example when a window is resized.
    ///
    /// Must not block: the render thread calls it every tick (R-RT-002).
    ///
    /// # Errors
    /// [`PlatformError::DeviceLost`] once the target is gone (a closed window, an
    /// unplugged display). After that the stream delivers nothing more.
    fn latest(&mut self) -> Result<Option<VideoSurface>, PlatformError>;

    /// Counters since the capture started.
    fn stats(&self) -> CaptureStats;

    /// The pointer as of the newest [`latest`](CaptureStream::latest) call: where it is
    /// over that frame and what it looks like, when the capture was started with
    /// [`CursorCapture::Metadata`] and the backend sends it. It can move while the screen
    /// doesn't, so a `latest` that returns no frame still updates it. The default,
    /// [`CaptureCursor::NotSent`], is for a stream that draws the pointer into its frames
    /// or doesn't capture it.
    ///
    /// Must not block, as `latest` (R-RT-002).
    fn cursor(&self) -> CaptureCursor {
        CaptureCursor::NotSent
    }

    /// Where the pointer is over the newest frame, read now, however the capture shows it
    /// ([`CursorCapture`]): drawn in, sent beside the frames or left out. It lies outside
    /// the frame while the pointer is off the target. `None` when the backend can't tell:
    /// before the first frame, while the OS won't say (a secure desktop), or for a target
    /// whose place on the screen it doesn't follow. The default is `None`.
    ///
    /// Must not block, as `latest` (R-RT-002): a backend reads the pointer and the
    /// target's bounds with calls that return at once.
    fn pointer(&self) -> Option<PointerPosition> {
        None
    }

    /// Hands back a frame [`latest`](CaptureStream::latest) returned, once the caller
    /// is done with it, so a backend that fills CPU frames can fill its memory again
    /// instead of allocating and freeing megabytes for every frame. The caller need not
    /// call it, and may hand back any surface; the default drops it.
    ///
    /// Must not block, as `latest` (R-RT-002).
    fn recycle(&mut self, surface: VideoSurface) {
        drop(surface);
    }
}

/// A capture stream's counters, reported in `stats.tick`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureStats {
    /// Frames the OS delivered to the backend.
    pub frames_captured: u64,
    /// Frames replaced in the mailbox by a newer one before
    /// [`latest`](CaptureStream::latest) took them.
    pub frames_skipped: u64,
    /// Compressed frames the stream's [`CaptureDecoder`](crate::CaptureDecoder) rejected,
    /// which are dropped. Only a video capture device in a compressed format has a
    /// decoder; every other stream reports 0.
    pub frames_undecodable: u64,
}
