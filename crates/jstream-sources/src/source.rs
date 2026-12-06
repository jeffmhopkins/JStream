//! The `Source` and `SourceKind` seams, and what a source is created with.

use crate::{AudioScopes, CaptureSpec, MediaAudio, SourceError};
use jstream_browser::BrowserBackend;
use jstream_media::{AudioFormat, FrameSize, MediaTime, Rounding, Timebase, VideoFrame};
use jstream_platform::{AudioInputHandler, AudioStream, GpuFrame, MediaDecoders};
use jstream_protocol::{AssetRoot, KindDescriptor, Reference, Settings, not_a_reference};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A running source: something that produces video frames on request.
///
/// Sources are created by their [`SourceKind`] from a complete, already validated
/// settings map. Creating one may block (an image is read and decoded then), so it never
/// happens on a real-time thread. Asking for a frame doesn't block on I/O or allocate
/// for the built-in kinds (apart from a still image whose frame no one holds any more,
/// which reads its file again: [`Source::still`]), and frames are handed out as shared
/// [`Arc`]s, so the render thread can hold one past the next update. Most make their
/// frames when created or updated; a `media` file decodes them ahead on a thread of its
/// own and hands each over under a short lock; a source whose frames follow something
/// live (the `waveform`, `spectrum` and `chat_message` kinds) draws them in its
/// [`Painter`] instead, and `frame` hands out the one painted last. An animated image, a media file
/// and a page that paints on the CPU have a painter that draws nothing, so a host can
/// take their new frames from it without the source.
pub trait Source: Send {
    /// The frame to show at `at`, the time since the source started on the media clock.
    /// A time before the start shows the
    /// first frame.
    ///
    /// # Errors
    /// Whatever stops the source from producing a frame. The built-in kinds' errors
    /// surface when they are created, apart from a `media` file that fails to decode
    /// partway, which fails here from then on.
    fn frame(&mut self, at: MediaTime) -> Result<Arc<VideoFrame>, SourceError>;

    /// When the frame shown at `at` is next replaced, on the same clock as
    /// [`frame`](Self::frame). `None` means it never changes again (a still image, a
    /// colour, or an animation that has finished its loops).
    fn next_change(&self, at: MediaTime) -> Option<MediaTime>;

    /// The program mix shows the source again at `at`, on the same clock as
    /// [`frame`](Self::frame): it reaches the source after plans that didn't. A kind that
    /// restarts when it is shown (a media file's `restart_on_show`) restarts here; the
    /// default does nothing.
    fn show(&mut self, at: MediaTime) {
        let _ = at;
    }

    /// The program may show the source next (it is on a warm scene), and
    /// no mix draws it now: a kind that restarts when it is shown gets ready to, so
    /// [`show`](Self::show) starts nothing. A media file with `restart_on_show` goes to
    /// its start and holds its first frame there. The default does nothing.
    fn cue(&mut self) {}

    /// A mix other than the program draws the source again after [`cue`](Self::cue),
    /// at `at`: one held at its show position plays on from there, as [`show`](Self::show)
    /// would play it, without starting it again. The default does nothing.
    fn uncue(&mut self, at: MediaTime) {
        let _ = at;
    }

    /// Starts the source again from its beginning at `at`, on the same clock as
    /// [`frame`](Self::frame), whatever its `restart_on_show` (`source.restart`):
    /// a `browser` page loads again and a `media` file plays from its start.
    /// The default does nothing, for a kind with nothing to restart.
    fn restart(&mut self, at: MediaTime) {
        let _ = at;
    }

    /// Whether the source counts from its time zero and starts again by counting from a
    /// new one: a `timer`. The engine restarts such a source itself, for a
    /// show, a `source.restart` and a `source.seek`, by moving its time zero, so a build
    /// that keeps its time ([`SourceKind::keeps_time`]) keeps the restart too. It calls
    /// neither [`restart`](Self::restart) nor [`seek`](Self::seek) for one, and calls
    /// [`show`](Self::show) only after the zero has moved, at the new zero, so a kind
    /// like this leaves `show` as the default. `false`, the default.
    fn counts_from_zero(&self) -> bool {
        false
    }

    /// How long one play of the source lasts, for a kind with a length: a `media` file
    /// whose container says, or once a play has reached its end (`SourceSize`'s
    /// `duration_ms`). `None`, the default, for every other kind.
    fn duration(&self) -> Option<MediaTime> {
        None
    }

    /// Plays the source on from `to` into its timeline at `at`, on the same clock as
    /// [`frame`](Self::frame) (`source.seek`): a `media` file goes there and plays on.
    /// The default starts it again as [`restart`](Self::restart) does, for a kind with
    /// nothing to seek: where it can't go to a point, it starts over.
    fn seek(&mut self, at: MediaTime, to: MediaTime) {
        let _ = to;
        self.restart(at);
    }

    /// Whether any mix draws the source now: the program, a video mix or a preview.
    /// The engine says so when it changes. A kind that costs something to keep
    /// drawing (a `browser` page) can rest while it isn't drawn; the default does
    /// nothing. A source starts drawn.
    fn set_drawn(&mut self, drawn: bool) {
        let _ = drawn;
    }

