//! The output pipeline's captures: one per thing the render snapshot captures
//! ([`Shot::captures`]), started and stopped as the program mix changes. A display or
//! window is captured through the capture backend, one capture per source
//! ([`CaptureKey`]), started with the source's [`CaptureOptions`], so two sources showing
//! the same target run two captures of it. A source whose `show_cursor` is off asks for
//! the pointer to be left out ([`CursorCapture::Hidden`]); the engine never draws it. A
//! webcam or capture card is captured through the video-device backend in a format
//! [`device_format`] picks: on the GPU path when the backend has one
//! ([`VideoDevices::on_context`]) and opens that format there, else on the CPU path,
//! MJPEG always on the CPU path, decoded by the platform's capture decoder. Sources
//! showing the same device share its one capture, since a device opens once.
//!
//! The render thread reads each capture's mailbox every tick and keeps its latest frame,
//! a texture on the compositor's device or CPU RGBA8. A capture faster than the canvas replaces
//! frames between ticks that the canvas could never show; only a replaced frame beside a
//! tick with no new frame counts as a dropped capture frame ([`Pace`]), and a device's
//! once however many of its captures saw it (#1555). Starting and stopping a capture
//! are OS calls that can block, so they run on the pipeline's `jstream-capture` thread.
//! The render thread asks it to start what a new snapshot captures and hands it the
//! streams it no longer reads, through channels it never waits on (R-RT-002,
//! R-RT-003). A capture that fails to start, or whose target goes away, keeps showing
//! its last frame and is started again after [`RETRY_MS`]. When the render thread leaves
//! the GPU path mid-run ([`RenderCaptures::leave_gpu`]), every display and window
//! capture restarts on the CPU path, and so does a webcam or capture card on the GPU
//! path. One already on the CPU path runs on.
//!
//! Each capture's frame size, which `source.sizes` reports for its sources,
//! goes back to the engine as a [`SizeChange`] on a channel the render thread never
//! waits on, only when it changes: its first frame, a resize, and `None` once it is no
//! longer captured. Nothing is sent, and nothing allocated, while the size holds. A
//! capture restarting on the CPU path keeps the size it had until a frame says otherwise.
//!
//! # Captures
//!
//! **Captures** (`runtime/captures.rs`). Opening the program stage starts no capture. Each
//! tick the render thread compares what the snapshot captures (`Shot::captures`, one key
//! per source, so two sources showing the same target run two captures; see *Snapshots*)
//! with what it runs: it asks the pipeline's `jstream-capture` thread to start each new
//! one, with `Capture::start_with` and the source's `CaptureOptions::for_source` (the
//! defaults for the primary display that fills an output with no scene). A source whose
//! `show_cursor` is on asks for the pointer as `CursorCapture::Drawn`, drawn in by the OS;
//! off, as `Hidden`, left out (WGC's `IsCursorCaptureEnabled`). The engine never draws the
//! pointer itself. A changed `show_cursor` is a new key, so that source's capture starts
//! again. The render thread hands that thread the stream of each one no longer shown, which
//! it drops, so starting and stopping a capture (OS calls that can block) never run on the
//! render thread. Both go through channels it never waits on, and it takes the started
//! streams with `try_recv` (R-RT-002, R-RT-003). After reading the mailboxes it sends each
//! capture's frame size, only when it changes (the first frame, a resize, and none once the
//! capture is no longer wanted), on another such channel (`SizeChange`), so a steady size
//! sends and allocates nothing. A capture restarting after a failure or a move off the GPU
//! path keeps the size it had until a frame says otherwise. A follow camera asks a running
//! capture where the pointer is (`Captures::pointer`, the stream's
//! `CaptureStream::pointer`, a few OS calls that return at once on Windows and macOS,
//! `None` elsewhere) as it draws; nothing keeps or sends it. The primary display is looked
//! up when its capture starts, and so is the active Spout sender for a `spout` source with
//! an empty `target` (else the first one listed; none running is a failed start, retried).
//! A webcam or capture card is opened on the backends' `VideoDevices` (shared with the
//! preview thread's captures, `SharedVideoDevices`, which passes a camera control's read
//! and set straight to the backend; see *Preview streams*), in the format `device_format`
//! picks from those it lists: on the backend's GPU view (`VideoDevices::on_context`) when
//! there is one and it takes that uncompressed format, else on the CPU path; MJPEG always
//! on the CPU path (see *Capture path*). A capture asking a format other than the one its
//! device is open in switches the shared device to it for every reader (see *Preview
//! streams*). The candidates are frames that arrive uncompressed as RGBA, BGRA or NV12
//! (YUY2 is delivered as NV12), the largest of at most 1920x1080 (else the smallest). Then,
//! while the source leaves the rate to the engine, the rate that suits the program's base
//! rate (`DeviceFormatWant::canvas_fps`, from the source `Context`'s frame rate, so a
//! change of base rate builds the source again): the base rate itself (29.97 counts as 30),
//! else its smallest whole multiple, else the slowest rate above it, else the fastest below
//! it. A device faster than the canvas only captures frames the program never shows: a 120
//! fps capture card on a 30 fps canvas cost about a third more CPU than at 30. Then NV12,
//! which needs no conversion, over RGBA or BGRA, then YUY2, then MJPEG. An empty `device`
//! is the first device listed, looked up when it starts. A `remote_camera` source's capture
//! (`CaptureSpec::Remote`) is the stream of its device camera's newest decoded NV12 picture
//! (`Cameras::capture`, Device cameras), on the CPU path, started once however many sources
//! show it, like a display or a window; it fails to start where the platform can't decode
//! received video. MJPEG is a candidate when the device offers it and the platform's codecs
//! make a decoder (`Codecs::capture_decoder`, Media Foundation's on Windows): one decoder
//! per stream, passed to `VideoDevices::open`. Without a decoder (the default, and Linux
//! and macOS for now), only uncompressed formats are chosen, so a device that offers only
//! MJPEG doesn't start. Its paired audio input is recorded by the audio sources' thread
//! (see *Audio sources*), not here. A capture that doesn't start, or whose stream reports
//! `DeviceLost` (a closed window, an unplugged display or webcam), keeps its last frame and
//! is started again 2 s later on the media clock. Opening a webcam or capture card logs, at
//! `info`, how long listing its formats and opening it took (`listed_ms`, `opened_ms`), and
//! its first frame how long it took since the start was asked for (`first_frame_ms`), so a
//! slow first show can be traced to its step. The frames a stream replaced count in
//! `capture_frames` only beside a read that took no new frame (see Drop counts). At the end
//! of the render loop the captures are stopped and the `jstream-capture` thread joined,
//! before the context is dropped.
//!
//! The mixer thread builds its mixer, polls the media clock and pushes 48 kHz stereo blocks
//! mixed from the audio sources' inputs, the pages' audio and the media files' sound (see
//! *Audio sources*), meters each master block's true peak and loudness, and also pushes
//! each block into the engine's program audio scope for the `waveform` and `spectrum`
//! sources, and each drawn bus's and source's block into its scope (lock-free rings: no
//! lock, no allocation; the list of scopes comes through `arc-swap`, see *Audio routing*),
//! and each bus monitor's block into its feed (the routes come over a channel, see *Bus
//! monitors*). Once the stage is up, the engine routes the collection's buses, faders and
//! sends into its mixer until it stops (see *Audio routing*). Every running output shares
//! that one program stage (capture, render, mixer, audio inputs); the first `output.start`
//! builds it, unless an H.264 preview stream of the program already has, and it stops once
//! the last output and the last such stream have let go of it. Starts are serialized, and
//! the preview opens the stage under the same lock. Encode threads are the ones inside the
//! encoder sessions: outputs with the same video mix and encoder profile share one video
//! session (an output with its own video chain would get its own); those of them with no
//! audio chain that carry the master bus share one audio session of it; an output with an
//! audio chain, or one carrying another bus, has an audio session of its own that the mixer
//! thread feeds from the output's tap. The render and mixer threads take a new session's
//! inputs from a channel, never a lock, and hand a finished session's input to the
//! collector rather than drop it. While the stage has no session and no virtual camera, or
//! no mix is due on a tick, it draws nothing but still adopts the latest render snapshot. A
//! virtual camera is fed the program at the canvas size on every camera tick, which is
//! every base tick at 30 fps and every second one at 60. The program is still drawn on
//! every base tick while a camera runs, even if no session is on it; its video mix doesn't
//! apply yet. Every pipeline thread starts under the `tracing` dispatcher of the call that
//! starts it (`spawn`), so its events go where that call's do: the global subscriber in a
//! host, a test's own in a test. Each output but a virtual camera has its own output thread
//! that muxes; a virtual camera's thread converts and publishes what the render thread
//! sends it through a tap, which the render thread takes from a channel like a session's
//! input and hands to the collector when it leaves. An output leaving a session others
//! still use takes what is queued for it and goes; the last one drains the encoders. The
//! output thread muxes FLV and sends tags to the publish target, or, for a recording
//! output, muxes fragmented MP4 and writes it to the file, syncing each fragment (writes
//! may block on the disk; the encoder queues absorb that and drop when full). The
//! `output.start` that opens the program stage also starts `jstream-stats`, which is not a
//! real-time thread: it emits `stats.tick` about once a second from the stage counters, and
//! once more when the last output stops, and `meters.tick` about ten times a second. The
//! stage also starts `jstream-capture-sizes`, not a real-time thread either: it records
//! each capture size the render thread sends under the collection lock and announces the
//! sources it changes (`source.size_changed`, *Source sizes*), and when the render thread
//! lets go of its captures it forgets them all and ends. `Program`'s drop joins it after
//! the render thread. It also joins `jstream-device-losses`, which hands each lost device
//! the render thread sends to the engine (the lost-device paragraph above). The render loop
//! counts each tick it composites into the render hub (`stats.tick`'s `program_frames`),
//! and publishes capture drops and the frames an encode ring or a GPU that is behind drops
//! (`encode_frames`), and a tick that falls a whole period behind the clock skips to the
//! current tick and counts the skipped ones in `render_ticks`. Each frame it draws is timed
//! into its `DrawMeter` (the skipped ticks too; a tick that fails part-way is discarded),
//! which allocates nothing in a steady frame and publishes one snapshot of its totals about
//! once a second, and the cameras its frame drew its scenes through when they change (at
//! most 20 times a second, and 4 while they don't), the meter's only allocations, handing
//! what they replace to the collector (*Profile* in Contents: media). The render thread
//! uploads no 3D model: its draw's `Chains` asks the `jstream-models` thread for each
//! (`Chains::upload_models_aside`, see *Snapshots*). After its draws it uploads the warm
//! scenes' stills its cache holds no texture of, from held pixels only
//! (`snapshot::keep_warm_stills`, see *Snapshots*). None of those threads lock the
//! collection: the render thread reads the render snapshot and then the live values on the
//! parameter channel, which it draws over it, and what the render and mixer threads let go
//! of (replaced snapshots and live values, the warm scenes' replaced lists of captures,
//! models and stills, GPU images, replaced profile totals, finished sessions' inputs, the
//! frame buffers and encode targets of a mix no session needs any more, replaced lists of
//! bus and source scopes) goes to the program stage's `jstream-collector` thread.
//! `output.stop` during `starting` cancels that start and emits `stopped` only after the
//! start has dropped its threads. The render and mixer threads catch a panic at their
//! boundary (R-RT-006); a capture error or a missing frame repeats the last one, and a
//! render panic repeats the last frame until teardown. A fatal error on the render, mixer
//! or output thread (a publish or recording write failure, an encoder stream that ends
//! before stop, a render or mixer panic) is a channel message to a watcher the control
//! thread started; the watcher emits `failed` and stops the pipeline. A program-stage
//! failure reaches every running output. Frame hand-off is the encoder session queues. The
//! audio and outputs snapshots are still rows of the ARCH thread table, not this cut. The
//! mixer also has its own collector, which frees input rings, their counters and their own
//! blocks, removed buses' state, and removed filter chains and filters. The program stage's
//! `jstream-audio-sources` thread opens and closes the audio sources' inputs as the
//! collection changes (see *Audio sources*); it takes no engine lock and is joined, and
//! every input closed, after the mixer thread stops. A media file's input is fed by that
//! source's `jstream-media-audio` thread, which `jstream-sources` starts when the input
//! opens and joins when it closes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use jstream_media::{
    ColorInfo, ColorRange, ColorSpace, FrameSize, MediaTime, PixelFormat, Rounding, Timebase,
    VideoFrame,
};
use jstream_platform::{
    Capture, CaptureEncoding, CaptureOptions, CaptureStream, CaptureTarget, Codecs, CursorCapture,
    DeviceId, GpuFrame, PlatformError, VideoDeviceFormat, VideoDevices, VideoSurface,
};
use jstream_sources::{CaptureSpec, DeviceFormatWant, SpoutAlpha, fps_centi};