    /// The source's sound, for the engine to mix while the program shows the source: a
    /// `media` file's audio, decoded on the media clock. `None`, the default, for a kind
    /// without such sound. A kind whose audio plays whether or not it is shown (a
    /// `browser` page) gives it through [`audio`](Self::audio) instead.
    fn sound(&self) -> Option<MediaAudio> {
        None
    }

    /// Applies a new settings map. Only parameters marked `live` in the kind's
    /// descriptor may differ from the ones the source runs with; check
    /// [`needs_restart`](crate::needs_restart) first and create a new source otherwise.
    ///
    /// # Errors
    /// [`SourceError::NotLive`] when a non-live parameter changed, and
    /// [`SourceError::Setting`] when a value doesn't have its descriptor's type.
    fn update(&mut self, settings: &Settings) -> Result<(), SourceError>;

    /// Asks the source to draw its frames `density` times as many pixels each way as its
    /// own size, so an item that shows it enlarged stays sharp.
    /// Returns that own size, the
    /// size its frames are placed at whatever their pixels, for a kind that draws at a
    /// density; `None`, the default, for a kind whose frames are their own size whatever
    /// is asked. Drawing again can take as long as an update. The `text` kind draws at
    /// densities from 1 to [`MAX_DENSITY`](crate::MAX_DENSITY), lower when
    /// the frame would hold more than a 4K canvas's pixels or be over its
    /// limits.
    fn set_density(&mut self, density: f32) -> Option<FrameSize> {
        let _ = density;
        None
    }

    /// What the platform captures for this source, for a `display` or `window` source;
    /// `None`, the default, for a source that makes its own frames. A capture source's
    /// frames come from the platform's capture backend on the engine's render thread,
    /// so its [`frame`](Self::frame) is [`SourceError::Captured`].
    fn capture(&self) -> Option<&CaptureSpec> {
        None
    }

    /// Whether the pointer shows in this source's [`capture`](Self::capture): its
    /// `show_cursor` setting. `true`, the default, for every other source.
    fn show_cursor(&self) -> bool {
        true
    }

    /// What draws this source's frames ahead of [`frame`](Self::frame), for a source
    /// whose frames follow something live; `None` (the default) for one whose frames are
    /// made on create and update.
    fn painter(&self) -> Option<Arc<dyn Painter>> {
        None
    }

    /// The source's one frame as a [`Still`](crate::Still), for a source that shows a single frame
    /// it can make again (a still image): a host that holds the still's frame
    /// only while it needs the pixels lets them be freed, and [`frame`](Self::frame)
    /// then reads the file again. `None` (the default) for every other source.
    fn still(&self) -> Option<Arc<crate::Still>> {
        None
    }

    /// The source's frame as a texture on the engine's GPU device, for kinds whose
    /// frames never reach the CPU (`browser`): when it is `Some`, it is what
    /// the source shows, and [`frame`](Self::frame) is only a transparent stand-in of
    /// the same size. `None` (the default, and a GPU source before its first frame)
    /// means [`frame`](Self::frame) is the source's picture.
    fn gpu_frame(&mut self) -> Option<GpuFrame> {
        None
    }

    /// Adds what this source knows of its own settings to its kind's `descriptor`, for
    /// `kind.describe` with a `source_id`: a `model`'s
    /// `animation` names the animations its file holds. The default adds nothing.
    fn describe(&self, descriptor: &mut KindDescriptor) {
        let _ = descriptor;
    }

    /// The 3D model this source shows, for the `model` kind: when it is
    /// `Some`, the engine draws the model where an item places the source, and
    /// [`frame`](Self::frame) is only a transparent stand-in of the model's size. `None`
    /// (the default) for every other kind, and for a model with nothing to draw.
    fn model(&self) -> Option<ShownModel> {
        None
    }

    /// Whether the source has no picture of its own: a `media` or `image` source with no
    /// file chosen yet, or a media file with only audio. Its [`frame`](Self::frame) is
    /// a transparent pixel, which is no size to place or scale an item by, so the
    /// engine reports the source with no size. `false`, the default.
    fn blank(&self) -> bool {
        false
    }

    /// What of its file the source loaded but doesn't show, said for a person to read
    /// ("cameras and lights are not drawn"), so a partial load isn't silent.
    /// `None` (the default) when it shows the whole file, and for every kind without one.
    fn warning(&self) -> Option<String> {
        None
    }

    /// Why the running source shows nothing now, though it started: a web page that
    /// didn't load, a media file that stopped decoding partway. Said for a person to read,
    /// naming what failed and what to do, as a failed start's [`SourceError`] is.
    /// `None` (the default) while it shows what it should.
    fn failure(&self) -> Option<String> {
        None
    }

    /// The light this source puts where an item places it, for
    /// the `light` kind, whose [`frame`](Self::frame) is a transparent pixel. `None`
    /// (the default) for every other kind.
    fn light(&self) -> Option<crate::ShownLight> {
        None
    }

    /// The reflection probe this source puts where an item places it, for the
    /// `reflection_probe` kind, whose [`frame`](Self::frame) is a transparent pixel. `None`
    /// (the default) for every other kind.
    fn probe(&self) -> Option<crate::ShownProbe> {
        None
    }

    /// The source's own audio, for kinds that produce sound as well as frames
    /// (`browser`), which the engine records into a mixer input as it records a device.
    /// `None` (the default) means the source has none. The same source returns the same
    /// audio for as long as it runs.
    fn audio(&self) -> Option<Arc<dyn SourceAudio>> {
        None
    }

    /// Whether the source's page is granted the page API: a `browser` source
    /// with `page_api` on. Only such a source is handed [`page_view`](Self::page_view)
    /// and [`page_clock`](Self::page_clock). `false`, the default, for every other.
    fn page_api(&self) -> bool {
        false
    }

    /// What the source's page may see changed, or may have: the engine calls this after
    /// every change that could matter (a switch, an edit, a shared value), and the
    /// source sends its page only what changed and its grant covers, at most once per
    /// page frame. Returns when, on the media clock, it has an
    /// update still to send, so the engine calls again by then. The default does
    /// nothing and returns `None`.
    fn page_view(&mut self, view: &crate::PageView<'_>) -> Option<MediaTime> {
        let _ = view;
        None
    }

    /// The engine looks at the source at `now` on the media clock (the animation
    /// clock): a granted page is sent a clock anchor when one is due, with whatever
    /// else is waiting once a page frame has passed. The default does nothing.
    fn page_clock(&mut self, now: MediaTime) {
        let _ = now;
    }
}

/// A `model` source's picture ([`Source::model`]): the model, built off the render
/// thread, and how it is lit. A new [`Model::version`](jstream_media::model::Model::version)
/// is a new model to upload; the same version is the same one.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownModel {
    /// The model.
    pub model: Arc<jstream_media::model::Model>,
    /// How it is lit.
    pub lighting: jstream_media::model::Lighting,
    /// Whether it casts its scene's shadows.
    pub casts_shadows: bool,
    /// Whether a `scene`-lit model is shadowed by its scene's lights that cast them.
    pub receives_shadows: bool,
    /// Whether a `scene`-lit model reflects the rest of its scene through its reflection
    /// probes, in a scene whose `reflections` is on.
    pub reflections: bool,
    /// Its rig's palette now, one matrix a slot of
    /// [`Model::rig`](jstream_media::model::Model::rig): its rest pose until a clip
    /// plays. `None` for a model without a rig.
    pub pose: Option<Arc<[jstream_media::model::rig::Mat4]>>,
    /// The sources whose pictures replace base-colour textures,
    /// after their own filters, sampled live every frame, in the order of
    /// the source's texture slots: at most [`MAX_LIVE_TEXTURES`]. Empty keeps the
    /// model's own everywhere.
    pub textures: Vec<ShownTexture>,
    /// The source the model reflects: its picture, read as an
    /// equirectangular panorama, replaces the studio environment (or its scene's sky)
    /// for the model's reflections and ambient light.
    pub reflection: Option<jstream_protocol::SourceId>,
}

/// The most live textures one model shows ([`ShownModel::textures`]).
pub const MAX_LIVE_TEXTURES: usize = 16;

/// One live texture of a model: a source's picture in
/// place of a map of the parts it is on, their base colour's, emissive map's or normal
/// map's.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownTexture {
    /// The source whose picture it is.
    pub source: jstream_protocol::SourceId,
    /// What it is on, by name in the file: a material, a node or a mesh. A part takes
    /// the first texture that names its material, its node or its mesh, else the first
    /// that names nothing; `None` names nothing.
    pub on: Option<String>,
    /// The part of those parts' texture coordinates the whole picture covers, as
    /// `[x, y, width, height]` of the 0 to 1 square; `None` for all of them.
    pub region: Option<[f32; 4]>,
    /// Which of those parts' maps it takes the place of. A part takes a
    /// texture for each map, as above among that map's textures.
    pub map: jstream_protocol::TextureMap,
}

/// Draws a source's next frame, off any lock the caller of [`Source::frame`] holds.
///
/// Drawing a frame can take milliseconds (a whole frame's pixels, an FFT), so a host that
/// asks for frames under a lock calls `paint` before it takes that lock, when
/// [`Source::next_change`] said the frame is due, and `frame` then hands the painted frame
/// out at once. A host that skipped painting a source nothing showed may also paint it once
/// under its lock, to catch it up before it is shown again. The `waveform` and `spectrum`
/// painters allocate only while their pool of frames grows, or when every frame in it is
/// still held; `chat_message`'s allocates when it redraws for a newly featured message.
///
/// A host can also take the painted frame from the painter itself ([`frame`](Self::frame)),
/// and ask it when to paint next ([`next_change`](Self::next_change)), without the
/// source: so a new frame reaches the compositor without a re-plan.
pub trait Painter: Send + Sync {
    /// Draws the frame to show at `at`, on the same clock as [`Source::frame`].
    fn paint(&self, at: MediaTime);

    /// The frame painted last, as [`Source::frame`] hands it out. Never draws.
    fn frame(&self) -> Arc<VideoFrame>;