use crate::snapshot::{CaptureFrame, CaptureImage, CaptureKey, Captures};

/// How long a capture that failed waits before it is started again, in milliseconds.
pub(crate) const RETRY_MS: i64 = 2_000;

/// The capture backend, and the same backend on the compositor's GPU device when it
/// has a path there ([`Capture::on_context`]), the video-device backend and the same on
/// that device ([`VideoDevices::on_context`]), and the codecs that make its MJPEG
/// decoders.
pub(crate) struct Backends {
    pub(crate) cpu: Arc<dyn Capture>,
    pub(crate) gpu: Option<Arc<dyn Capture>>,
    pub(crate) devices: Arc<dyn VideoDevices>,
    pub(crate) gpu_devices: Option<Arc<dyn VideoDevices>>,
    pub(crate) codecs: Arc<dyn Codecs>,
    /// The device cameras that `remote_camera` sources show.
    pub(crate) cameras: Arc<crate::cameras::Cameras>,
}

/// The most pixels a webcam or capture card is opened at: 1920x1080. The render thread
/// converts each CPU frame to RGBA, so a 4K device is opened at a smaller size it offers.
const MAX_DEVICE_PIXELS: u64 = 1920 * 1080;

/// What the render thread asks the `jstream-capture` thread to do.
enum Request {
    /// Start a capture, for the render thread's capture path `epoch`.
    Start(CaptureKey, u32),
    /// Stop a capture: its stream is dropped there.
    Stop(Box<dyn CaptureStream>),
    /// Drop the GPU backends: every later start is on the CPU path.
    CpuOnly,
}

/// A start's outcome, sent back to the render thread.
struct Started {
    spec: CaptureKey,
    stream: Option<Opened>,
    /// The epoch of the start: one from before the render thread left the GPU path is
    /// stopped again.
    epoch: u32,
}

/// A capture's frame size changed: `Some` for its first frame and for each frame of a new
/// size, `None` once it is no longer captured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SizeChange {
    pub(crate) key: CaptureKey,
    pub(crate) size: Option<FrameSize>,
}

/// Starts the `jstream-capture` thread, and returns the render thread's side of it,
/// which sends each capture's size changes on `sizes`.
pub(crate) fn spawn(
    backends: Backends,
    clock: Timebase,
    sizes: Sender<SizeChange>,
) -> Result<RenderCaptures, String> {
    let (requests, rx) = mpsc::channel();
    let (tx, started) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("jstream-capture".into())
        .spawn(move || capture_thread(backends, &rx, &tx))
        .map_err(|err| format!("starting the jstream-capture thread: {err}"))?;
    let retry = MediaTime::new(RETRY_MS, Timebase::MILLIS)
        .rescale(clock, Rounding::Up)
        .map_err(|err| format!("capture retry interval: {err}"))?;
    Ok(RenderCaptures {
        slots: BTreeMap::new(),
        requests: Some(requests),
        started,
        thread: Some(thread),
        sizes: Some(sizes),
        on_gpu: false,
        left_gpu: false,
        retry,
        dropped: 0,
        versions: 0,
        gpu_captures: 0,
        epoch: 0,
    })
}

fn capture_thread(mut backends: Backends, rx: &Receiver<Request>, tx: &Sender<Started>) {
    // The captures whose last start failed: a retry that fails again logs at `debug`,
    // so a closed window kept on program doesn't warn every retry.
    let mut failing = BTreeSet::new();
    for request in rx {
        match request {
            Request::Start(spec, epoch) => {
                let stream = match start_on(&backends, &spec) {
                    Ok(stream) => {
                        failing.remove(&spec);
                        Some(stream)
                    }
                    Err(err) => {
                        if failing.insert(spec.clone()) {
                            tracing::warn!(capture = ?spec, error = %err, "capture did not start");
                        } else {
                            tracing::debug!(capture = ?spec, error = %err, "capture still does not start");
                        }
                        None
                    }
                };
                // An error hands the stream back: the render thread is gone, so it
                // stops here.
                drop(tx.send(Started {
                    spec,
                    stream,
                    epoch,
                }));
            }
            Request::Stop(stream) => drop(stream),
            Request::CpuOnly => {
                backends.gpu = None;
                backends.gpu_devices = None;
            }
        }
    }
}

/// A started capture, and whether it is on the GPU path: one that is must be started
/// again on the CPU path when the render thread leaves the GPU path.
pub(crate) struct Opened {
    pub(crate) stream: Box<dyn CaptureStream>,
    pub(crate) gpu: bool,
}

/// [`start_on`]'s stream, for tests that only read it.
#[cfg(test)]
pub(crate) fn start(
    backends: &Backends,
    spec: &CaptureKey,
) -> Result<Box<dyn CaptureStream>, String> {
    start_on(backends, spec).map(|opened| opened.stream)
}

/// Starts the capture of `spec`: on the GPU path when the backend has one and it
/// starts, else on the CPU path. Fails with the reason when neither starts. A video
/// device is opened as [`open_device`] says.
fn start_on(backends: &Backends, spec: &CaptureKey) -> Result<Opened, String> {
    if spec.spec == CaptureSpec::Remote {
        let source = spec
            .source
            .as_ref()
            .ok_or_else(|| "a device camera is captured for its source".to_owned())?;
        return backends
            .cameras
            .capture(source)
            .map(|stream| Opened { stream, gpu: false });
    }
    if let CaptureSpec::Device(id, want) = &spec.spec {
        return open_device(
            backends.devices.as_ref(),
            backends.gpu_devices.as_deref(),
            backends.codecs.as_ref(),
            id.as_deref(),
            want,
        );
    }
    let target = target(backends.cpu.as_ref(), &spec.spec)?;
    let options = match &spec.source {
        Some(source) => CaptureOptions::for_source(source.as_str()),
        None => CaptureOptions::default(),
    }
    .with_cursor(cursor(spec))
    // A Spout sender's premultiplied colour arrives as `Unorm`, the format
    // `import_premultiplied` samples.
    .with_premultiplied(matches!(
        spec.spec,
        CaptureSpec::Spout(_, SpoutAlpha::Premultiplied)
    ));
    let gpu_failed = match &backends.gpu {
        Some(gpu) => match gpu.start_with(&target, &options) {
            Ok(stream) => {
                tracing::info!(capture = ?spec, "capture delivers GPU frames");
                return Ok(Opened { stream, gpu: true });
            }
            Err(err) => Some(err.to_string()),
        },
        None => None,
    };
    let cpu = |stream| Opened { stream, gpu: false };
    match (backends.cpu.start_with(&target, &options), gpu_failed) {
        (Ok(stream), Some(gpu)) => {
            tracing::warn!(capture = ?spec, error = %gpu, "GPU capture did not start; capturing CPU frames");
            Ok(cpu(stream))
        }
        (Ok(stream), None) => Ok(cpu(stream)),
        // Neither path started: one error for the caller to log, so a retry that
        // fails again is logged once.
        (Err(cpu), Some(gpu)) => Err(format!("{cpu} (GPU path: {gpu})")),
        (Err(cpu), None) => Err(cpu.to_string()),
    }
}

/// The platform target `spec` names: a display, window or Spout sender by its ID, the
/// primary display (else the first one listed), or the active Spout sender (else the
/// first one listed).
fn target(capture: &dyn Capture, spec: &CaptureSpec) -> Result<CaptureTarget, String> {
    match spec {
        CaptureSpec::Spout(Some(id), _) => Ok(CaptureTarget::Spout(DeviceId::new(id.clone()))),
        CaptureSpec::Spout(None, _) => {
            let targets = capture
                .targets()
                .map_err(|err| format!("listing capture targets: {err}"))?;
            let senders = || {
                targets
                    .iter()
                    .filter(|info| matches!(info.target, CaptureTarget::Spout(_)))
            };
            senders()
                .find(|info| info.primary)
                .or_else(|| senders().next())
                .map(|info| info.target.clone())
                .ok_or_else(|| "no Spout sender is running".into())
        }
        CaptureSpec::Display(Some(id)) => Ok(CaptureTarget::Display(DeviceId::new(id.clone()))),
        CaptureSpec::Window(Some(id)) => Ok(CaptureTarget::Window(DeviceId::new(id.clone()))),
        CaptureSpec::Window(None) => Err("no window is chosen".into()),
        CaptureSpec::Device(..) => Err("a video device is not a capture target".into()),
        CaptureSpec::Remote => Err("a device camera is not a capture target".into()),
        CaptureSpec::Display(None) => {
            let targets = capture
                .targets()
                .map_err(|err| format!("listing capture targets: {err}"))?;
            let displays = || {
                targets
                    .iter()
                    .filter(|info| matches!(info.target, CaptureTarget::Display(_)))
            };
            displays()
                .find(|info| info.primary)
                .or_else(|| displays().next())
                .map(|info| info.target.clone())
                .ok_or_else(|| "no display to capture".into())
        }
    }
}