    /// When the frame shown at `at` is next replaced, as [`Source::next_change`] says
    /// for its source.
    fn next_change(&self, at: MediaTime) -> Option<MediaTime>;

    /// Takes the host's [`PaintWaker`], which the painter calls when a frame it was
    /// waiting on work for, not the clock, is ready: a decode that fell behind the
    /// clock. A time from [`next_change`](Self::next_change) only comes when the clock
    /// gets there, which a held or stepped clock may not do. A painter whose frames
    /// change only with the clock ignores it, as the default does. A later call
    /// replaces the waker.
    fn set_waker(&self, _waker: PaintWaker) {}
}

/// Has the host paint a [`Painter`] again as soon as it can, whatever the clock says.
pub type PaintWaker = Arc<dyn Fn() + Send + Sync>;

/// A source's own audio ([`Source::audio`]): a stream the engine records into a mixer
/// input the way it records an audio device (`AudioIo::open_input` in
/// `jstream-platform`).
pub trait SourceAudio: Send + Sync {
    /// The format packets arrive in: interleaved `f32`, at a fixed rate and layout.
    fn format(&self) -> AudioFormat;

    /// Starts handing packets to `handler`, on the source's own audio thread, until the
    /// returned stream is dropped. Opening again replaces the earlier handler.
    fn open(&self, handler: Box<dyn AudioInputHandler>) -> Box<dyn AudioStream>;
}

/// A source kind: its descriptor (`kind.describe`) and how to create its sources.
///
/// The descriptor is what the engine validates settings against, so
/// `create` may assume every
/// parameter is present and well typed, but still reports a bad value as an error
/// rather than panicking.
pub trait SourceKind: Send + Sync {
    /// The kind's descriptor. Its `kind_id` is the registry key.
    fn descriptor(&self) -> &KindDescriptor;

    /// Creates a source from a complete settings map.
    ///
    /// # Errors
    /// [`SourceError::NotBuilt`] for a kind that is only described so far, and the
    /// kind's own errors (an unreadable or undecodable asset, a bad setting).
    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError>;

    /// Whether a source built from `new` in place of one running with `old` keeps the
    /// old one's time zero, so its `at` runs on rather than starting again from zero.
    /// The engine builds a source again for every settings change, since it never
    /// [`update`](Source::update)s one, and asks this before it does. `false`, the
    /// default, starts it again. The `timer` kind keeps counting unless its `mode` or
    /// `duration` changed.
    fn keeps_time(&self, old: &Settings, new: &Settings) -> bool {
        let _ = (old, new);
        false
    }
}

/// What sources are created with: where asset references point, how much a decoded
/// asset may take, the platform backends the kinds that need one play through, the
/// featured chat message, and the program's frame rate.
#[derive(Clone, Default)]
pub struct Context {
    /// The folders behind asset roots.
    pub assets: AssetRoots,
    /// Size limits for decoded assets.
    pub limits: Limits,
    /// The audio the `waveform` and `spectrum` sources draw: the program mix's scope
    /// and each bus's, looked up by their `audio` setting. `None` draws silence.
    pub audio: Option<Arc<AudioScopes>>,
    /// The platform's media files: what the `media` kind demuxes and decodes
    /// with. `None` until the host injects the platform's backends; `media` sources
    /// then fail with [`SourceError::NoBackend`].
    pub media: Option<Arc<dyn MediaDecoders>>,
    /// The browser engine `browser` sources open their pages in. `None`
    /// until the host injects one; `browser` sources then fail with
    /// [`SourceError::NoBackend`].
    pub browser: Option<Arc<dyn BrowserBackend>>,
    /// The featured chat message `chat_message` sources draw. Clones share it.
    pub chat: crate::ChatFeature,
    /// The MIDI the `midi_*` kinds draw: every input's state, by name.
    /// `None` draws no notes.
    pub midi: Option<Arc<crate::MidiInputs>>,
    /// The live data the `grid` kind draws: each JTunnel sender's
    /// newest message per key. `None` draws every cell as absent.
    pub data: Option<crate::LiveData>,
    /// The program's base frame rate (`canvas.set_frame_rate`), which a `browser` page
    /// with an `fps` of 0 paints at. 0 until the host sets it, read as
    /// [`jstream_protocol::DEFAULT_BASE_FPS`].
    pub frame_rate: u32,
}

impl Context {
    /// [`Self::frame_rate`], or the default base rate while the host hasn't set one.
    pub fn program_fps(&self) -> u32 {
        if self.frame_rate == 0 {
            jstream_protocol::DEFAULT_BASE_FPS
        } else {
            self.frame_rate
        }
    }
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("assets", &self.assets)
            .field("limits", &self.limits)
            .field("audio", &self.audio)
            .field("media", &self.media.as_ref().map(|_| "MediaDecoders"))
            .field("browser", &self.browser.as_ref().map(|_| "BrowserBackend"))
            .field("chat", &self.chat)
            .field("midi", &self.midi)
            .field("data", &self.data)
            .field("frame_rate", &self.frame_rate)
            .finish()
    }
}