/// Opens the video device `id`, or the first one listed, in the format
/// [`device_format_for`] picks for `want`. An MJPEG format comes with the platform's capture decoder
/// ([`Codecs::capture_decoder`]); without one, only uncompressed formats are chosen.
///
/// An uncompressed format is opened on `gpu`, the backend on the compositor's device,
/// when there is one, and on `devices` when that fails (the device is closed again
/// first: the failed open drops what it opened). The choice of format is the same
/// either way, made from `devices`' list, so a device shows the same picture on both
/// paths. A compressed one is always opened on `devices`, as its decoder delivers CPU
/// frames.
fn open_device(
    devices: &dyn VideoDevices,
    gpu: Option<&dyn VideoDevices>,
    codecs: &dyn Codecs,
    id: Option<&str>,
    want: &DeviceFormatWant,
) -> Result<Opened, String> {
    let id = match id {
        Some(id) => DeviceId::new(id),
        None => devices
            .devices()
            .map_err(|err| format!("listing video devices: {err}"))?
            .into_iter()
            .next()
            .map(|info| info.id)
            .ok_or("no webcam or capture card to capture")?,
    };
    // How long each step takes is logged, so a slow first show can be told apart: the
    // device listing its formats, or the device itself opening.
    let listing = std::time::Instant::now();
    let formats = devices
        .formats(&id)
        .map_err(|err| format!("listing {id}'s formats: {err}"))?;
    let listed_ms = listing.elapsed().as_millis();
    let opening = std::time::Instant::now();
    let offers_mjpeg = formats.iter().any(|f| f.encoding == CaptureEncoding::Mjpeg);
    let mut decoder = None;
    let mut no_decoder = None;
    if offers_mjpeg {
        match codecs.capture_decoder(CaptureEncoding::Mjpeg) {
            Ok(made) => decoder = Some(made),
            Err(err) => no_decoder = Some(err.to_string()),
        }
    }
    let (format, matched) = device_format_for(&formats, decoder.is_some(), want).ok_or_else(|| match &no_decoder {
        Some(err) => {
            format!(
                "{id} offers no uncompressed format the engine reads, and the platform has no MJPEG decoder: {err}"
            )
        }
        None => format!("{id} offers no format the engine reads"),
    })?;
    if let Some(err) = &no_decoder {
        tracing::info!(device = %id, error = %err, "no MJPEG decoder; choosing among the uncompressed formats");
    }
    if !matched {
        tracing::warn!(device = %id, ?want, "the device offers no format the source asks for; opening the engine's choice");
    }
    tracing::info!(
        device = %id,
        size = ?format.size,
        period = ?format.frame_period,
        encoding = ?format.encoding,
        "opening the video device"
    );
    let decoder = if format.encoding.is_compressed() {
        decoder
    } else {
        None
    };
    let gpu_failed = match gpu {
        Some(gpu) if !format.encoding.is_compressed() => match gpu.open(&id, &format, None) {
            Ok(stream) => {
                tracing::info!(
                    device = %id,
                    listed_ms,
                    opened_ms = opening.elapsed().as_millis(),
                    "the video device delivers GPU frames"
                );
                return Ok(Opened { stream, gpu: true });
            }
            Err(err) => Some(err.to_string()),
        },
        _ => None,
    };
    match (devices.open(&id, &format, decoder), gpu_failed) {
        (Ok(stream), gpu_failed) => {
            if let Some(err) = gpu_failed {
                tracing::info!(device = %id, error = %err, "the video device did not open on the GPU path; capturing CPU frames");
            }
            tracing::info!(
                device = %id,
                listed_ms,
                opened_ms = opening.elapsed().as_millis(),
                "the video device opened"
            );
            Ok(Opened { stream, gpu: false })
        }
        (Err(err), Some(gpu)) => Err(format!("opening {id}: {err} (GPU path: {gpu})")),
        (Err(err), None) => Err(format!("opening {id}: {err}")),
    }
}

/// The format a webcam or capture card is opened in for a source that asks `want`, and
/// whether it is one `want` asked for: the [`device_format`] among the formats with
/// each part `want` names, else, when none has them all, the [`device_format`] of all.
/// The rate follows `want`'s canvas rate ([`DeviceFormatWant::canvas_fps`]). `None` when
/// no format is a candidate.
pub(crate) fn device_format_for(
    formats: &[VideoDeviceFormat],
    mjpeg: bool,
    want: &DeviceFormatWant,
) -> Option<(VideoDeviceFormat, bool)> {
    let canvas = want.canvas_fps;
    if want.is_any() {
        return device_format(formats, mjpeg, canvas).map(|f| (f, true));
    }
    let wanted: Vec<_> = formats.iter().copied().filter(|f| wants(want, f)).collect();
    match device_format(&wanted, mjpeg, canvas) {
        Some(format) => Some((format, true)),
        None => device_format(formats, mjpeg, canvas).map(|f| (f, false)),
    }
}

/// Whether `format` has each part `want` names.
fn wants(want: &DeviceFormatWant, format: &VideoDeviceFormat) -> bool {
    let size = (format.size.width(), format.size.height());
    want.size.is_none_or(|w| w == size)
        && want
            .fps_centi
            .is_none_or(|w| w == fps_centi(format_fps(format)))
        && want
            .pixel_format
            .as_deref()
            .is_none_or(|w| pixel_format_name(format.encoding) == Some(w))
}

/// A format's frames per second, from its frame period.
pub(crate) fn format_fps(format: &VideoDeviceFormat) -> f64 {
    let period = format.frame_period;
    f64::from(period.den()) / f64::from(period.num().max(1))
}

/// How `capture.targets` and a `webcam`'s `pixel_format` setting name an encoding:
/// `None` for one the engine doesn't read.
pub(crate) fn pixel_format_name(encoding: CaptureEncoding) -> Option<&'static str> {
    match encoding {
        CaptureEncoding::Mjpeg => Some("mjpeg"),
        CaptureEncoding::Yuy2 => Some("yuy2"),
        CaptureEncoding::Raw(PixelFormat::Nv12) => Some("nv12"),
        CaptureEncoding::Raw(PixelFormat::Bgra8) => Some("bgra"),
        CaptureEncoding::Raw(PixelFormat::Rgba8) => Some("rgba"),
        _ => None,
    }
}

/// Whether the engine reads a format's frames: uncompressed in a format
/// [`rgba_from_surface`] converts, or MJPEG when `mjpeg` says a decoder is there.
pub(crate) fn readable(format: &VideoDeviceFormat, mjpeg: bool) -> bool {
    matches!(
        format.encoding.delivered_format(),
        Some(PixelFormat::Rgba8 | PixelFormat::Bgra8 | PixelFormat::Nv12)
    ) || (mjpeg && format.encoding == CaptureEncoding::Mjpeg)
}

/// The format a webcam or capture card is opened in, from those it lists.
///
/// The candidates are the formats whose frames arrive uncompressed in a format the
/// compositor uploads ([`readable`]: RGBA, BGRA, or NV12, which YUY2 is delivered as),
/// and MJPEG when `mjpeg` says a decoder is there. Of those it picks the largest of at
/// most [`MAX_DEVICE_PIXELS`] (else the smallest), then the rate [`rate_rank`] ranks
/// first for the canvas rate `canvas` (the fastest when `None`), then the encoding
/// [`encoding_rank`] ranks first (NV12, which needs no conversion), then the first
/// listed. `None` when no format is a candidate.
pub(crate) fn device_format(
    formats: &[VideoDeviceFormat],
    mjpeg: bool,
    canvas: Option<u32>,
) -> Option<VideoDeviceFormat> {
    let pixels = |f: &VideoDeviceFormat| u64::from(f.size.width()) * u64::from(f.size.height());
    let fits = |pixels: u64| pixels <= MAX_DEVICE_PIXELS;
    let candidate = |f: &&VideoDeviceFormat| readable(f, mjpeg);
    let mut best: Option<&VideoDeviceFormat> = None;
    for format in formats.iter().filter(candidate) {
        let Some(current) = best else {
            best = Some(format);
            continue;
        };
        let (p, c) = (pixels(format), pixels(current));
        let (ra, rb) = (rate_rank(format, canvas), rate_rank(current, canvas));
        let better = match (fits(p), fits(c)) {
            (true, false) => true,
            (false, true) => false,
            (true, true) if p != c => p > c,
            (false, false) if p != c => p < c,
            _ if ra != rb => ra < rb,
            _ => encoding_rank(format.encoding) < encoding_rank(current.encoding),
        };
        if better {
            best = Some(format);
        }
    }
    best.copied()
}

/// How well a format's rate suits a canvas running at `canvas` frames a second: the
/// lowest ranks first. A rate the canvas shows every frame of, and no more, is best: the
/// canvas rate itself (29.97 counts as 30), then its smallest whole multiple, whose
/// frames the canvas takes evenly. Then the slowest rate above the canvas rate, then the
/// fastest below it, which shows some frames twice. Rates are compared in hundredths of
/// a frame a second ([`fps_centi`]). With no canvas rate, the fastest ranks first.
pub(crate) fn rate_rank(format: &VideoDeviceFormat, canvas: Option<u32>) -> (u8, u64, u64) {
    let rate = u64::from(fps_centi(format_fps(format)));
    let Some(canvas) = canvas.filter(|&c| c > 0) else {
        return (0, u64::MAX - rate, 0);
    };
    let canvas = u64::from(canvas) * 100;
    // The nearest whole multiple of the canvas rate, at least the rate itself.
    let k = ((rate + canvas / 2) / canvas).max(1);
    let off = rate.abs_diff(k * canvas);
    // Within half a percent: 29.97 and 59.94 are 30 and 60.
    if off * 200 <= k * canvas {
        (0, k, off)
    } else if rate > canvas {
        (1, rate, 0)
    } else {
        (2, u64::MAX - rate, 0)
    }
}