/// The folders behind the `collection` and `app` asset roots. `absolute` paths need
/// none.
///
/// An `absolute` path is used as it is. Under a root, [`read`](Self::read) and
/// [`open`](Self::open) check the file they open, not only the path resolved: on Unix the
/// open file must be, by device and inode, the file its path resolves to inside the root
/// afterwards. Stable Rust has no file IDs on Windows, so there the path is walked from the
/// root and each folder on it is held open without delete sharing until the file is open;
/// one that has become a link (a symlink, junction or other name-surrogate reparse point)
/// is refused, while a OneDrive placeholder or dedup file, also a reparse point, is read.
///
/// The root folder and what is in it are the host's and trusted: a hard link inside the
/// root to a file outside is read, because the link and its target are the same file.
/// Making one needs write access inside the root, and refusing every file with more than
/// one link would also refuse deduplicated files.
///
/// Errors name an asset by the root and path its setting holds, never by the host path. A
/// missing or undecodable file is an error from `create`, never from the edit that set it.
#[derive(Clone, Debug, Default)]
pub struct AssetRoots {
    /// The collection file's folder; `None` while the collection is unsaved.
    pub collection: Option<PathBuf>,
    /// The app's asset folder.
    pub app: Option<PathBuf>,
}

impl AssetRoots {
    /// The host file an asset reference names. Under `collection` and `app`, the path
    /// is resolved through symlinks and must stay inside its root.
    ///
    /// The answer can be out of date as soon as it returns, so it says only where the
    /// file was; [`read`](Self::read) checks the file it opens instead.
    ///
    /// # Errors
    /// [`SourceError::NoAssetRoot`] when the root has no folder,
    /// [`SourceError::AssetRead`] when the file or its root can't be resolved, and
    /// [`SourceError::AssetEscapesRoot`] when it leaves its root.
    pub fn resolve(&self, root: AssetRoot, path: &str) -> Result<PathBuf, SourceError> {
        let read_err = read_err(path);
        let Some(base) = self.base(root, path)? else {
            return Path::new(path).canonicalize().map_err(read_err);
        };
        let file = base.join(path).canonicalize().map_err(read_err)?;
        if file.starts_with(&base) {
            Ok(file)
        } else {
            Err(escapes(root, path))
        }
    }

    /// Reads the file an asset reference names, up to `max_bytes`.
    ///
    /// Under `collection` and `app`, the file read is checked to be inside its root as
    /// it is opened, so swapping a folder inside the root for a symlink while the file
    /// is being resolved can't make it read a file outside.
    ///
    /// # Errors
    /// Those of [`resolve`](Self::resolve) (with [`SourceError::AssetEscapesRoot`] also
    /// when the file changes while it is opened), [`SourceError::AssetRead`] when
    /// reading fails, and [`SourceError::TooLarge`] when the file is longer than
    /// `max_bytes`.
    pub fn read(
        &self,
        root: AssetRoot,
        path: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, SourceError> {
        let read_err = read_err(path);
        let file = match self.base(root, path)? {
            Some(base) => {
                open_inside(&base, path)
                    .map_err(|e| match e {
                        Opened::Escapes => escapes(root, path),
                        Opened::Io(e) => read_err(e),
                    })?
                    .0
            }
            None => File::open(path).map_err(&read_err)?,
        };
        let mut bytes = Vec::new();
        // One byte past the limit tells a file of exactly `max_bytes` from a longer one,
        // without trusting a length the file could change under us.
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(read_err)?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
            return Err(SourceError::TooLarge {
                path: path.to_owned(),
                what: format!(
                    "the file is over {}, the most a file may be",
                    size_text(max_bytes)
                ),
            });
        }
        Ok(bytes)
    }

    /// Opens the file an asset reference names, for a reader that opens it again by its
    /// path (a platform decoder streaming a large file), and returns it with that host
    /// path, resolved through symlinks. Under `collection` and `app` the file is checked
    /// as [`read`](Self::read) checks it.
    ///
    /// The returned file is the caller's hold on the path. On Windows it is opened without
    /// `FILE_SHARE_DELETE`, and Windows refuses to rename or delete a file open that way,
    /// or a folder that holds one, so a reader that opens the path while the hold is kept
    /// opens this file. Unix has no such hold: there the path is only checked.
    ///
    /// # Errors
    /// Those of [`read`](Self::read), apart from [`SourceError::TooLarge`].
    pub fn open(&self, root: AssetRoot, path: &str) -> Result<(File, PathBuf), SourceError> {
        let read_err = read_err(path);
        match self.base(root, path)? {
            Some(base) => open_inside(&base, path).map_err(|e| match e {
                Opened::Escapes => escapes(root, path),
                Opened::Io(e) => read_err(e),
            }),
            None => {
                let file = open_held(Path::new(path)).map_err(&read_err)?;
                let host = Path::new(path).canonicalize().map_err(read_err)?;
                Ok((file, host))
            }
        }
    }