/// How cheap an encoding is to read: the lowest ranks first. NV12 is uploaded as it
/// is; RGBA and BGRA are four bytes a pixel; YUY2 is converted to NV12 on the capture
/// thread; MJPEG is decoded.
fn encoding_rank(encoding: CaptureEncoding) -> u8 {
    match encoding {
        CaptureEncoding::Raw(PixelFormat::Nv12) => 0,
        CaptureEncoding::Raw(_) => 1,
        CaptureEncoding::Yuy2 => 2,
        _ => 3,
    }
}

/// How `spec`'s capture asks for the pointer: drawn into the frames by the OS when it
/// shows, else left out ([`CursorCapture::Hidden`]). The engine never draws it.
fn cursor(spec: &CaptureKey) -> CursorCapture {
    if spec.show_cursor {
        CursorCapture::Drawn
    } else {
        CursorCapture::Hidden
    }
}

/// The render thread's captures: the running streams and the latest frame of each.
pub(crate) struct RenderCaptures {
    slots: BTreeMap<CaptureKey, Slot>,
    /// `None` once [`stop`](Self::stop) has run.
    requests: Option<Sender<Request>>,
    started: Receiver<Started>,
    thread: Option<JoinHandle<()>>,
    /// Where each capture's size changes go; `None` once [`stop`](Self::stop) has run,
    /// so the engine's side ends.
    sizes: Option<Sender<SizeChange>>,
    /// Whether the compositor is on the platform's GPU context, so GPU frames can be
    /// sampled. Off, a GPU frame is unusable.
    on_gpu: bool,
    /// Whether the render thread has left the GPU path ([`Self::leave_gpu`]): a video
    /// device whose start was asked for before, and comes back on the GPU path, is
    /// stopped and started again on the CPU path.
    left_gpu: bool,
    /// [`RETRY_MS`] on the media clock.
    retry: MediaTime,
    /// The capture frames dropped so far ([`Pace`]), each device's counted once.
    dropped: u64,
    /// Numbers every new frame, across captures.
    versions: u64,
    gpu_captures: u64,
    /// Bumped when the render thread leaves the GPU path, so a start asked for before it
    /// is stopped again when it comes back.
    epoch: u32,
}

impl RenderCaptures {
    /// Asks the `jstream-capture` thread to start `spec`, for `slot`, at the current
    /// epoch.
    fn request_start(&self, spec: &CaptureKey, slot: &mut Slot) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request::Start(spec.clone(), self.epoch));
        }
        slot.epoch = self.epoch;
        slot.state = State::Starting;
        // A video device's first frame is logged with how long it took from here.
        if matches!(spec.spec, CaptureSpec::Device(..)) {
            slot.asked = Some(std::time::Instant::now());
        }
    }
}

struct Slot {
    state: State,
    /// The latest frame. Kept while the capture restarts, so it goes on showing.
    frame: Option<Latest>,
    /// The version of `frame`.
    version: u64,
    warned_format: bool,
    /// The epoch of the slot's latest start: an answer to an earlier one is stopped
    /// again. A video device keeps its epoch when the render thread leaves the GPU path,
    /// since it isn't restarted.
    epoch: u32,
    /// The size last sent for it, [`SizeChange`]. Kept when the render thread leaves the
    /// GPU path, so a capture restarting there sends nothing until its size changes.
    reported: Option<FrameSize>,
    /// Which of its replaced frames are drops; afresh for each stream.
    pace: Pace,
    /// When a video device's start was last asked for, until its first frame arrives.
    asked: Option<std::time::Instant>,
}

enum State {
    /// Asked to start; the `jstream-capture` thread hasn't answered.
    Starting,
    Running {
        stream: Box<dyn CaptureStream>,
        failing: bool,
        /// Whether it is on the GPU path ([`Opened::gpu`]).
        gpu: bool,
    },
    /// Not running since `at`; started again [`RETRY_MS`] later.
    Failed { at: MediaTime },
}

enum Latest {
    /// As it arrived: the compositor converts it on the GPU.
    Cpu(VideoFrame),
    Gpu(GpuFrame),
}

impl RenderCaptures {
    /// Called once the compositor is open: whether it is on the platform's GPU context.
    pub(crate) fn set_on_gpu(&mut self, on_gpu: bool) {
        self.on_gpu = on_gpu;
    }

    /// Moves every capture onto the CPU path, for a compositor that leaves the platform's
    /// GPU context mid-run (#451): lets go of the frames held, tells the
    /// `jstream-capture` thread to drop its GPU backend, and stops and starts again every
    /// display and window capture that is running or starting. Never waits; the streams
    /// and the backend drop on that thread, which ends before the context goes
    /// ([`stop`](Self::stop)). Such a capture keeps no frame until its CPU stream
    /// delivers one. A webcam or capture card running on the GPU path is stopped and
    /// started again the same way; the stop reaches the `jstream-capture` thread first,
    /// so the device is closed before it is opened again. One on the CPU path runs on
    /// and keeps its frame, and one still starting takes the answer it is waiting for,
    /// since most devices open only once (#734): an answer on the GPU path is then
    /// stopped and started again ([`Self::tick`]). One that failed keeps its last CPU
    /// frame and starts again, on the CPU path, when it is due.
    pub(crate) fn leave_gpu(&mut self) {
        self.on_gpu = false;
        self.left_gpu = true;
        let Some(requests) = self.requests.clone() else {
            self.release_frames();
            return;
        };
        let _ = requests.send(Request::CpuOnly);
        self.epoch = self.epoch.wrapping_add(1);
        let mut slots = std::mem::take(&mut self.slots);
        for (spec, slot) in &mut slots {
            let on_gpu = matches!(slot.state, State::Running { gpu: true, .. });
            if matches!(spec.spec, CaptureSpec::Device(..)) && !on_gpu {
                // Only a GPU frame uses the compositor's device; a device on the CPU path
                // delivers none, and one that failed starts again on the CPU path, keeping
                // its last frame meanwhile.
                if matches!(slot.frame, Some(Latest::Gpu(_))) {
                    slot.frame = None;
                }
                continue;
            }
            slot.frame = None;
            match std::mem::replace(&mut slot.state, State::Starting) {
                State::Running { stream, .. } => {
                    let _ = requests.send(Request::Stop(stream));
                    self.request_start(spec, slot);
                }
                State::Starting => self.request_start(spec, slot),
                // Started again, on the CPU path, when it is due.
                failed @ State::Failed { .. } => slot.state = failed,
            }
        }
        self.slots = slots;
    }

    /// Whether every capture in `wanted` has a frame, or has failed to start: what a
    /// snapshot waits for before it draws them (#1184). One not asked for yet is not
    /// settled.
    pub(crate) fn settled(&self, wanted: &BTreeSet<CaptureKey>) -> bool {
        wanted.iter().all(|spec| {
            self.slots.get(spec).is_some_and(|slot| {
                slot.frame.is_some() || matches!(slot.state, State::Failed { .. })
            })
        })
    }

    /// Starts what `wanted` captures and isn't running, stops what it no longer
    /// captures, takes the streams the `jstream-capture` thread started, and reads every
    /// running capture's mailbox. Never waits.
    pub(crate) fn tick(&mut self, wanted: &BTreeSet<CaptureKey>, now: MediaTime) {
        let Some(requests) = &self.requests else {
            return;
        };
        let sizes = &self.sizes;
        self.slots.retain(|spec, slot| {
            let keep = wanted.contains(spec);
            if !keep {
                if let State::Running { stream, .. } =
                    std::mem::replace(&mut slot.state, State::Starting)
                {
                    let _ = requests.send(Request::Stop(stream));
                }
                if slot.reported.is_some() {
                    send_size(sizes, spec, None);
                }
            }
            keep
        });
        let mut slots = std::mem::take(&mut self.slots);
        for spec in wanted {
            match slots.get_mut(spec) {
                None => {
                    let mut slot = Slot::new();
                    self.request_start(spec, &mut slot);
                    slots.insert(spec.clone(), slot);
                }
                Some(slot) => {
                    if let State::Failed { at } = slot.state
                        && at.checked_add(self.retry).is_ok_and(|due| due <= now)
                    {
                        self.request_start(spec, slot);
                    }
                }
            }
        }
        self.slots = slots;
        while let Ok(Started {
            spec,
            stream,
            epoch,
        }) = self.started.try_recv()
        {
            match (self.slots.get_mut(&spec), stream) {
                // Asked for before the GPU path was left: started again since.
                (Some(slot), Some(opened)) if epoch != slot.epoch => {
                    let _ = requests.send(Request::Stop(opened.stream));
                }
                (Some(slot), None) if epoch != slot.epoch => {}
                // A video device asked for before the GPU path was left, which opened on
                // it: closed, then opened again on the CPU path.
                (Some(slot), Some(opened))
                    if opened.gpu && self.left_gpu && matches!(slot.state, State::Starting) =>
                {
                    let _ = requests.send(Request::Stop(opened.stream));
                    let _ = requests.send(Request::Start(spec.clone(), self.epoch));
                    slot.epoch = self.epoch;
                }
                (Some(slot), Some(opened)) if matches!(slot.state, State::Starting) => {
                    slot.pace = Pace::default();
                    slot.state = State::Running {
                        stream: opened.stream,
                        failing: false,
                        gpu: opened.gpu,
                    };
                }
                (Some(slot), None) if matches!(slot.state, State::Starting) => {
                    slot.state = State::Failed { at: now };
                }
                // No longer wanted: stopped again.
                (_, Some(opened)) => {
                    let _ = requests.send(Request::Stop(opened.stream));
                }
                (_, None) => {}
            }
        }
        for (spec, slot) in &mut self.slots {
            slot.pace.found = 0;
            let State::Running {
                stream, failing, ..
            } = &mut slot.state
            else {
                continue;
            };
            let latest = stream.latest();
            let fresh = matches!(latest, Ok(Some(_)));
            slot.pace.read(fresh, stream.stats().frames_skipped);
            if fresh && let Some(asked) = slot.asked.take() {
                tracing::info!(
                    capture = ?spec,
                    first_frame_ms = asked.elapsed().as_millis(),
                    "the video device's first frame"
                );
            }
            match latest {
                Ok(Some(VideoSurface::Gpu(frame)))
                    if self.on_gpu
                        && matches!(
                            frame.info().format,
                            PixelFormat::Rgba8 | PixelFormat::Bgra8
                        ) =>
                {
                    *failing = false;
                    self.versions += 1;
                    self.gpu_captures += 1;
                    slot.version = self.versions;
                    slot.frame = Some(Latest::Gpu(frame));
                }
                Ok(Some(surface)) => {
                    *failing = false;
                    if let Some(frame) = readable_cpu_frame(surface) {
                        self.versions += 1;
                        slot.version = self.versions;
                        // The frame it replaces goes back to the stream, which fills
                        // its memory again rather than allocating the next one.
                        if let Some(Latest::Cpu(old)) = slot.frame.replace(Latest::Cpu(frame)) {
                            stream.recycle(VideoSurface::Cpu(old));
                        }
                    } else if !slot.warned_format {
                        slot.warned_format = true;
                        tracing::warn!(
                            capture = ?spec,
                            "capture frame is neither a CPU RGBA, BGRA or NV12 frame nor an \
                             RGBA or BGRA texture on the compositor's device"
                        );
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    if !*failing {
                        *failing = true;
                        tracing::warn!(capture = ?spec, error = %err, "capture failed; repeating its last frame");
                    }
                    // A lost target delivers nothing more: stop it and start it again later.
                    if matches!(err, PlatformError::DeviceLost { .. })
                        && let State::Running { stream, .. } =
                            std::mem::replace(&mut slot.state, State::Failed { at: now })
                    {
                        let _ = requests.send(Request::Stop(stream));
                    }
                }
            }
        }
        self.dropped = self.dropped.saturating_add(once_per_device(
            self.slots
                .iter()
                .map(|(spec, slot)| (spec, slot.pace.found)),
        ));
        self.report_sizes();
    }

    /// Sends the size of each capture whose frame changed size since the last one sent.
    fn report_sizes(&mut self) {
        for (spec, slot) in &mut self.slots {
            let size = match &slot.frame {
                Some(Latest::Cpu(frame)) => frame.info().size,
                Some(Latest::Gpu(frame)) => frame.info().size,
                // A capture restarting keeps the size it had until a frame says otherwise.
                None => continue,
            };
            if slot.reported != Some(size) {
                slot.reported = Some(size);
                send_size(&self.sizes, spec, Some(size));
            }
        }
    }

    /// The capture frames this pipeline dropped ([`Pace`]): frames a capture replaced
    /// that its canvas could have shown, each device's counted once however many
    /// captures read it (#1555).
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    /// GPU frames taken, for [`OutputStats::gpu_captures`](super::OutputStats).
    pub(crate) fn gpu_captures(&self) -> u64 {
        self.gpu_captures
    }

    /// Lets go of the frames held, which use the compositor's device: before the
    /// compositor goes.
    pub(crate) fn release_frames(&mut self) {
        for slot in self.slots.values_mut() {
            slot.frame = None;
        }
    }

    /// Stops every capture and waits for the `jstream-capture` thread to drop the
    /// streams and its backends, which use the platform's GPU context: before the
    /// context goes. Called at the end of the render loop, and on drop.
    pub(crate) fn stop(&mut self) {
        let Some(requests) = self.requests.take() else {
            return;
        };
        self.release_frames();
        for (_, slot) in std::mem::take(&mut self.slots) {
            if let State::Running { stream, .. } = slot.state {
                let _ = requests.send(Request::Stop(stream));
            }
        }
        drop(requests);
        // The engine's side forgets every capture's size when this closes.
        self.sizes.take();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the jstream-capture thread panicked");
        }
        // Started after the last request was read: dropped here, the thread being gone.
        while let Ok(started) = self.started.try_recv() {
            drop(started);
        }
    }
}