    /// The canonical folder behind `root`; `None` for `absolute`, which has none. A
    /// root that can't be resolved is reported against `path`, the asset being read.
    fn base(&self, root: AssetRoot, path: &str) -> Result<Option<PathBuf>, SourceError> {
        let base = match root {
            AssetRoot::Collection => self.collection.as_deref(),
            AssetRoot::App => self.app.as_deref(),
            AssetRoot::Absolute => return Ok(None),
            // `AssetRoot` is non-exhaustive: a root this crate doesn't know has no folder.
            _ => None,
        };
        let base = base.ok_or(SourceError::NoAssetRoot { root })?;
        // The root is the host's own configuration, so it is trusted as it resolves now.
        let base = base.canonicalize().map_err(read_err(path))?;
        Ok(Some(base))
    }
}

/// `bytes` for a person to read: in MiB from one up, else in bytes.
pub(crate) fn size_text(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        mib_text(bytes)
    } else {
        format!("{bytes} bytes")
    }
}

/// `bytes` in MiB to one decimal, rounded to nearest, in whole-number arithmetic.
pub(crate) fn mib_text(bytes: u64) -> String {
    const MIB: u128 = 1024 * 1024;
    let tenths = (u128::from(bytes) * 10 + MIB / 2) / MIB;
    format!("{}.{} MiB", tenths / 10, tenths % 10)
}

fn read_err(path: &str) -> impl Fn(std::io::Error) -> SourceError + '_ {
    move |e| SourceError::AssetRead {
        path: path.to_owned(),
        kind: e.kind(),
    }
}

fn escapes(root: AssetRoot, path: &str) -> SourceError {
    SourceError::AssetEscapesRoot {
        root,
        path: path.to_owned(),
    }
}

/// Why [`open_inside`] gave no file.
#[derive(Debug)]
enum Opened {
    /// The file it would open is outside the root, or changed while it was opened.
    Escapes,
    /// Resolving or opening failed.
    Io(std::io::Error),
}

impl From<std::io::Error> for Opened {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Opens `rel` under the canonical folder `base`, and makes sure the file opened is
/// inside `base` however the path's folders change meanwhile.
///
/// On Unix the file is opened first and then compared, by device and inode, with what
/// its path resolves to afterwards: a file swapped in from outside the root is a
/// different file.
#[cfg(unix)]
fn open_inside(base: &Path, rel: &str) -> Result<(File, PathBuf), Opened> {
    let joined = base.join(rel);
    let file = File::open(&joined)?;
    let canonical = check_opened(&file, base, &joined)?;
    Ok((file, canonical))
}

/// Whether `file`, opened through `joined`, is the file `joined` now resolves to inside
/// `base`. Returns that resolved path.
#[cfg(unix)]
fn check_opened(file: &File, base: &Path, joined: &Path) -> Result<PathBuf, Opened> {
    use std::os::unix::fs::MetadataExt;
    let canonical = joined.canonicalize()?;
    if !canonical.starts_with(base) {
        return Err(Opened::Escapes);
    }
    let (opened, named) = (file.metadata()?, std::fs::metadata(&canonical)?);
    if (opened.dev(), opened.ino()) == (named.dev(), named.ino()) {
        Ok(canonical)
    } else {
        Err(Opened::Escapes)
    }
}

/// Opens `path` for reading as a hold on it ([`AssetRoots::open`]): on Windows without
/// `FILE_SHARE_DELETE`, which std's `File::open` grants.
fn open_held(path: &Path) -> std::io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Win32 values (winnt.h).
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}

/// Opens `rel` under the canonical folder `base`, and makes sure the file opened is
/// inside `base` however the path's folders change meanwhile.
///
/// Stable Rust has no file IDs on Windows, so the path is held still instead: its
/// resolved form is walked from `base` one component at a time (see [`walk_below`]).
/// A path that resolves outside `base` is refused before the walk.
#[cfg(windows)]
fn open_inside(base: &Path, rel: &str) -> Result<(File, PathBuf), Opened> {
    let canonical = base.join(rel).canonicalize()?;
    let below = canonical.strip_prefix(base).map_err(|_| Opened::Escapes)?;
    let file = walk_below(base, below)?;
    Ok((file, canonical))
}

/// Opens `below`, a path relative to the canonical folder `base` that was resolved
/// already, one component at a time, each opened as itself (not followed if it is a
/// reparse point) and without `FILE_SHARE_DELETE`, so it can't be renamed, deleted or
/// replaced while the walk holds it. A component that is a link by then (a
/// name-surrogate reparse point: symlink, junction, WSL link) was swapped after
/// resolving, and is refused. Other reparse points, such as OneDrive placeholders and
/// dedup files, are files `canonicalize` left in place, and are read.
#[cfg(windows)]
fn walk_below(base: &Path, below: &Path) -> Result<File, Opened> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    // Win32 values (winnt.h, winbase.h).
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    let parts: Vec<_> = below.components().collect();
    let mut at = base.to_path_buf();
    // Handles on the folders walked so far, held until the file is open.
    let mut held = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        let last = i + 1 == parts.len();
        // A folder opens only with backup semantics; the file itself without, so a
        // folder at the end fails to open as it does elsewhere.
        let flags =
            FILE_FLAG_OPEN_REPARSE_POINT | if last { 0 } else { FILE_FLAG_BACKUP_SEMANTICS };
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(flags)
            .open(&at)?;
        // std reads the reparse tag, and counts only name-surrogate tags as links.
        if handle.metadata()?.file_type().is_symlink() {
            return Err(Opened::Escapes);
        }
        if last {
            return Ok(handle);
        }
        held.push(handle);
    }
    // `rel` resolved to `base` itself, a folder.
    Err(Opened::Io(std::io::ErrorKind::IsADirectory.into()))
}