impl Drop for RenderCaptures {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Captures for RenderCaptures {
    fn frame(&self, spec: &CaptureKey) -> Option<CaptureFrame<'_>> {
        let slot = self.slots.get(spec)?;
        let image = match slot.frame.as_ref()? {
            Latest::Gpu(frame) => CaptureImage::Gpu(frame),
            Latest::Cpu(frame) => CaptureImage::Cpu(frame),
        };
        Some(CaptureFrame {
            version: slot.version,
            image,
        })
    }

    fn pointer(&self, spec: &CaptureKey) -> Option<jstream_platform::PointerPosition> {
        match &self.slots.get(spec)?.state {
            State::Running { stream, .. } => stream.pointer(),
            State::Starting | State::Failed { .. } => None,
        }
    }
}

impl Slot {
    fn new() -> Self {
        Self {
            state: State::Starting,
            frame: None,
            version: 0,
            warned_format: false,
            epoch: 0,
            reported: None,
            pace: Pace::default(),
            asked: None,
        }
    }
}

/// Sends one capture's size change. The engine's side is gone only while the stage is
/// torn down, when there is no one to tell.
fn send_size(sizes: &Option<Sender<SizeChange>>, key: &CaptureKey, size: Option<FrameSize>) {
    if let Some(sizes) = sizes {
        let _ = sizes.send(SizeChange {
            key: key.clone(),
            size,
        });
    }
}

/// Tells which of a capture's replaced frames are drops (#1555).
///
/// The render thread takes a capture's newest frame once a tick, so a capture faster
/// than the canvas replaces frames between ticks: a 60 fps webcam on a 30 fps canvas
/// replaces about every other one. Those frames could never have been shown, and are not
/// drops. A replaced frame is a drop when the canvas went without a new frame of the
/// capture beside it, in the same tick or the one before or after: one of the frames it
/// replaced could have filled the repeat. Each repeat pairs with one replacement, so a
/// drop is one frame however many were replaced. A capture that keeps pace with the
/// canvas drops only on jitter (two frames in one tick, none in the next); one that runs
/// faster drops only when it stalls for a tick.
#[derive(Debug, Default)]
struct Pace {
    /// The stream's `frames_skipped` as of the last read.
    skipped: u64,
    /// What the last read left unpaired.
    pending: Pending,
    /// The drops this tick's read found: 0 or 1.
    found: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pending {
    #[default]
    Nothing,
    /// The last read had a new frame and frames had been replaced before it.
    Replaced,
    /// The last read had no new frame: the canvas repeated the capture's frame.
    Repeated,
}

impl Pace {
    /// One tick's read: whether it took a new frame, and the stream's `frames_skipped`
    /// now. Sets [`found`](Self::found).
    fn read(&mut self, fresh: bool, skipped: u64) {
        let replaced = skipped > self.skipped;
        self.skipped = skipped;
        let (found, pending) = match (fresh, replaced, self.pending) {
            // A repeat with a replacement beside it.
            (false, true, _)
            | (false, false, Pending::Replaced)
            | (true, true, Pending::Repeated) => (1, Pending::Nothing),
            (false, false, _) => (0, Pending::Repeated),
            (true, true, _) => (0, Pending::Replaced),
            (true, false, _) => (0, Pending::Nothing),
        };
        self.found = found;
        self.pending = pending;
    }
}

/// The drops one tick found, from each capture's: a device's captures (one per format a
/// source asks of it) read the same frames, so a drop of the device counts once, not once
/// per capture. Keys order by what they capture first, so a device's captures are
/// adjacent.
fn once_per_device<'a>(found: impl Iterator<Item = (&'a CaptureKey, u64)>) -> u64 {
    let mut total = 0u64;
    let mut device: Option<(&Option<String>, u64)> = None;
    for (key, drops) in found {
        match &key.spec {
            CaptureSpec::Device(target, _) => match &mut device {
                Some((open, most)) if *open == target => *most = (*most).max(drops),
                _ => {
                    total = total.saturating_add(device.map_or(0, |(_, most)| most));
                    device = Some((target, drops));
                }
            },
            CaptureSpec::Display(_)
            | CaptureSpec::Window(_)
            | CaptureSpec::Remote
            | CaptureSpec::Spout(..) => {
                total = total.saturating_add(drops);
            }
        }
    }
    total.saturating_add(device.map_or(0, |(_, most)| most))
}

/// `surface` when it is a CPU frame the compositor converts (packed RGBA8 or BGRA8, or
/// NV12, which YUY2 is delivered as) with planes long enough for its size. Checking rows
/// costs one comparison each; the pixels are converted on the GPU.
fn readable_cpu_frame(surface: VideoSurface) -> Option<VideoFrame> {
    let VideoSurface::Cpu(frame) = surface else {
        return None;
    };
    let info = frame.info();
    let width = info.size.width() as usize;
    let height = info.size.height();
    let ok = match info.format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
            let row = width.checked_mul(4)?;
            (0..height).all(|y| frame.row(0, y).is_some_and(|r| r.len() >= row))
        }
        PixelFormat::Nv12 => {
            let chroma = width.div_ceil(2) * 2;
            (0..height).all(|y| frame.row(0, y).is_some_and(|r| r.len() >= width))
                && (0..height.div_ceil(2))
                    .all(|y| frame.row(1, y).is_some_and(|r| r.len() >= chroma))
        }
        _ => false,
    };
    ok.then_some(frame)
}

/// Converts a CPU capture into `out` as opaque RGBA8, reusing its allocation, and returns
/// its size. RGBA8 is copied, BGRA8 swizzled and NV12 (what Windows' display capture
/// delivers) converted with its frame's matrix and range. A capture's alpha means
/// nothing, so every pixel's is 255, as the GPU path reads it (#451). `None`, leaving
/// `out` as it was, when the frame is not one of those.
pub(crate) fn rgba_from_surface(surface: &VideoSurface, out: &mut Vec<u8>) -> Option<FrameSize> {
    let VideoSurface::Cpu(frame) = surface else {
        return None;
    };
    let info = frame.info();
    let width = info.size.width() as usize;
    let height = info.size.height();
    let row_len = width.checked_mul(4)?;
    let len = row_len.checked_mul(height as usize)?;
    match info.format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
            if (0..height).any(|y| frame.row(0, y).is_none_or(|row| row.len() < row_len)) {
                return None;
            }
            out.resize(len, 0);
            for (y, dst) in (0..height).zip(out.chunks_exact_mut(row_len)) {
                let row = &frame.row(0, y)?[..row_len];
                let rgba = info.format == PixelFormat::Rgba8;
                for (d, s) in dst.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                    let pixel = if rgba {
                        [s[0], s[1], s[2], 255]
                    } else {
                        [s[2], s[1], s[0], 255]
                    };
                    d.copy_from_slice(&pixel);
                }
            }
        }
        PixelFormat::Nv12 => {
            let chroma_len = width.div_ceil(2) * 2;
            let rows_ok = (0..height).all(|y| frame.row(0, y).is_some_and(|r| r.len() >= width))
                && (0..height.div_ceil(2))
                    .all(|y| frame.row(1, y).is_some_and(|r| r.len() >= chroma_len));
            if !rows_ok {
                return None;
            }
            let yuv = Yuv::new(info.color);
            out.resize(len, 0);
            for (y, dst) in (0..height).zip(out.chunks_exact_mut(row_len)) {
                let luma = &frame.row(0, y)?[..width];
                let chroma = &frame.row(1, y / 2)?[..chroma_len];
                // Two pixels share each chroma sample, so its terms are worked out once
                // for both (#1191: this runs on the render thread for every new frame).
                let mut pairs = dst.chunks_exact_mut(8);
                for ((d, l), c) in (&mut pairs)
                    .zip(luma.chunks_exact(2))
                    .zip(chroma.chunks_exact(2))
                {
                    yuv.pair(l[0], l[1], c[0], c[1], d);
                }
                // An odd width's last pixel has a chroma sample of its own.
                let last = pairs.into_remainder();
                if !last.is_empty() {
                    let c = width - 1;
                    last.copy_from_slice(&yuv.rgba(luma[c], chroma[c], chroma[c + 1]));
                }
            }
        }
        _ => return None,
    }
    Some(info.size)
}