/// How large a decoded asset may be. A small file can decode to a huge image (a
/// "decompression bomb"), so the limits apply to the decoded size, not only the file.
///
/// An image's size is checked before anything is allocated for it, and each new buffer is
/// checked before it is allocated. The decoded-memory cap counts the frames kept plus the
/// working buffers held while decoding: a GIF's canvas and its "restore to previous" copy,
/// the PNG and WebP output buffers, and the pixel buffers `image-webp` allocates itself.
/// Not counted: the decoders' row buffers and tables; the GIF decoder's per-frame buffer,
/// which `gif`'s own limit caps at the same figure; and `zune-jpeg`'s internal planes,
/// which for a progressive JPEG hold the whole image's coefficients (about 6 bytes a pixel
/// for full-resolution YCbCr) while it decodes, bounded only by `max_side`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest file read, in bytes.
    pub max_file_bytes: u64,
    /// The largest width or height, in pixels.
    pub max_side: u32,
    /// The most bytes decoding one image may hold: the frames kept plus the decoder's
    /// working buffers.
    pub max_decoded_bytes: u64,
    /// How large a 3D model a `model` source builds from a file (the engine's 3D
    /// rendering settings); a model file may also be read up to its `bytes` when that
    /// is more than `max_file_bytes`.
    pub model: jstream_media::model::ModelLimits,
}

impl Default for Limits {
    /// 256 MiB files, 16384 px sides (the largest a source's `width` and `height` may
    /// be), 1 GiB of decoded memory and [`jstream_media::model::ModelLimits::DEFAULT`].
    fn default() -> Self {
        Self {
            max_file_bytes: 256 << 20,
            max_side: 16384,
            max_decoded_bytes: 1 << 30,
            model: jstream_media::model::ModelLimits::DEFAULT,
        }
    }
}

/// Whether going from settings `old` to `new` needs the source to be created again:
/// some parameter that isn't `live` in `descriptor` changed.
pub fn needs_restart(descriptor: &KindDescriptor, old: &Settings, new: &Settings) -> bool {
    changed_non_live(descriptor, old, new).is_some()
}

/// The first parameter, in descriptor order, that isn't `live` and differs between
/// `old` and `new`.
pub(crate) fn changed_non_live<'d>(
    descriptor: &'d KindDescriptor,
    old: &Settings,
    new: &Settings,
) -> Option<&'d str> {
    descriptor
        .params
        .iter()
        .find(|p| !p.live && old.get(&p.id) != new.get(&p.id))
        .map(|p| p.id.as_str())
}

/// `at` in whole milliseconds, with times before the start as zero.
pub(crate) fn millis(at: MediaTime) -> u64 {
    at.rescale(Timebase::MILLIS, Rounding::Down)
        .map_or(0, |t| u64::try_from(t.ticks()).unwrap_or(0))
}

/// A millisecond time on the media clock.
pub(crate) fn at_millis(ms: u64) -> MediaTime {
    MediaTime::new(i64::try_from(ms).unwrap_or(i64::MAX), Timebase::MILLIS)
}

/// The value of parameter `id`, or a [`SourceError::Setting`] naming it.
pub(crate) fn setting<'s>(
    settings: &'s Settings,
    id: &str,
) -> Result<&'s serde_json::Value, SourceError> {
    settings.get(id).ok_or_else(|| SourceError::Setting {
        param: id.to_owned(),
        reason: "missing".into(),
    })
}

/// The asset reference parameter `id` holds; `None` when it is `null`.
pub(crate) fn asset(
    settings: &Settings,
    id: &str,
) -> Result<Option<(AssetRoot, String)>, SourceError> {
    let value = setting(settings, id)?;
    if value.is_null() {
        return Ok(None);
    }
    match Reference::from_value(value) {
        Some(Reference::Asset { root, path }) => Ok(Some((root, path))),
        _ => Err(SourceError::Setting {
            param: id.to_owned(),
            reason: not_a_reference("asset"),
        }),
    }
}

/// A value that isn't an asset reference is refused with the reference's
/// shape, the reason the graph gives for the same value.
#[cfg(test)]
mod reference_tests {
    use super::asset;
    use crate::SourceError;
    use jstream_protocol::{Settings, not_a_reference};
    use serde_json::json;

    #[test]
    fn a_bare_path_for_an_asset_names_the_shape() {
        let mut settings = Settings::new();
        settings.insert("file", json!("/pics/a.png"));
        let Err(SourceError::Setting { param, reason }) = asset(&settings, "file") else {
            panic!("a bare path is refused");
        };
        assert_eq!(param, "file");
        assert_eq!(reason, not_a_reference("asset"));
        assert!(
            reason.contains(r#"{"type": "asset", "root": "absolute""#),
            "{reason}"
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{Opened, check_opened};
    use std::fs::{self, File};

    #[test]
    fn sizes_read_in_mib_to_one_decimal() {
        assert_eq!(super::size_text(512), "512 bytes");
        assert_eq!(super::size_text(1024 * 1024), "1.0 MiB");
        assert_eq!(super::size_text(1024 * 1024 * 3 / 2), "1.5 MiB");
        assert_eq!(super::mib_text(536_870_912), "512.0 MiB");
        assert_eq!(super::mib_text(1024 * 1024 * 99 / 100), "1.0 MiB");
    }

    // The race itself can't be timed in a test, so this checks its two outcomes: the
    // file opened before a swap is compared with what the path names after it.
    #[test]
    fn a_file_swapped_in_from_outside_the_root_is_refused() {
        /// Removes the folder however the test ends, a failed assertion included.
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let temp = TempDir(
            std::env::temp_dir().join(format!("jstream-sources-opened-{}", std::process::id())),
        );
        let dir = &temp.0;
        let _ = fs::remove_dir_all(dir);
        let root = dir.join("root");
        fs::create_dir_all(&root).expect("a temp folder");
        fs::write(root.join("a.png"), b"inside").expect("a file");
        fs::write(dir.join("outside.png"), b"outside").expect("a file");
        let base = root.canonicalize().expect("the root");
        let joined = base.join("a.png");

        // Opened through a path that pointed outside, checked once it points back in.
        let outside = File::open(dir.join("outside.png")).expect("open");
        assert!(matches!(
            check_opened(&outside, &base, &joined),
            Err(Opened::Escapes)
        ));
        // The file the path names, opened and checked, is accepted.
        let inside = File::open(&joined).expect("open");
        assert!(check_opened(&inside, &base, &joined).is_ok());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{AssetRoots, Opened, open_inside, walk_below};
    use crate::SourceError;
    use jstream_protocol::AssetRoot;
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// Removes the folder however the test ends, a failed assertion included.
    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Checks that `rel`, which goes through a link inside `root` to `outside.png`
    /// outside it, is refused by `resolve`, `read` and `open_inside` (at the resolve
    /// step), and by the walk on its own, as if the link had been swapped in after the
    /// path resolved, while the target is reachable through the link.
    fn refused(roots: &AssetRoots, base: &Path, rel: &str) {
        assert_eq!(
            fs::read(base.join(rel)).expect("the link leads to the file outside"),
            b"outside"
        );
        assert!(matches!(
            roots.resolve(AssetRoot::Collection, rel),
            Err(SourceError::AssetEscapesRoot { .. })
        ));
        assert!(matches!(
            roots.read(AssetRoot::Collection, rel, 1024),
            Err(SourceError::AssetEscapesRoot { .. })
        ));
        assert!(matches!(open_inside(base, rel), Err(Opened::Escapes)));
        // The walk's own link check, which `open_inside` reaches only when a link
        // appears between resolving and walking.
        assert!(matches!(
            walk_below(base, Path::new(rel)),
            Err(Opened::Escapes)
        ));
    }

    #[test]
    fn links_inside_the_root_to_outside_are_refused() {
        let temp = TempDir(
            std::env::temp_dir().join(format!("jstream-sources-links-{}", std::process::id())),
        );
        let dir = &temp.0;
        let _ = fs::remove_dir_all(dir);
        let root = dir.join("root");
        let outside = dir.join("outside");
        fs::create_dir_all(&root).expect("a temp folder");
        fs::create_dir_all(&outside).expect("a temp folder");
        fs::write(root.join("a.png"), b"inside").expect("a file");
        fs::write(outside.join("outside.png"), b"outside").expect("a file");
        let roots = AssetRoots {
            collection: Some(root.clone()),
            app: None,
        };
        let base = root.canonicalize().expect("the root");

        // A file inside the root reads.
        assert_eq!(
            roots
                .read(AssetRoot::Collection, "a.png", 1024)
                .expect("inside"),
            b"inside"
        );
        // The walk opens a plain file inside the root.
        assert!(walk_below(&base, Path::new("a.png")).is_ok());

        // A junction needs no privilege, so it is always tested.
        let made = Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(root.join("junction"))
            .arg(&outside)
            .output()
            .expect("cmd runs");
        assert!(made.status.success(), "mklink /J: {made:?}");
        refused(&roots, &base, "junction/outside.png");

        // Symbolic links need a privilege (or Developer Mode) the runner may not have.
        match std::os::windows::fs::symlink_dir(&outside, root.join("dirlink")) {
            Ok(()) => refused(&roots, &base, "dirlink/outside.png"),
            Err(e) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "note: directory symlink not tested, can't create one: {e}"
                );
            }
        }
        match std::os::windows::fs::symlink_file(
            outside.join("outside.png"),
            root.join("filelink.png"),
        ) {
            Ok(()) => refused(&roots, &base, "filelink.png"),
            Err(e) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "note: file symlink not tested, can't create one: {e}"
                );
            }
        }
    }
}