/// YCbCr to R'G'B' for one matrix and range, in 16.16 fixed point.
struct Yuv {
    /// Luma: offset, then scale.
    y: (i32, i32),
    /// Chroma scale.
    c: i32,
    /// Cr to R, Cb to G, Cr to G, Cb to B.
    cr_r: i32,
    cb_g: i32,
    cr_g: i32,
    cb_b: i32,
}

impl Yuv {
    fn new(color: ColorInfo) -> Self {
        let (kr, kb) = match color.space {
            ColorSpace::Bt601 => (0.299, 0.114),
            ColorSpace::Bt2020 => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let fixed = |v: f64| (v * 65_536.0).round() as i32;
        let (y, c) = match color.range {
            ColorRange::Full => ((0, fixed(1.0)), fixed(1.0)),
            ColorRange::Limited => ((16, fixed(255.0 / 219.0)), fixed(255.0 / 224.0)),
        };
        Self {
            y,
            c,
            cr_r: fixed(2.0 * (1.0 - kr)),
            cb_g: fixed(2.0 * kb * (1.0 - kb) / kg),
            cr_g: fixed(2.0 * kr * (1.0 - kr) / kg),
            cb_b: fixed(2.0 * (1.0 - kb)),
        }
    }

    /// Two opaque RGBA8 pixels side by side, `y0` then `y1`, sharing one chroma sample,
    /// into `out` (8 bytes): the same values [`Self::rgba`] gives each.
    #[inline]
    fn pair(&self, y0: u8, y1: u8, cb: u8, cr: u8, out: &mut [u8]) {
        let cb = (i64::from(i32::from(cb) - 128) * i64::from(self.c)) >> 16;
        let cr = (i64::from(i32::from(cr) - 128) * i64::from(self.c)) >> 16;
        let r = cr * i64::from(self.cr_r);
        let g = -cb * i64::from(self.cb_g) - cr * i64::from(self.cr_g);
        let b = cb * i64::from(self.cb_b);
        let channel = |v: i64| ((v + (1 << 15)) >> 16).clamp(0, 255) as u8;
        for (px, y) in out.chunks_exact_mut(4).zip([y0, y1]) {
            let l = i64::from((i32::from(y) - self.y.0) * self.y.1);
            px.copy_from_slice(&[channel(l + r), channel(l + g), channel(l + b), 255]);
        }
    }

    /// One opaque RGBA8 pixel.
    fn rgba(&self, y: u8, cb: u8, cr: u8) -> [u8; 4] {
        // 16.16 fixed point throughout; each product stays well inside i64.
        let l = i64::from((i32::from(y) - self.y.0) * self.y.1);
        let cb = (i64::from(i32::from(cb) - 128) * i64::from(self.c)) >> 16;
        let cr = (i64::from(i32::from(cr) - 128) * i64::from(self.c)) >> 16;
        let channel = |v: i64| ((v + (1 << 15)) >> 16).clamp(0, 255) as u8;
        [
            channel(l + cr * i64::from(self.cr_r)),
            channel(l - cb * i64::from(self.cb_g) - cr * i64::from(self.cr_g)),
            channel(l + cb * i64::from(self.cb_b)),
            255,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Backends, DeviceFormatWant, MAX_DEVICE_PIXELS, State, device_format, device_format_for,
        pixel_format_name, rgba_from_surface, spawn, start, start_on,
    };
    use crate::snapshot::{CaptureKey, Captures};
    use jstream_media::{FrameSize, PixelFormat, Timebase};
    use jstream_platform::fake::{
        FAKE_CAPTURE_CARD, FAKE_WEBCAM, FakeCapture, FakeClock, FakeCodecs, FakeVideoDevices,
    };
    use jstream_platform::{
        AudioEncoder, AudioEncoderConfig, CaptureDecoder, CaptureEncoding, CaptureStream,
        CodecInfo, Codecs, DeviceId, MediaClock, PlatformError, VideoDecoder, VideoDecoderConfig,
        VideoDeviceFormat, VideoDeviceInfo, VideoDevices, VideoEncoder, VideoEncoderConfig,
    };
    use jstream_sources::CaptureSpec;
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn format(width: u32, height: u32, fps: u32, encoding: CaptureEncoding) -> VideoDeviceFormat {
        VideoDeviceFormat {
            size: FrameSize::new(width, height).expect("size"),
            frame_period: Timebase::new(1, fps).expect("period"),
            encoding,
        }
    }

    /// The fake codecs without a capture decoder: the trait's default.
    struct NoMjpeg;

    impl Codecs for NoMjpeg {
        fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
            FakeCodecs.list()
        }
        fn video_encoder(
            &self,
            config: &VideoEncoderConfig,
        ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
            FakeCodecs.video_encoder(config)
        }
        fn audio_encoder(
            &self,
            config: &AudioEncoderConfig,
        ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
            FakeCodecs.audio_encoder(config)
        }
        fn video_decoder(
            &self,
            config: &VideoDecoderConfig,
        ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
            FakeCodecs.video_decoder(config)
        }
    }

    #[test]
    fn a_device_opens_in_the_format_its_source_asks_for_else_the_engine_choice() {
        let nv12 = CaptureEncoding::Raw(PixelFormat::Nv12);
        let hd = format(1280, 720, 30, nv12);
        let hd60 = format(1280, 720, 60, nv12);
        let full = format(1920, 1080, 30, CaptureEncoding::Mjpeg);
        let uhd = format(3840, 2160, 30, CaptureEncoding::Yuy2);
        let all = [hd, hd60, full, uhd];
        let want =
            |size: Option<(u32, u32)>, fps: Option<u32>, pf: Option<&str>| DeviceFormatWant {
                size,
                fps_centi: fps.map(|f| f * 100),
                pixel_format: pf.map(str::to_owned),
                canvas_fps: None,
            };
        let pick = |want: &DeviceFormatWant, mjpeg| device_format_for(&all, mjpeg, want);
        // Nothing asked: the engine's choice.
        assert_eq!(pick(&DeviceFormatWant::default(), true), Some((full, true)));
        // A size alone: the fastest of it.
        assert_eq!(
            pick(&want(Some((1280, 720)), None, None), true),
            Some((hd60, true))
        );
        // Size and rate.
        assert_eq!(
            pick(&want(Some((1280, 720)), Some(30), None), true),
            Some((hd, true))
        );
        // A size above the engine's cap, asked for, is opened.
        assert_eq!(
            pick(&want(Some((3840, 2160)), None, None), true),
            Some((uhd, true))
        );
        // A pixel format.
        assert_eq!(
            pick(&want(None, None, Some("yuy2")), true),
            Some((uhd, true))
        );
        // MJPEG asked without a decoder, or a size not offered: the engine's choice.
        assert_eq!(
            pick(&want(None, None, Some("mjpeg")), false),
            Some((hd60, false))
        );
        assert_eq!(
            pick(&want(Some((640, 480)), None, None), true),
            Some((full, false))
        );
        assert_eq!(pixel_format_name(CaptureEncoding::Mjpeg), Some("mjpeg"));
        assert_eq!(pixel_format_name(nv12), Some("nv12"));
    }

    #[test]
    fn a_device_opens_in_its_largest_readable_format_up_to_1080p() {
        let nv12 = CaptureEncoding::Raw(PixelFormat::Nv12);
        let mjpeg = format(1920, 1080, 30, CaptureEncoding::Mjpeg);
        let mjpeg_hd = format(1280, 720, 30, CaptureEncoding::Mjpeg);
        let small = format(640, 360, 30, CaptureEncoding::Yuy2);
        let hd = format(1280, 720, 30, nv12);
        let hd60 = format(1280, 720, 60, nv12);
        let full = format(1920, 1080, 30, nv12);
        let uhd = format(3840, 2160, 30, nv12);
        let pick = |formats: &[VideoDeviceFormat], decoder| device_format(formats, decoder, None);
        assert_eq!(pick(&[small, hd, mjpeg], false), Some(hd), "no decoder");
        assert_eq!(
            pick(&[small, hd, mjpeg], true),
            Some(mjpeg),
            "MJPEG is larger"
        );
        assert_eq!(
            pick(&[mjpeg_hd, hd], true),
            Some(hd),
            "uncompressed of the same size and rate"
        );
        assert_eq!(
            pick(&[hd, hd60, small], false),
            Some(hd60),
            "the faster rate"
        );
        assert_eq!(pick(&[hd60, hd], false), Some(hd60), "the first of equals");
        assert_eq!(
            pick(&[uhd, hd, full], false),
            Some(full),
            "4K is over the limit"
        );
        assert_eq!(pick(&[uhd], false), Some(uhd), "the only size there is");
        assert_eq!(pick(&[mjpeg], false), None, "MJPEG only, no decoder");
        assert_eq!(pick(&[mjpeg], true), Some(mjpeg), "MJPEG only, decoded");
        assert_eq!(pick(&[], true), None);
        assert_eq!(MAX_DEVICE_PIXELS, 1920 * 1080);
    }

    /// A source that leaves the rate to the engine opens its device at the canvas rate
    /// when offered, else its smallest whole multiple, else the slowest rate above it,
    /// else the fastest below it; and at the same size and rate in NV12 over YUY2.
    #[test]
    fn the_engine_chooses_the_canvas_rate_and_nv12() {
        let nv12 = CaptureEncoding::Raw(PixelFormat::Nv12);
        let yuy2 = CaptureEncoding::Yuy2;
        let at = |fps, encoding| format(1920, 1080, fps, encoding);
        let ntsc = VideoDeviceFormat {
            frame_period: Timebase::new(1001, 30000).expect("period"),
            ..at(30, nv12)
        };
        let pick =
            |formats: &[VideoDeviceFormat], canvas| device_format(formats, false, Some(canvas));
        // A capture card offering 30, 60 and 120 on a 30 fps canvas.
        let card = [at(120, nv12), at(60, nv12), at(30, yuy2), at(30, nv12)];
        assert_eq!(pick(&card, 30), Some(at(30, nv12)), "the canvas rate, NV12");
        assert_eq!(pick(&card, 60), Some(at(60, nv12)));
        assert_eq!(
            pick(&[at(120, nv12), at(60, nv12)], 30),
            Some(at(60, nv12)),
            "the smaller multiple"
        );
        assert_eq!(
            pick(&[at(120, nv12), at(50, nv12)], 30),
            Some(at(120, nv12)),
            "a multiple over a faster fit"
        );
        assert_eq!(
            pick(&[at(50, nv12), at(25, nv12)], 30),
            Some(at(50, nv12)),
            "the rate above"
        );
        assert_eq!(
            pick(&[at(15, nv12), at(25, nv12)], 30),
            Some(at(25, nv12)),
            "the fastest below"
        );
        assert_eq!(pick(&[at(60, nv12), ntsc], 30), Some(ntsc), "29.97 is 30");
        assert_eq!(
            pick(&[at(30, yuy2), at(30, nv12)], 30),
            Some(at(30, nv12)),
            "NV12 over YUY2"
        );
        // The size still comes first, and with no canvas rate the fastest.
        assert_eq!(
            pick(&[format(1280, 720, 30, nv12), at(60, nv12)], 30),
            Some(at(60, nv12))
        );
        assert_eq!(device_format(&card, false, None), Some(at(120, nv12)));
        // A source's own rate still wins; the canvas rate only guides the rest.
        let want = DeviceFormatWant {
            canvas_fps: Some(30),
            ..DeviceFormatWant::default()
        };
        assert!(want.is_any());
        assert_eq!(
            device_format_for(&card, false, &want),
            Some((at(30, nv12), true))
        );
        let want = DeviceFormatWant {
            fps_centi: Some(6000),
            canvas_fps: None,
            ..DeviceFormatWant::default()
        };
        assert_eq!(
            device_format_for(&card, false, &want),
            Some((at(60, nv12), true))
        );
    }

    fn backends(
        clock: &FakeClock,
        devices: &FakeVideoDevices,
        codecs: Arc<dyn Codecs>,
    ) -> Backends {
        Backends {
            cpu: Arc::new(FakeCapture::new(
                clock.clone(),
                FrameSize::new(64, 36).expect("size"),
            )),
            gpu: None,
            devices: Arc::new(devices.clone()),
            gpu_devices: None,
            codecs,
            cameras: Arc::new(crate::cameras::Cameras::new(Arc::new(clock.clone()))),
        }
    }

    /// The fake webcam offers 640x360 NV12 and YUY2 and 1280x720 MJPEG: with the fake
    /// codecs' decoder it opens in MJPEG, whose decoded NV12 frames the render thread
    /// reads, and without one in NV12. The capture card offers 1280x720 NV12.
    #[test]
    fn a_device_spec_opens_the_device_and_delivers_frames_rgba_reads() {
        let clock = FakeClock::new(Timebase::MICROS);
        let devices = FakeVideoDevices::new(clock.clone());
        let with: Arc<dyn Codecs> = Arc::new(FakeCodecs);
        let without: Arc<dyn Codecs> = Arc::new(NoMjpeg);
        for (codecs, spec, size) in [
            (
                &with,
                CaptureSpec::Device(None, DeviceFormatWant::default()),
                (1280, 720),
            ),
            (
                &with,
                CaptureSpec::Device(Some(FAKE_WEBCAM.into()), DeviceFormatWant::default()),
                (1280, 720),
            ),
            (
                &without,
                CaptureSpec::Device(Some(FAKE_WEBCAM.into()), DeviceFormatWant::default()),
                (640, 360),
            ),
            (
                &with,
                CaptureSpec::Device(Some(FAKE_CAPTURE_CARD.into()), DeviceFormatWant::default()),
                (1280, 720),
            ),
        ] {
            let backends = backends(&clock, &devices, Arc::clone(codecs));
            let key = crate::snapshot::CaptureKey::for_source(
                spec.clone(),
                jstream_protocol::SourceId::new("cam"),
            );
            assert_eq!(
                key.source, None,
                "a device's capture is shared, for no source"
            );
            let mut stream = start(&backends, &key).expect("the device opens");
            assert_eq!(devices.open_streams(), 1, "{spec:?}");
            clock.advance(1_000);
            let surface = stream.latest().expect("latest").expect("a frame");
            let mut rgba = Vec::new();
            let got = rgba_from_surface(&surface, &mut rgba).expect("an NV12 CPU frame");
            assert_eq!((got.width(), got.height()), size, "{spec:?}");
            assert_eq!(stream.stats().frames_captured, 1, "{spec:?}");
            drop(stream);
            assert_eq!(devices.open_streams(), 0, "{spec:?}");
        }
        let backends = backends(&clock, &devices, with);
        let nope = crate::snapshot::CaptureKey::for_source(
            CaptureSpec::Device(Some("nope".into()), DeviceFormatWant::default()),
            jstream_protocol::SourceId::new("cam"),
        );
        assert!(start(&backends, &nope).is_err());
    }

    /// #1191: NV12 is converted two pixels at a time, sharing their chroma terms, with
    /// the same values as converting each pixel on its own, an odd width's last one too.
    #[test]
    fn nv12_converts_by_pairs_as_it_does_pixel_by_pixel() {
        use jstream_media::{
            ColorInfo, ColorRange, ColorSpace, MediaTime, Plane, VideoFrame, VideoFrameInfo,
        };
        use jstream_platform::VideoSurface;
        for (width, color) in [
            (6, ColorInfo::default()),
            (5, ColorInfo::default()),
            (
                7,
                ColorInfo {
                    space: ColorSpace::Bt601,
                    range: ColorRange::Full,
                },
            ),
        ] {
            let height = 3_u32;
            let w = width as usize;
            let chroma_len = w.div_ceil(2) * 2;
            // Rows padded past the picture, with bytes that cover the range.
            let luma: Vec<u8> = (0..(w + 3) * 3).map(|i| (i * 37 % 256) as u8).collect();
            let chroma: Vec<u8> = (0..(chroma_len + 2) * 2)
                .map(|i| (i * 91 % 256) as u8)
                .collect();
            let info = VideoFrameInfo {
                size: FrameSize::new(width, height).expect("size"),
                format: PixelFormat::Nv12,
                color,
                pts: MediaTime::zero(Timebase::NANOS),
            };
            let planes = vec![
                Plane::new(luma.clone(), w + 3),
                Plane::new(chroma.clone(), chroma_len + 2),
            ];
            let frame = VideoFrame::new(info, planes).expect("an NV12 frame");
            let mut out = Vec::new();
            rgba_from_surface(&VideoSurface::Cpu(frame), &mut out).expect("NV12");
            let yuv = super::Yuv::new(color);
            let mut expected = Vec::new();
            for y in 0..height as usize {
                for x in 0..w {
                    let c = (y / 2) * (chroma_len + 2) + (x / 2) * 2;
                    expected.extend(yuv.rgba(luma[y * (w + 3) + x], chroma[c], chroma[c + 1]));
                }
            }
            assert_eq!(out, expected, "width {width}");
        }
    }

    /// Leaving the GPU path restarts a display capture on the CPU path, but not a
    /// webcam, which is on it already: a running one keeps its stream and its frame, and
    /// one still starting takes its first answer rather than opening the device a second
    /// time (#734). Each capture's size is sent once: a restart keeps it (B12).
    #[test]
    fn leaving_the_gpu_path_leaves_a_webcam_running() {
        let clock = FakeClock::new(Timebase::MICROS);
        let devices = FakeVideoDevices::new(clock.clone());
        let (size_tx, size_rx) = std::sync::mpsc::channel();
        let mut captures = spawn(
            backends(&clock, &devices, Arc::new(FakeCodecs)),
            Timebase::MICROS,
            size_tx,
        )
        .expect("the capture thread starts");
        let webcam = CaptureKey::for_source(
            CaptureSpec::Device(Some(FAKE_WEBCAM.into()), DeviceFormatWant::default()),
            jstream_protocol::SourceId::new("cam"),
        );
        let display = CaptureKey::primary();
        let wanted = BTreeSet::from([webcam.clone(), display.clone()]);
        // Ticks until `done` holds, never seeing the webcam opened twice.
        let tick_until = |captures: &mut super::RenderCaptures,
                          done: &dyn Fn(&super::RenderCaptures) -> bool|
         -> bool {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                clock.advance(1_000);
                captures.tick(&wanted, clock.now());
                assert!(devices.open_streams() <= 1, "the webcam opened twice");
                if done(captures) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        let both = |captures: &super::RenderCaptures| {
            captures.frame(&webcam).is_some() && captures.frame(&display).is_some()
        };
        // The first tick asks for both; the GPU path is left before either answers.
        captures.tick(&wanted, clock.now());
        captures.leave_gpu();
        assert!(tick_until(&mut captures, &both), "both capture");
        assert_eq!(devices.open_streams(), 1);
        let version = captures.frame(&webcam).expect("a frame").version;
        // Left again while both run: the display's frame goes, the webcam's stays.
        captures.leave_gpu();
        assert!(captures.frame(&display).is_none(), "restarted");
        assert_eq!(
            captures.frame(&webcam).map(|frame| frame.version),
            Some(version),
            "the webcam keeps its frame"
        );
        assert!(
            tick_until(&mut captures, &both),
            "the display captures again"
        );
        assert!(
            tick_until(&mut captures, &|captures| captures
                .frame(&webcam)
                .is_some_and(|frame| frame.version > version)),
            "the webcam's stream delivers on"
        );
        assert_eq!(devices.open_streams(), 1, "the same stream");
        let mut sent: Vec<CaptureKey> = size_rx.try_iter().map(|change| change.key).collect();
        sent.sort();
        let mut each = vec![webcam.clone(), display.clone()];
        each.sort();
        assert_eq!(sent, each, "one size each, kept through the restarts");
        captures.stop();
        assert_eq!(devices.open_streams(), 0);
        assert!(
            size_rx.recv().is_err(),
            "stopping closes the channel, sending nothing more"
        );
    }

    /// The render thread hands each CPU frame a newer one replaces back to its stream,
    /// so a webcam's capture thread fills that memory again instead of allocating a
    /// frame's megabytes for every frame. The frame it shows is never handed back.
    #[test]
    fn a_replaced_webcam_frame_goes_back_to_its_stream() {
        let clock = FakeClock::new(Timebase::MICROS);
        let devices = FakeVideoDevices::new(clock.clone());
        let (size_tx, _size_rx) = std::sync::mpsc::channel();
        let mut captures = spawn(
            backends(&clock, &devices, Arc::new(FakeCodecs)),
            Timebase::MICROS,
            size_tx,
        )
        .expect("the capture thread starts");
        let webcam = CaptureKey::for_source(
            CaptureSpec::Device(Some(FAKE_WEBCAM.into()), DeviceFormatWant::default()),
            jstream_protocol::SourceId::new("cam"),
        );
        let wanted = BTreeSet::from([webcam.clone()]);
        let version =
            |captures: &super::RenderCaptures| captures.frame(&webcam).map(|frame| frame.version);
        let deadline = Instant::now() + Duration::from_secs(10);
        while version(&captures).is_none() {
            assert!(Instant::now() < deadline, "the webcam delivers");
            clock.advance(1_000);
            captures.tick(&wanted, clock.now());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(devices.recycled(), 0, "its first frame replaces none");
        let first = version(&captures);
        for round in 1..=3 {
            clock.advance(1_000);
            captures.tick(&wanted, clock.now());
            assert_eq!(devices.recycled(), round, "one handed back per new frame");
        }
        assert!(version(&captures) > first);
        // A tick with no new frame hands nothing back.
        captures.tick(&wanted, clock.now());
        assert_eq!(devices.recycled(), 3);
        captures.stop();
    }

    /// The fake devices "on the compositor's device": the same devices (clones share
    /// them, so a device open on either path counts in `open_streams`), counting the
    /// opens asked of it, and refusing every one when `refuse` is set.
    #[derive(Clone)]
    struct OnGpu {
        devices: FakeVideoDevices,
        opens: Arc<AtomicUsize>,
        refuse: bool,
    }

    impl OnGpu {
        fn new(devices: &FakeVideoDevices, refuse: bool) -> Self {
            Self {
                devices: devices.clone(),
                opens: Arc::default(),
                refuse,
            }
        }
    }

    impl VideoDevices for OnGpu {
        fn devices(&self) -> Result<Vec<VideoDeviceInfo>, PlatformError> {
            self.devices.devices()
        }
        fn formats(&self, device: &DeviceId) -> Result<Vec<VideoDeviceFormat>, PlatformError> {
            self.devices.formats(device)
        }
        fn open(
            &self,
            device: &DeviceId,
            format: &VideoDeviceFormat,
            decoder: Option<Box<dyn CaptureDecoder>>,
        ) -> Result<Box<dyn CaptureStream>, PlatformError> {
            assert!(
                !format.encoding.is_compressed() && decoder.is_none(),
                "the GPU path is never asked for a compressed format"
            );
            self.opens.fetch_add(1, Ordering::Relaxed);
            if self.refuse {
                return Err(PlatformError::Unsupported {
                    what: "this format on the GPU path".into(),
                });
            }
            self.devices.open(device, format, None)
        }
    }

    /// With a device backend on the compositor's device, an uncompressed format opens
    /// there; MJPEG, decoded on the CPU, never asks it; and a format it refuses opens on
    /// the CPU path instead, in the same format.
    #[test]
    fn a_device_opens_on_the_gpu_path_when_the_backend_there_takes_its_format() {
        let clock = FakeClock::new(Timebase::MICROS);
        let devices = FakeVideoDevices::new(clock.clone());
        let webcam = CaptureKey::for_source(
            CaptureSpec::Device(Some(FAKE_WEBCAM.into()), DeviceFormatWant::default()),
            jstream_protocol::SourceId::new("cam"),
        );
        let with: Arc<dyn Codecs> = Arc::new(FakeCodecs);
        let without: Arc<dyn Codecs> = Arc::new(NoMjpeg);
        for (codecs, refuse, gpu, asked, size) in [
            (&without, false, true, 1, (640, 360)),
            (&with, false, false, 0, (1280, 720)),
            (&without, true, false, 1, (640, 360)),
        ] {
            let on_gpu = OnGpu::new(&devices, refuse);
            let mut backends = backends(&clock, &devices, Arc::clone(codecs));
            backends.gpu_devices = Some(Arc::new(on_gpu.clone()));
            let mut opened = start_on(&backends, &webcam).expect("the device opens");
            assert_eq!(opened.gpu, gpu, "refuse {refuse}, size {size:?}");
            assert_eq!(on_gpu.opens.load(Ordering::Relaxed), asked);
            assert_eq!(devices.open_streams(), 1, "opened once");
            clock.advance(1_000);
            let surface = opened.stream.latest().expect("latest").expect("a frame");
            let got = rgba_from_surface(&surface, &mut Vec::new()).expect("a frame");
            assert_eq!((got.width(), got.height()), size);
            drop(opened);
            assert_eq!(devices.open_streams(), 0);
        }
    }

    /// Leaving the GPU path restarts a webcam that is on it on the CPU path, closed
    /// before it is opened again: one running, and one still starting whose answer comes
    /// from the GPU path.
    #[test]
    fn leaving_the_gpu_path_moves_a_webcam_on_it_to_the_cpu() {
        let clock = FakeClock::new(Timebase::MICROS);
        let devices = FakeVideoDevices::new(clock.clone());
        let webcam = CaptureKey::for_source(
            CaptureSpec::Device(Some(FAKE_WEBCAM.into()), DeviceFormatWant::default()),
            jstream_protocol::SourceId::new("cam"),
        );
        let wanted = BTreeSet::from([webcam.clone()]);
        let on_cpu = |captures: &super::RenderCaptures| {
            matches!(
                captures.slots.get(&webcam).map(|slot| &slot.state),
                Some(State::Running { gpu: false, .. })
            ) && captures.frame(&webcam).is_some()
        };
        let on_gpu = |captures: &super::RenderCaptures| {
            matches!(
                captures.slots.get(&webcam).map(|slot| &slot.state),
                Some(State::Running { gpu: true, .. })
            ) && captures.frame(&webcam).is_some()
        };
        for left_while_starting in [false, true] {
            let gpu = OnGpu::new(&devices, false);
            let mut backends = backends(&clock, &devices, Arc::new(NoMjpeg));
            backends.gpu_devices = Some(Arc::new(gpu.clone()));
            let (size_tx, _sizes) = std::sync::mpsc::channel();
            let mut captures =
                spawn(backends, Timebase::MICROS, size_tx).expect("the capture thread starts");
            captures.set_on_gpu(true);
            let tick_until = |captures: &mut super::RenderCaptures,
                              done: &dyn Fn(&super::RenderCaptures) -> bool|
             -> bool {
                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    clock.advance(1_000);
                    captures.tick(&wanted, clock.now());
                    assert!(devices.open_streams() <= 1, "the webcam opened twice");
                    if done(captures) {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                false
            };
            if left_while_starting {
                // The start reaches the capture thread before the GPU backend is
                // dropped, so it opens on the GPU path.
                captures.tick(&wanted, clock.now());
                captures.leave_gpu();
            } else {
                assert!(tick_until(&mut captures, &on_gpu), "on the GPU path");
                captures.leave_gpu();
                assert!(captures.frame(&webcam).is_none(), "restarted");
            }
            assert!(
                tick_until(&mut captures, &on_cpu),
                "on the CPU path, left while starting: {left_while_starting}"
            );
            assert_eq!(
                gpu.opens.load(Ordering::Relaxed),
                1,
                "opened on the GPU once"
            );
            assert_eq!(devices.open_streams(), 1);
            captures.stop();
            assert_eq!(devices.open_streams(), 0);
        }
    }

    /// One drop count per tick, for a capture read with `reads`: whether each read
    /// took a new frame, and how many frames were replaced before it.
    fn drops(reads: &[(bool, u64)]) -> u64 {
        let mut pace = super::Pace::default();
        let mut skipped = 0;
        reads
            .iter()
            .map(|&(fresh, replaced)| {
                skipped += replaced;
                pace.read(fresh, skipped);
                pace.found
            })
            .sum()
    }

    /// #1555 and #1552: a 60 fps webcam on a 30 fps canvas replaces every other frame,
    /// and none of them could have been shown, so none is a drop, jitter and all.
    #[test]
    fn a_capture_faster_than_the_canvas_drops_nothing() {
        let steady = [(true, 1); 300];
        assert_eq!(drops(&steady), 0);
        // Two frames land in one tick and three in the next, or the other way round.
        let jittery: Vec<_> = (0..300)
            .map(|tick| (true, [1, 0, 2, 1, 1, 2, 0][tick % 7]))
            .collect();
        assert_eq!(drops(&jittery), 0);
    }

    /// A drop is a replaced frame beside a repeat: the canvas could have shown it.
    #[test]
    fn a_replacement_beside_a_repeat_is_one_drop() {
        // Matching rates with jitter: two frames in one tick, none in the next.
        assert_eq!(drops(&[(true, 0), (true, 1), (false, 0), (true, 0)]), 1);
        // The repeat first, then a tick that replaced two: still one frame could fill it.
        assert_eq!(drops(&[(true, 0), (false, 0), (true, 2), (true, 0)]), 1);
        // A tick with no new frame that saw frames replaced.
        assert_eq!(drops(&[(true, 0), (false, 1), (true, 0)]), 1);
        // A 30 fps capture on a 60 fps canvas repeats every other tick, and drops nothing.
        let half: Vec<_> = (0..300).map(|tick| (tick % 2 == 0, 0)).collect();
        assert_eq!(drops(&half), 0);
        // A fast capture that stalls a tick drops one frame per stall.
        let stalls: Vec<_> = (0..300)
            .map(|tick| {
                if tick % 30 == 0 {
                    (false, 0)
                } else {
                    (true, 1)
                }
            })
            .collect();
        assert_eq!(drops(&stalls), 10);
    }

    /// Captures of one device in different formats read the same frames: a drop of the
    /// device counts once. Other captures count each.
    #[test]
    fn a_devices_drops_count_once_across_its_captures() {
        let source = jstream_protocol::SourceId::new("s");
        let device = |target: Option<&str>, fps: Option<u32>| {
            CaptureKey::for_source(
                CaptureSpec::Device(
                    target.map(str::to_owned),
                    DeviceFormatWant {
                        fps_centi: fps,
                        ..DeviceFormatWant::default()
                    },
                ),
                source.clone(),
            )
        };
        let display = CaptureKey::for_source(CaptureSpec::Display(None), source.clone());
        let window = CaptureKey::for_source(CaptureSpec::Window(Some("w".into())), source.clone());
        let keys = BTreeSet::from([
            (device(Some("cam"), None), 1),
            (device(Some("cam"), Some(3000)), 1),
            (device(Some("other"), None), 0),
            (device(Some("other"), Some(6000)), 1),
            (device(None, None), 1),
            (display, 1),
            (window, 1),
        ]);
        let found = keys.iter().map(|(key, drops)| (key, *drops));
        assert_eq!(super::once_per_device(found), 5);
    }
}
