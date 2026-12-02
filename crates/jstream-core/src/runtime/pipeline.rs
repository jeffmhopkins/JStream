//! Starts and stops the program stage every running output shares, and each output's
//! own threads.
//!
//! Each capture is a platform mailbox, read by the render thread: one per display and
//! window the program mix shows, started and stopped as it changes ([`RenderCaptures`],
//! on the `jstream-capture` thread). When the platform's
//! GPU interop opens a device and the capture backend can deliver frames on it, the
//! render thread composites on that device and samples each captured texture where it
//! is; otherwise it composites on a device of its own and uploads CPU frames
//! ([`open_capture`]). It composites the program mix from the render snapshot the
//! control side published ([`RenderHub`]). An encoder session that takes GPU frames
//! gets each frame converted to NV12 in one of the platform's encode targets, with no
//! CPU copy; the other sessions and the virtual cameras get it read back as CPU RGBA,
//! and a mix none of them is fed is not read back. What it lets go of (a replaced snapshot,
//! GPU images past their frame fence, a finished encoder session's input) goes to the
//! program stage's `jstream-collector` thread (R-RT-003), and so does a finished
//! session's input the mixer thread lets go of. The mixer thread polls the engine
//! clock. Encode threads live inside the encoder sessions. The output thread muxes
//! FLV and publishes it, or muxes fragmented MP4 and writes it to a recording file
//! ([`Sink`]). A virtual camera has no encoder session: the render thread sends the
//! program frames to its camera thread through a [`VcamTap`], over bounded channels,
//! and the camera thread publishes them. None of those threads lock the engine's
//! collection.
//!
//! The render and mixer threads catch a panic at their thread boundary, and every
//! fatal error on the render, mixer and output threads goes to the same channel, so
//! the publish watcher settles `failed` instead of leaving an output `active` with a
//! dead stage (R-RT-006). The output thread also reports there when the publish link
//! goes down and comes back, which the watcher turns into `reconnecting` and `active`.
//!
//! A stop gives the output thread [`STOP_DRAIN`] to send what the encoders have
//! queued. Past that deadline it abandons the rest, counts it as dropped and closes
//! the publish target, so a peer that has stopped reading cannot hold `output.stop`.
//! The stop waits for a publishing output thread only until that deadline plus
//! [`OUTPUT_GRACE`]: a publish target that blocks in a send without honouring the
//! deadline is left to its thread, which ends once the send returns (#138). The stop
//! then drops and counts what is still queued for that thread itself, so the final
//! `stats.tick` has it (#385).

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jstream_audio::{BusControl, Mixer, MixerConfig, OutputTapId};
use jstream_encode::{
    AudioInput, AudioSession, EncodeError, PushError, SessionOptions, SessionRegistry,
    SessionStats, StreamEnd, SubscriberStats, Subscription, VideoInput, VideoPath, VideoSession,
};
use jstream_media::{
    AudioBuffer, AudioFormat, ChannelLayout, Codec, ColorInfo, ColorRange, ColorSpace, FrameSize,
    MediaTime, PixelFormat, Plane, Rounding, SampleFormat, Timebase, VideoFrame, VideoFrameInfo,
};
use jstream_platform::wgpu;
use jstream_platform::{
    AudioEncoderConfig, AudioIo, Backends, Capture, CodecInfo, CodecRole, Codecs, GpuContext,
    GpuFrame, GpuInterop, HardwarePreference, MediaClock, RaisedThread, RateControl,
    ThreadPriority, ThreadRole, VcamFormat, VideoDevices, VideoEncoderConfig, VideoSurface,
};
use jstream_protocol::{
    EncoderProfile, EncoderProfileId, HardwarePreference as ProfileHardware, OutputId, OutputKind,
    ProfileStream, ProtocolError, RateControl as ProfileRate, SceneId, VideoCodec, VideoMixId,
};
use jstream_render::{
    Compositor, Copier, Downscaled, Downscaler, Nv12Converter, Nv12Pass, Nv12Planes, Nv12Target,
    OpenOptions, ReadbackFormat, ReadbackRing, Reclaimed, RenderError, ResourceCache,
};
use jstream_sources::AudioScopes;

use crate::audio::{MasterMetering, MixerHandles, MonitorRoute, ScopeTaps, TapFeed};
use crate::audio_sources::{AudioInputs, Wanted};
use crate::chain::Chains;
use crate::drops::{
    AudioBusDrops, AudioEncodeDrops, DropGuard, DropSnapshot, FnDropSource, VideoEncodeDrops,
    capture_drops, encode_frame_drops, output_packet_drops, render_tick_drops,
};
use crate::engine::Engine;
use crate::lock;
use crate::output_stats::{MeterGuard, OutputSample, ReadSample, SentCounters};
use crate::profile::{
    DrawMeter, MixerGuard, MixerMeter, MixerSource, Phase, StreamGuard, StreamMeter, StreamTotals,
    streams,
};
use crate::quality::{ProbeJob, ProbeTap};
use crate::runtime::captures::{self, RenderCaptures};
use crate::runtime::sink::{Destination, Sink, StreamInfo};
use crate::runtime::vcam::{VcamOut, VcamSlot, VcamTap, camera_channels, run_camera};
use crate::runtime::{
    Collector, Garbage, LinkState, LivePublish, OpenPublish, RenderHub, RenderReader,
    RenderSnapshot, SceneShots, WarmModels, WarmStills,
};
use crate::snapshot::{self, CaptureImage, CaptureKey, Captures, GpuKey, LiveParams, Shot, View};

/// Numerator of a base-rate frame period. The denominator is the collection's base
/// frame rate, 30 by default and 60 when it opts in (ADR-0119).
pub(crate) const FRAME_NUM: u32 = 1;
/// The default base frame rate, for a stage that has not been told otherwise.
pub(crate) const FRAME_DEN: u32 = jstream_protocol::DEFAULT_BASE_FPS;

/// The rate a virtual camera offers. The Windows contract is 1080p BGRA at 30 fps
/// (`jstream-vcam-windows` paces samples to that). A faster base rate feeds it every
/// `base_fps / VCAM_FPS` tick; both allowed rates divide evenly.
pub(crate) const VCAM_FPS: u32 = 30;

const _: () = assert!(
    VCAM_FPS > 0
        && jstream_protocol::DEFAULT_BASE_FPS.is_multiple_of(VCAM_FPS)
        && jstream_protocol::FAST_BASE_FPS.is_multiple_of(VCAM_FPS)
);

/// The base frame period at `fps`: what a frame may take for the program to keep up
/// (ADR-0103).
pub(crate) fn frame_budget_at(fps: u32) -> Duration {
    Duration::from_secs(u64::from(FRAME_NUM)) / fps.max(1)
}

/// The default base frame period.
pub(crate) fn frame_budget() -> Duration {
    frame_budget_at(FRAME_DEN)
}
const SAMPLE_RATE: u32 = 48_000;
/// How long `output.start` waits for the render thread to open the compositor, on the
/// platform's GPU context or, without one, hardware first with the software adapter as
/// the fallback, unless the engine
/// was given another bound. It only keeps a stuck adapter from blocking the call
/// forever; a slower open is not a pipeline fault.
pub(crate) const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Composite errors in a row that the render thread rides out by repeating the last
/// frame. One more reports the output failed: one second at `fps`.
fn max_draw_errors(fps: u32) -> u32 {
    fps.max(1)
}

/// Composite errors in a row on the platform's GPU context after which the render thread
/// leaves it ([`Switch`]), well before [`max_draw_errors`] would fail the output. A
/// third of a second at `fps`, so one bad frame does not cost the GPU path.
fn gpu_fallback_errors(fps: u32) -> u32 {
    fps.max(1) / 3
}
/// Device losses within [`LOSS_WINDOW`] that end the drawing: the render thread opens a
/// new device after each of the first two, and fails the output at the third
/// (#349's decision: a GPU that keeps resetting is not retried for ever).
const MAX_DEVICE_LOSSES: usize = 3;
/// How far back [`MAX_DEVICE_LOSSES`] counts.
const LOSS_WINDOW: Duration = Duration::from_secs(60);
/// How long a stop lets the output thread send the packets still queued, counted from
/// the moment it sees the stop flag. What is left after that is dropped and counted, and
/// the publish target is told the same deadline ([`LivePublish::stop_by`]), so a stalled
/// peer cannot hold `output.stop` much longer than this.
pub(crate) const STOP_DRAIN: Duration = Duration::from_secs(2);
/// How long past the [`STOP_DRAIN`] deadline a stop still waits for a publishing output
/// thread: time to drop what is queued and close the target. A thread that has not
/// ended by then is blocked in the target, and the stop returns without it.
const OUTPUT_GRACE: Duration = Duration::from_millis(500);

/// Composites one tick on the render thread: each [`MixFrame`] that is `due`, from the
/// render snapshot's [`Shot`] at the frame's size, with the live values in [`LiveParams`]
/// applied and `display` and `window` sources showing their captures (or, with no scene
/// to draw, the primary display's filling the canvas fitted to the frame, or black when
/// there is none yet), read back as RGBA8 into its `out` (replacing its contents) when
/// the frame asks for the `readback`, and converted into its `nv12` encode target when
/// it has one, as it is at the tick's time on the media clock (a running transition
/// samples it). Returns the GPU images its cache let go of, for the collector. Opened on
/// the render thread, except the one a fallback from the GPU path opens on a thread of
/// its own so it can be given a deadline ([`Switch`]), and then used only on the render
/// thread.
pub(crate) type DrawFn = Box<
    dyn Send
        + FnMut(
            &Shot,
            &SceneShots,
            &LiveParams,
            &dyn Captures,
            &mut [MixFrame],
            MediaTime,
            &mut DrawMeter,
            (&WarmModels, &WarmStills),
        ) -> Result<Option<Reclaimed>, DrawError>,
>;

/// Why a [`DrawFn`] drew nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DrawError {
    /// This frame failed; the next may not. Counted toward [`MAX_DRAW_ERRORS`].
    Failed(String),
    /// The compositor's device is lost (`Compositor::lost`): nothing it holds comes back,
    /// so the render thread opens a new one at once ([`Switch`], #349).
    Lost(String),
}

impl From<String> for DrawError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl std::fmt::Display for DrawError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(error) => f.write_str(error),
            Self::Lost(why) => write!(f, "the GPU device was lost ({why})"),
        }
    }
}

/// One picture the render thread draws for the encoder sessions it feeds: a video mix
/// (or the program, for `None`) at a size, every `divisor`th base tick.
#[derive(Debug)]
pub(crate) struct MixFrame {
    /// The mix it shows. `None` is the program mix of an output that shows no mix.
    pub(crate) mix: Option<VideoMixId>,
    /// Its size in pixels.
    pub(crate) size: FrameSize,
    /// It is drawn on every `divisor`th base tick, or on the first one after that when
    /// the render thread skipped it ([`Frames::schedule`]).
    pub(crate) divisor: u32,
    /// The output whose own video chain it runs through, or `None` when it is shared.
    /// It is drawn on its own even when another frame shows the same mix.
    pub(crate) owner: Option<OutputId>,
    /// Whether it has been drawn once. Its first draw makes what every later one uses
    /// (pipelines, layers, uploads, encode targets), so it can take many ticks.
    pub(crate) primed: bool,
    /// This tick draws it for the first time: it is drawn, and nothing of it is read
    /// back or pushed, so its sessions' first frame is one the next follows on time.
    pub(crate) priming: bool,
    /// A monitored scene it shows instead of a mix, for a preview stream (ADR-0117 §6):
    /// drawn from the scene's own snapshot, before any output stage, after every mix,
    /// and skipped (and counted) on a tick that has already used its period.
    pub(crate) scene: Option<SceneId>,
    /// For a monitored scene, when this tick's period ends: one not begun by then is
    /// skipped ([`Frames::draw`]).
    pub(crate) deadline: Option<Instant>,
    /// Whether this tick draws it.
    pub(crate) due: bool,
    /// The first base tick it is due on again.
    pub(crate) next: u64,
    /// Whether this tick reads it back into `out`: a session on the CPU path or a
    /// virtual camera is fed it, or a quality probe is armed on a GPU session it feeds
    /// (ADR-0145). Without, `out` is left as it was.
    pub(crate) readback: bool,
    /// Whether it is read back as NV12, converted on the GPU first (ADR-0117 §4): only
    /// encoder sessions take it, which encode NV12, and its size is even. Otherwise
    /// RGBA8, as a virtual camera and a JPEG or PNG stream take it.
    pub(crate) planar: bool,
    /// Where it is read back: at `size` once a readback the draw recorded has finished,
    /// a tick or two after it was drawn (ADR-0117 §4), in NV12 when `out_planar` says
    /// so and RGBA8 otherwise.
    pub(crate) out: Vec<u8>,
    /// Whether `out` holds NV12, set with `ready`.
    pub(crate) out_planar: bool,
    /// Frames read back on the same tick as `out` but drawn before it, oldest first,
    /// each with the time it was drawn for and whether it is NV12. A readback's latency
    /// varies, so two can finish in one tick: each still goes out (ADR-0117 §4), the
    /// older ones just before the newest.
    pub(crate) earlier: Vec<(MediaTime, Vec<u8>, bool)>,
    /// How many of `earlier` [`MixFrame::push_time`] dropped, at the front: those at or
    /// before the last frame pushed, or all of them on a tick that pushes no fresh frame.
    earlier_dropped: usize,
    /// The buffer a readback ring copies its next frame into, swapped with `out` as
    /// each frame lands, so a steady tick allocates nothing.
    pub(crate) landing: Vec<u8>,
    /// Whether the mix's `shown` frame is NV12: `out_planar`, moved with it.
    pub(crate) shown_planar: bool,
    /// Buffers that were the mix's `shown` frame and that a reader may still hold (a
    /// session's queue, a picture stream): a shown frame is shared with its readers, not
    /// copied for each. One comes back as `out` once only the mix holds it, so a steady
    /// run allocates nothing; beyond [`RETIRED_BUFFERS`] the oldest goes to the collector.
    retired: Vec<Arc<Vec<u8>>>,
    /// Set by the draw when `out` holds a frame newly read back, to the time it was
    /// drawn for: the pts it goes out with.
    pub(crate) ready: Option<MediaTime>,
    /// Set by [`Frames::draw`] when it moves a newly read frame into `shown`, to its
    /// time, until [`MixFrame::push_time`] takes it.
    pub(crate) fresh: Option<MediaTime>,
    /// Set by the draw when this tick's frame went into a readback still on its way:
    /// the tick pushes nothing rather than repeat the frame before it. Cleared by
    /// [`MixFrame::push_time`].
    pub(crate) awaiting: bool,
    /// The time of the last frame pushed from `shown`, which the next one must pass.
    pushed: Option<MediaTime>,
    /// This tick's [`MixFrame::push_time`].
    pub(crate) push_at: Option<MediaTime>,
    /// Whether `push_at` is a frame newly read back, at the time it was drawn for,
    /// rather than the last one repeated: only such a frame is the reference of the GPU
    /// frame of its draw (ADR-0145).
    pub(crate) push_fresh: bool,
    /// Ticks this mix was not read back because every readback buffer was still on its
    /// way (R-RT-004), counted by the draw.
    pub(crate) unread: u64,
    /// Whether this tick reads it back only for a quality probe of a GPU session, which
    /// is sent every frame whether or not the readback keeps up: its `unread` are no
    /// dropped frames, so [`MixFrame::take_unread`] counts none (ADR-0145).
    pub(crate) probe_only: bool,
    /// The platform's NV12 encode target on the compositor's device to convert it into
    /// this tick (ARCH › GPU pipeline, step 4), for the sessions on the GPU path.
    pub(crate) nv12: Option<GpuFrame>,
    /// Whether its sessions on the GPU path miss this tick's frame, so it has no `nv12`
    /// target: every target was held ([`Frames::prepare`]), or the GPU had not finished
    /// the conversions of [`FRAMES_IN_FLIGHT`] earlier ticks, as the draw found
    /// ([`EncodeFlights`]). Taken by [`Frames::draw`], which counts it.
    pub(crate) starved: bool,
    /// Whether only this machine sees it: a monitored scene, or the program at a size
    /// only preview streams take. Set by [`Frames::prepare`]. It gives way to the
    /// outputs' pictures while the GPU is behind ([`yields`]).
    pub(crate) local: bool,
    /// How many due ticks in a row it has given way.
    yielded: u32,
    /// The frame of this tick's mixes it is scaled down from instead of drawn: a larger
    /// picture of the same mix, set by [`Frames::schedule`] for a picture only preview
    /// streams take ([`scale_source`]). It is due only on the ticks that one is, so the
    /// scene is drawn once and the preview gets its frame scaled.
    pub(crate) scaled_from: Option<usize>,
}

impl MixFrame {
    /// The time this tick pushes `shown` at, to the sessions on the CPU path and a
    /// virtual camera, or `None` for no push. A due frame newly read back goes out with
    /// the time it was drawn for, so a readback's latency never shifts it from audio;
    /// one whose readback is on its way pushes nothing; otherwise, and always on a
    /// broken stage, the last frame repeats at `due`. Never a time at or before the last
    /// one pushed: a readback that lands after a repeat is dropped.
    fn push_time(&mut self, due: MediaTime, broken: bool) -> Option<MediaTime> {
        let fresh = self.fresh.take();
        let awaiting = std::mem::take(&mut self.awaiting);
        self.push_fresh = false;
        if !self.due {
            return None;
        }
        // The frames read back before the newest go first, each past the last pushed;
        // without a fresh frame to follow, none goes.
        let pushed = self.pushed;
        self.earlier_dropped = match fresh {
            Some(_) if !broken => self
                .earlier
                .iter()
                .take_while(|(pts, ..)| pushed.is_some_and(|pushed| *pts <= pushed))
                .count(),
            _ => self.earlier.len(),
        };
        self.unread += self.earlier_dropped as u64;
        if let Some((pts, ..)) = self.earlier[self.earlier_dropped..].last() {
            self.pushed = Some(*pts);
        }
        let at = match fresh {
            Some(pts) if !broken => {
                self.push_fresh = true;
                pts
            }
            _ if awaiting && !broken => return None,
            _ => due,
        };
        if self.pushed.is_some_and(|pushed| at <= pushed) {
            // A frame read back after a repeat already went out past it: dropped, and
            // counted (R-RT-004).
            if fresh.is_some() {
                self.unread += 1;
            }
            return None;
        }
        self.pushed = Some(at);
        Some(at)
    }

    /// The frames read back before the newest that go out this tick, oldest first:
    /// [`MixFrame::earlier`] past those [`MixFrame::push_time`] dropped.
    fn earlier_pushed(&self) -> impl Iterator<Item = &(MediaTime, Vec<u8>, bool)> {
        self.earlier.iter().skip(self.earlier_dropped)
    }

    /// Lets go of this tick's [`MixFrame::earlier`] frames once pushed: a buffer goes
    /// back to `landing` while that has none, and otherwise to `free`, so the render
    /// thread frees nothing (R-RT-003).
    fn recycle_earlier(&mut self, mut free: impl FnMut(Garbage)) {
        self.earlier_dropped = 0;
        for (_, pixels, _) in self.earlier.drain(..) {
            if self.landing.capacity() == 0 {
                self.landing = pixels;
            } else {
                free(Garbage::Pixels(pixels));
            }
        }
        while self.retired.len() > RETIRED_BUFFERS {
            free(Garbage::Shared(self.retired.remove(0)));
        }
    }

    /// Takes `shown`, the mix's shown frame until now, and returns a buffer to read the
    /// next frame back into: one of the retired buffers no reader holds any more, or an
    /// empty one, which the readback's copy then sizes.
    fn retire(&mut self, shown: Arc<Vec<u8>>) -> Vec<u8> {
        self.retired.push(shown);
        let free = self
            .retired
            .iter()
            .position(|buffer| Arc::strong_count(buffer) == 1);
        free.and_then(|at| Arc::try_unwrap(self.retired.swap_remove(at)).ok())
            .unwrap_or_default()
    }

    /// A frame of `mix` not yet drawn or due.
    fn new(
        mix: Option<VideoMixId>,
        size: FrameSize,
        divisor: u32,
        owner: Option<OutputId>,
    ) -> Self {
        Self {
            mix,
            size,
            divisor,
            owner,
            primed: false,
            priming: false,
            scene: None,
            deadline: None,
            due: false,
            next: 0,
            readback: false,
            planar: false,
            out: Vec::new(),
            out_planar: false,
            earlier: Vec::new(),
            earlier_dropped: 0,
            landing: Vec::new(),
            shown_planar: false,
            retired: Vec::new(),
            ready: None,
            fresh: None,
            awaiting: false,
            pushed: None,
            push_at: None,
            push_fresh: false,
            unread: 0,
            probe_only: false,
            nv12: None,
            starved: false,
            local: false,
            yielded: 0,
            scaled_from: None,
        }
    }

    /// This tick's frames not read back, and resets them: those an output or a
    /// virtual camera missed, which go into the published drops (R-RT-004), then those
    /// only this machine's preview streams missed (#1690), which don't. A readback
    /// only for a probe drops no frame, so it counts none.
    fn take_unread(&mut self) -> (u64, u64) {
        let unread = std::mem::take(&mut self.unread);
        match (self.probe_only, self.local) {
            (true, _) => (0, 0),
            (false, true) => (0, unread),
            (false, false) => (unread, 0),
        }
    }
}

/// The frame of `mixes` that the one at `at` is scaled down from rather than drawn
/// ([`MixFrame::scaled_from`]): for a picture of a mix that only preview streams take
/// (`taps`), the largest other picture of the same mix and output chain that is at
/// least as large along each axis and has the same shape, to within a pixel. That one
/// is never scaled itself, since a larger one would be the first's source too. `None`
/// for a monitored scene, a picture an output or a virtual camera takes, or one with no
/// larger picture to scale: drawing it at its own size is then the cheaper way.
fn scale_source(mixes: &[MixFrame], taps: &[Vec<VideoTap>], at: usize) -> Option<usize> {
    let frame = &mixes[at];
    let previews = &taps[at];
    if frame.scene.is_some() || previews.is_empty() || !previews.iter().all(|tap| tap.local) {
        return None;
    }
    let (w, h) = (
        u64::from(frame.size.width()),
        u64::from(frame.size.height()),
    );
    mixes
        .iter()
        .enumerate()
        .filter(|(from, source)| {
            let (sw, sh) = (
                u64::from(source.size.width()),
                u64::from(source.size.height()),
            );
            *from != at
                && source.scene.is_none()
                && source.mix == frame.mix
                && source.owner == frame.owner
                && source.size != frame.size
                && sw >= w
                && sh >= h
                // The same shape: a frame drawn at another shape is fitted inside it,
                // which a scale would stretch.
                && (sw * h).abs_diff(sh * w) <= sw.max(sh)
        })
        .max_by_key(|(_, source)| u64::from(source.size.width()) * u64::from(source.size.height()))
        .map(|(from, _)| from)
}

/// Whether only this machine sees a picture ([`MixFrame::local`]): a monitored `scene`,
/// or one nothing but preview streams takes. An output's session, or a virtual camera
/// that has it `held`, makes it the stream's own picture.
fn only_local(scene: bool, held: bool, taps: &[VideoTap]) -> bool {
    scene || (!held && !taps.is_empty() && taps.iter().all(|tap| tap.local))
}

/// Whether a due tick's picture is left undrawn so the outputs' get the GPU: a `local`
/// one ([`MixFrame::local`]), while the GPU has not finished the tick before (`busy`).
/// `yielded` counts its ticks in a row: after [`LOCAL_YIELD_TICKS`] it is drawn anyway,
/// so a preview under a GPU that never catches up still moves. The caller counts the
/// tick (R-RT-004). On the frame's fields, so the draw can hold its others.
fn yields(local: bool, busy: bool, yielded: &mut u32) -> bool {
    if local && busy && *yielded < LOCAL_YIELD_TICKS {
        *yielded += 1;
        true
    } else {
        *yielded = 0;
        false
    }
}

/// The most buffers a mix keeps that were its shown frame and that a reader may still
/// hold ([`MixFrame::retire`]): a session's queue and the frame its encoder reads, and
/// a few more for the picture streams. Past it a buffer is the collector's to free.
const RETIRED_BUFFERS: usize = 8;

/// How many ticks' encode-target conversions the GPU may still be running when the
/// render thread records another: it records frame N while the GPU runs N − 1
/// (ADR-0117 §1).
pub(crate) const FRAMES_IN_FLIGHT: usize = 2;

/// How many due ticks in a row a picture only this machine sees gives way to the
/// outputs' while the GPU is behind ([`yields`]): at 30 frames a second a
/// preview that always yields still shows about two a second.
pub(crate) const LOCAL_YIELD_TICKS: u32 = 15;

/// The ticks whose encode-target conversions the GPU has not finished, for one draw's
/// compositor. Nothing else holds a GPU-path mix's composites back: an encoder lets go
/// of a target as soon as its copy is queued, and a full session queue drops a frame
/// already drawn. So on a GPU slower than the frame rate, every tick's work would queue
/// behind the last, the encoder's copies behind all of it, and a frame would reach the
/// encoder later and later. Counting the conversions out and back keeps the queue at
/// [`FRAMES_IN_FLIGHT`], as a full readback ring does for a mix read back.
///
/// A conversion counts as finished when wgpu says the submit it was in is done, which
/// it does on a poll of the device: the draw polls once a tick, without waiting
/// (`Compositor::lost`). On a lost device the count may never come back down; the draw
/// reports the loss before it asks.
#[derive(Clone, Debug, Default)]
pub(crate) struct EncodeFlights(Arc<AtomicUsize>);

impl EncodeFlights {
    /// Whether [`FRAMES_IN_FLIGHT`] ticks' conversions are still running: the GPU is
    /// behind, and this tick records none.
    fn behind(&self) -> bool {
        self.0.load(Ordering::Acquire) >= FRAMES_IN_FLIGHT
    }

    /// Whether any counted submit is still running.
    fn flying(&self) -> bool {
        self.0.load(Ordering::Acquire) > 0
    }

    /// Counts this tick's conversions, the last of which `queue`'s latest submit
    /// holds, until the GPU has finished that submit. Another thread's submit on a
    /// shared queue may have followed it; the count then comes down with that one.
    fn launch(&self, queue: &wgpu::Queue) {
        self.0.fetch_add(1, Ordering::AcqRel);
        let flying = Arc::clone(&self.0);
        queue.on_submitted_work_done(move || {
            flying.fetch_sub(1, Ordering::AcqRel);
        });
    }

    /// The count itself, for a test to stand in for a GPU that has fallen behind.
    #[cfg(test)]
    pub(crate) fn counter(&self) -> &Arc<AtomicUsize> {
        &self.0
    }
}

/// Encode targets the render thread converts one feed into. A target is written again
/// only once the ring holds its only clone (`jstream-platform` README › GPU frames):
/// every frame queued from it has been read or dropped. A session queues up to
/// [`SessionOptions::input_capacity`] frames and its encoder reads one more, so with
/// one session keeping up there is always a free target; when none is free, the tick's
/// frame is dropped for the feed's GPU sessions ([`EncodeRing::next`]).
fn encode_ring_len() -> usize {
    SessionOptions::default().input_capacity + 2
}

/// A GPU session's ring of encode targets at `size`, allocated on the thread that opens
/// it rather than on the render thread, where a platform's shared textures can take
/// long enough to hold up a tick (#1689). Empty when any refuses: the render thread
/// then allocates the ring on its first tick for the session, and reports a refusal.
fn encode_targets(gpu: &dyn GpuInterop, context: &GpuContext, size: FrameSize) -> Vec<GpuFrame> {
    let mut targets = Vec::with_capacity(encode_ring_len());
    for _ in 0..encode_ring_len() {
        match gpu.encode_target(context, size) {
            Ok(target) => targets.push(target),
            Err(err) => {
                tracing::debug!(error = %err, "an encode target could not be allocated ahead");
                return Vec::new();
            }
        }
    }
    targets
}

/// Opens the render thread's [`DrawFn`], on that thread, on the platform's GPU context
/// when the pipeline has one. The engine's opens the wgpu compositor on that context,
/// or without one on a hardware adapter first ([`gpu_draw`]). Tests inject [`cpu_draw`]
/// (or a variant) so the pipeline runs without an adapter.
pub(crate) type OpenDraw = Arc<dyn Fn(Option<&GpuContext>) -> Result<DrawFn, String> + Send + Sync>;

/// A CPU stand-in for [`gpu_draw`]: each due frame copies the first capture the shot
/// places when that is an RGBA8 frame, scaled nearest-neighbour to the frame's size, or
/// fills black, which is what the GPU path draws for a collection with no scene. A
/// monitored scene's frame reads the scene's shot instead, and draws nothing while the
/// scene isn't planned. It ignores the mixes, draws only the frames that ask for the readback,
/// and never writes an encode target. Tests use it to run the pipeline without a wgpu
/// adapter
/// ([`Engine::with_cpu_compositor`](crate::Engine::with_cpu_compositor)).
pub(crate) fn cpu_draw() -> OpenDraw {
    Arc::new(|_: Option<&GpuContext>| {
        let draw: DrawFn = Box::new(
            |program: &Shot,
             scenes: &SceneShots,
             _: &LiveParams,
             captures: &dyn Captures,
             frames: &mut [MixFrame],
             at: MediaTime,
             _: &mut DrawMeter,
             _: (&WarmModels, &WarmStills)| {
                for frame in frames
                    .iter_mut()
                    .filter(|frame| frame.due && frame.readback)
                {
                    let shot = match &frame.scene {
                        Some(scene) => match scenes.get(scene) {
                            Some(scene) => scene.shot(),
                            None => continue,
                        },
                        None => program,
                    };
                    let first = shot
                        .captures()
                        .first()
                        .and_then(|spec| captures.frame(spec));
                    let (size, out) = (frame.size, &mut frame.out);
                    out.clear();
                    // The GPU path converts a CPU capture as it uploads it; this one
                    // converts it here, for tests.
                    let mut converted = Vec::new();
                    let image = first.map(|capture| match capture.image {
                        CaptureImage::Cpu(frame) => {
                            let surface = VideoSurface::Cpu(frame.clone());
                            match captures::rgba_from_surface(&surface, &mut converted) {
                                Some(own) => CaptureImage::Rgba {
                                    size: own,
                                    rgba: &converted,
                                },
                                None => capture.image,
                            }
                        }
                        image => image,
                    });
                    match image {
                        Some(CaptureImage::Rgba { size: own, rgba }) if own == size => {
                            out.extend_from_slice(rgba);
                        }
                        Some(CaptureImage::Rgba { size: own, rgba }) => {
                            scale_nearest(own, rgba, size, out);
                        }
                        _ => out.resize(size.width() as usize * size.height() as usize * 4, 0),
                    }
                    // As the GPU path's conversion does (`Readbacks::record`).
                    frame.out_planar = frame.planar && to_nv12(size, out);
                    frame.ready = Some(at);
                }
                Ok(None)
            },
        );
        Ok(draw)
    })
}

/// Converts the RGBA8 frame in `out` of `size` to NV12 in place, with the platforms'
/// CPU converter, which the GPU's conversion matches to within a code. `false`, leaving
/// `out` as it was, when it can't.
fn to_nv12(size: FrameSize, out: &mut Vec<u8>) -> bool {
    let info = VideoFrameInfo {
        size,
        format: PixelFormat::Nv12,
        color: ColorInfo::default(),
        pts: MediaTime::new(0, Timebase::MICROS),
    };
    let Ok(mut nv12) = VideoFrame::zeroed(info) else {
        return false;
    };
    let stride = size.width() as usize * 4;
    if jstream_platform::nv12::rgb_to_nv12(
        out,
        stride,
        jstream_platform::nv12::RgbOrder::Rgba,
        &mut nv12,
    )
    .is_err()
    {
        return false;
    }
    out.clear();
    for plane in nv12.planes() {
        out.extend_from_slice(plane.data());
    }
    true
}

/// A capture of `own` size scaled to fill `size`, nearest neighbour, appended to `out`:
/// what the GPU path's scale looks like closely enough for tests.
fn scale_nearest(own: FrameSize, rgba: &[u8], size: FrameSize, out: &mut Vec<u8>) {
    let (cw, ch) = (own.width() as usize, own.height() as usize);
    let (w, h) = (size.width() as usize, size.height() as usize);
    out.reserve(w * h * 4);
    for y in 0..h {
        let row = (y * ch / h) * cw;
        for x in 0..w {
            let at = (row + x * cw / w) * 4;
            out.extend_from_slice(&rgba[at..at + 4]);
        }
    }
}

/// Counters a caller can read while an output is running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputStats {
    /// Video frames the output's encoder session accepted. A shared session counts
    /// for every output that shares it.
    pub video: SessionStats,
    /// Audio blocks the output's encoder session accepted.
    pub audio: SessionStats,
    /// What the output's video subscriber has been given and lost.
    pub video_subscriber: SubscriberStats,
    /// What the output's audio subscriber has been given and lost.
    pub audio_subscriber: SubscriberStats,
    /// CPU readbacks on the render thread, which every running output shares: one per
    /// mix drawn while a session on the CPU path or a virtual camera is fed it. A session
    /// on the GPU path gets NV12 encode targets instead, so with only those running this
    /// stays put.
    pub readbacks: u64,
    /// New capture frames the render thread took from the mailbox on the GPU path: each
    /// a texture shared with the platform, composited with no CPU copy. Zero on the CPU
    /// path.
    pub gpu_captures: u64,
    /// Times the render thread left the platform's GPU context mid-run because
    /// compositing kept failing on it (#451), or because its device was lost (#349): at
    /// most one per program stage.
    pub gpu_fallbacks: u64,
    /// Times the render thread's GPU device was lost (#349): a driver reset after a
    /// hang, Windows' TDR, a removed GPU. After each of the first two within a minute it
    /// opens the compositor on a new device and the output keeps streaming; the third
    /// fails the output.
    pub gpu_device_losses: u64,
}

struct PipelineStats {
    video_subscriber: Mutex<SubscriberStats>,
    audio_subscriber: Mutex<SubscriberStats>,
}

impl PipelineStats {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            video_subscriber: Mutex::new(SubscriberStats::default()),
            audio_subscriber: Mutex::new(SubscriberStats::default()),
        })
    }
}

/// Backends and the publish target for one engine, plus the running outputs.
///
/// `gate` is taken after the collection lock when both are held. `output_stats`,
/// the in-flight wait and `Drop` take `gate` alone. Nothing takes the collection
/// lock while holding `gate`. `gate_cv` wakes a stop that is waiting for a start,
/// and a start that is waiting for a failed pipeline to finish joining. `starts`
/// runs one `output.start` at a time, so only one start ever opens the program stage.
pub(crate) struct MediaHost {
    pub(crate) backends: Mutex<Option<Backends>>,
    /// How the render thread composites. [`gpu_draw`] unless a test replaced it.
    pub(crate) draw: Mutex<OpenDraw>,
    /// How long a start waits for that compositor to open. [`OPEN_TIMEOUT`] unless a
    /// test raised it.
    pub(crate) open_timeout: Mutex<Duration>,
    pub(crate) publish: Mutex<Option<Box<dyn LivePublish>>>,
    /// Opens a target for a start when `publish` holds none.
    pub(crate) open_publish: Mutex<Option<OpenPublish>>,
    /// The virtual-camera sink, taken out of the backends. Empty when the platform has
    /// none, or while a virtual-camera output runs.
    pub(crate) vcam: VcamSlot,
    /// Whether the backends had a virtual-camera sink, so an empty `vcam` slot means it
    /// is in use.
    pub(crate) has_vcam: AtomicBool,
    pub(crate) starts: Mutex<()>,
    pub(crate) gate: Mutex<Gate>,
    pub(crate) gate_cv: Condvar,
    pub(crate) next_generation: AtomicU64,
}

/// The running outputs, and the program stage they share. `pending` is a start that
/// has emitted `starting` and has not settled yet. Each output's `watcher` receives
/// its pipeline's failures and settles `failed`.
pub(crate) struct Gate {
    /// The program stage, while some running output holds it.
    program: Weak<Program>,
    /// Its failure fan-out, which says whether it has failed without keeping it alive.
    failures: Weak<Failures>,
    pub(crate) running: BTreeMap<OutputId, Running>,
    pub(crate) pending: Option<Pending>,
    pub(crate) watchers: BTreeMap<OutputId, JoinHandle<()>>,
    /// Outputs taken out of `running` that are still being joined. While the program
    /// stage is gone, a new start waits for this to reach 0 so it doesn't open the
    /// devices over a teardown.
    pub(crate) draining: u32,
    /// The outputs taken out of `running` whose hardware encoder sessions are still
    /// being released: each counts as a holder until its join ends (its session closes
    /// as the pipeline drops), so a start beside a stopping holder can't fall back to
    /// software on a hardware cap that is still full (#834). The weak handle only
    /// identifies the entry for [`drained`](Self::drained).
    releasing: Vec<(OutputId, Weak<Encoders>)>,
}

impl Gate {
    /// Whether a start has to wait for a teardown before it opens the devices.
    /// A program stage that has failed is on its way down: its outputs settle
    /// `failed` and drop it, and the start waits for that rather than joining it.
    pub(crate) fn must_wait(&self) -> bool {
        (self.draining > 0 && self.program.strong_count() == 0)
            || self
                .failures
                .upgrade()
                .is_some_and(|failures| failures.failed())
    }

    /// Notes that `running`, `output_id`'s pipeline, is about to be joined outside the
    /// gate: a start waits for it while the program stage is gone, and counts its
    /// hardware encoder session as held until [`drained`](Self::drained).
    pub(crate) fn drain(&mut self, output_id: &OutputId, running: &Running) {
        self.draining += 1;
        if let Some(encoders) = running.encoders().filter(|encoders| encoders.hardware()) {
            self.releasing
                .push((output_id.clone(), Arc::downgrade(encoders)));
        }
    }

    /// Undoes one [`drain`](Self::drain) once its join has ended: `session` is the
    /// drained pipeline's encoder session, if it had one.
    pub(crate) fn drained(&mut self, session: Option<&Weak<Encoders>>) {
        self.draining = self.draining.saturating_sub(1);
        if let Some(session) = session
            && let Some(at) = self
                .releasing
                .iter()
                .position(|(_, held)| Weak::ptr_eq(held, session))
        {
            self.releasing.remove(at);
        }
    }

    /// The outputs holding hardware video sessions, sorted: the running ones, and those
    /// whose pipeline is still being joined (#834).
    pub(crate) fn hardware_held(&self) -> Vec<OutputId> {
        let running = self
            .running
            .iter()
            .filter(|(_, running)| running.encoders().is_some_and(|e| e.hardware()))
            .map(|(id, _)| id);
        let releasing = self.releasing.iter().map(|(id, _)| id);
        let held: BTreeSet<&OutputId> = running.chain(releasing).collect();
        held.into_iter().cloned().collect()
    }

    /// The running program stage, to share.
    pub(crate) fn program(&self) -> Option<Arc<Program>> {
        self.program.upgrade()
    }

    /// Records the program stage a start launched.
    pub(crate) fn set_program(&mut self, program: &Arc<Program>) {
        self.program = Arc::downgrade(program);
        self.failures = Arc::downgrade(&program.failures);
    }
}

/// One `output.start` between the `starting` event and the settle.
pub(crate) struct Pending {
    pub(crate) output_id: OutputId,
    pub(crate) generation: u64,
    /// `output.stop` won this generation. The start must not settle `active`.
    pub(crate) cancel: bool,
    /// The output's kind when the start checked its key (#343): what
    /// [`Engine::output_kind`](crate::Engine::output_kind) answers for this output
    /// until the start settles, so a retarget that lands while the host's opener runs
    /// can't give it the new server's URL with the old server's key.
    pub(crate) kind: Option<OutputKind>,
}

impl MediaHost {
    pub(crate) fn new() -> Self {
        Self {
            backends: Mutex::new(None),
            draw: Mutex::new(gpu_draw()),
            open_timeout: Mutex::new(OPEN_TIMEOUT),
            publish: Mutex::new(None),
            open_publish: Mutex::new(None),
            vcam: Arc::new(Mutex::new(None)),
            has_vcam: AtomicBool::new(false),
            starts: Mutex::new(()),
            gate: Mutex::new(Gate {
                program: Weak::new(),
                failures: Weak::new(),
                running: BTreeMap::new(),
                pending: None,
                watchers: BTreeMap::new(),
                draining: 0,
                releasing: Vec::new(),
            }),
            gate_cv: Condvar::new(),
            next_generation: AtomicU64::new(1),
        }
    }
}

impl Drop for MediaHost {
    fn drop(&mut self) {
        let (running, watchers) = {
            let gate = self.gate.get_mut().unwrap_or_else(PoisonError::into_inner);
            (
                std::mem::take(&mut gate.running),
                std::mem::take(&mut gate.watchers),
            )
        };
        drop(running);
        for watcher in watchers.into_values() {
            if watcher.thread().id() != thread::current().id() {
                join("publish watcher", Some(watcher));
            }
        }
    }
}

/// The picture a video encoder session is fed: the video mix an output shows, with the
/// mix's size and rate when the session opened. An output that shows no mix gets the
/// program at the program stage's size (the canvas, [`output_size`]) and the base rate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MixKey {
    /// The mix, or `None` for the program.
    pub(crate) mix: Option<VideoMixId>,
    /// The frame size, or `None` for the program stage's.
    pub(crate) size: Option<FrameSize>,
    /// Frames are drawn on every `divisor`th base tick.
    pub(crate) divisor: u32,
    /// The output whose own video chain the picture runs through, or `None` when the
    /// output has no chain and shares the picture with every output on the same mix.
    pub(crate) owner: Option<OutputId>,
}

impl MixKey {
    /// What an output that shows no mix is fed.
    pub(crate) const PROGRAM: MixKey = MixKey {
        mix: None,
        size: None,
        divisor: 1,
        owner: None,
    };
}

/// The key that decides which outputs share an encoder session (ADR-0080 §3): the mix
/// they show, the profile they name (`None` for the engine's default) with its encoding
/// when the session opened, and, for an output with its own video chain, that output.
/// An output with an audio chain of its own shares the video session but encodes its
/// own audio ([`OwnAudio`]).
pub(crate) type EncodeKey = (MixKey, Option<EncoderProfileId>, EncoderProfile);

/// How one output encodes: the sessions it shares, and whether its audio is its own.
pub(crate) struct OutputEncode {
    pub(crate) key: EncodeKey,
    /// Whether the output has an audio chain of its own, so an output tap and an audio
    /// encode only it reads.
    pub(crate) own_audio: bool,
    /// The running outputs whose sessions hold hardware video encoders. While there is
    /// one, a new video session opens with `require`, and a refused open is the
    /// hardware session limit (ADR-0080 §3, #443), not a fallback to software.
    pub(crate) hardware_held: Vec<OutputId>,
    /// When its `output.start` call began, before any wait for an earlier start, the
    /// destination's open and the program stage's launch: where its uptime counts from.
    pub(crate) started: Instant,
}

/// Why an output could not start.
#[derive(Debug)]
pub(crate) enum StartError {
    /// The start failed (`action_failed`).
    Failed(String),
    /// A new hardware video session was refused while `outputs` held hardware sessions
    /// (`hardware_session_limit`).
    HardwareSessionLimit {
        outputs: Vec<OutputId>,
        reason: String,
    },
}

impl From<String> for StartError {
    fn from(reason: String) -> Self {
        StartError::Failed(reason)
    }
}

impl From<StartError> for ProtocolError {
    fn from(err: StartError) -> Self {
        match err {
            StartError::Failed(reason) => ProtocolError::ActionFailed { reason },
            StartError::HardwareSessionLimit { outputs, reason } => {
                ProtocolError::HardwareSessionLimit { outputs, reason }
            }
        }
    }
}

/// How long an output's open waits for a preview stream to close the hardware encoder
/// session it holds ([`crate::preview::HardwareSlot::reclaim`]). The preview thread
/// looks once per picture of its streams, and closing a hardware session takes a
/// moment; past this the output opens with what it got.
const PREVIEW_RECLAIM_WAIT: Duration = Duration::from_secs(2);

/// `profile` as a new video session opens it while `held` hold hardware sessions: a
/// hardware preference becomes `require`, so a full hardware session limit fails the
/// start instead of falling back to software (ADR-0080 §3). `avoid` stays software, and
/// so does a codec the machine has no hardware encoder for (`hardware_listed` false):
/// no session limit can refuse that one, so `prefer` falls back and a failure stays
/// `action_failed`. Whether it was changed comes back with it.
fn while_hardware_held(
    profile: &EncoderProfile,
    held: &[OutputId],
    hardware_listed: bool,
) -> (EncoderProfile, bool) {
    let mut opened = *profile;
    let limited = !held.is_empty()
        && hardware_listed
        && !matches!(profile.video.hardware, ProfileHardware::Avoid);
    if limited {
        opened.video.hardware = ProfileHardware::Require;
    }
    (opened, limited)
}

/// Undoes something once its output has stopped.
pub(crate) type Release = Box<dyn FnOnce() + Send>;

/// An audio encode the mixer thread feeds: from the master bus, or from one output's
/// tap (ADR-0080's per-output chain).
pub(crate) struct AudioTap {
    input: AudioInput,
    /// The output tap it reads, or `None` for the master bus.
    tap: Option<OutputTapId>,
    /// The first time it takes: a tap's blocks run its chain's latency early, and the
    /// stream's muxer refuses packets before its origin.
    from: MediaTime,
    /// Whether the tap has given a block yet. A tap that gave one and then has none was
    /// removed, so its encode is let go of.
    seen: std::cell::Cell<bool>,
}

/// The stage every running output shares: capture, the render thread compositing the
/// program, the audio devices and the mixer thread. It runs while any output or H.264
/// preview stream of the program holds it (ADR-0117 §6), and stops when the last one
/// lets go.
///
/// The render and mixer threads push each frame and block into every encoder session
/// that is open. A session is handed to them through a channel, never a lock, and
/// they let go of it once it refuses input because it has finished. Their fatal errors
/// go to every running output ([`Failures`]).
pub(crate) struct Program {
    stop: Arc<AtomicBool>,
    render: Option<JoinHandle<()>>,
    /// Frees what the render and mixer threads let go of. It ends once both have.
    collector: Option<JoinHandle<()>>,
    mixer: Option<JoinHandle<()>>,
    forward: Option<JoinHandle<()>>,
    /// Hands the captures' sizes to the engine. It ends once the render thread has let
    /// go of its captures.
    sizes: Option<JoinHandle<()>>,
    /// Hands each lost device to the engine, which blames and quarantines the pack
    /// effects drawn before it (#349). It ends once the render thread has ended.
    device_losses: Option<JoinHandle<()>>,
    clock: Arc<dyn MediaClock>,
    codecs: Arc<dyn Codecs>,
    /// Allocates a GPU session's encode targets as it opens ([`encode_targets`]).
    gpu: Arc<dyn GpuInterop>,
    size: FrameSize,
    /// The base frame rate this stage opened at (ADR-0119).
    pub(crate) base_fps: u32,
    format: AudioFormat,
    /// How far the mixer's blocks run behind the clock; an output's stream origin
    /// sits that far back.
    latency: MediaTime,
    video_taps: Sender<(Feed, VideoTap)>,
    audio_taps: Sender<AudioTap>,
    /// Virtual cameras for the render thread to publish to.
    vcam_taps: Sender<VcamTap>,
    failures: Arc<Failures>,
    /// Open encoder sessions by key, held weakly: each lives while an output holds it.
    sessions: Mutex<SessionRegistry<EncodeKey, Encoders>>,
    readbacks: Arc<AtomicU64>,
    gpu_captures: Arc<AtomicU64>,
    gpu_fallbacks: Arc<AtomicU64>,
    gpu_losses: Arc<AtomicU64>,
    /// Whether a new video session may open on the platform's context: shut by the
    /// render thread once it leaves it (#699), and claimed by each session that opens on
    /// the GPU path until the thread has its tap (#733).
    gpu_gate: Arc<GpuGate>,
    /// The hardware encoder sessions this stage's preview streams may hold (up to
    /// `PREVIEW_HARDWARE_SESSIONS`), which an output takes back when its own open got no
    /// hardware encoder.
    preview_hardware: crate::preview::HardwareSlot,
    /// The encoder sessions this stage's preview streams share, one per picture.
    preview_encodes: crate::preview::SharedEncodes,
    /// The mixer's inputs, one per audio source, and the thread that follows the
    /// collection. Closed in `drop` once the mixer thread has stopped. Behind a lock
    /// only so the program can be shared.
    audio: Mutex<AudioInputs>,
    capture_drops: DropSnapshot,
    bus: BusControl,
    /// What the mixer thread counts of its blocks, for `profile.get` (protocol 0.92).
    mixer_meter: Arc<MixerMeter>,
    /// The mixer's place in `profile.get`, given up when the stage stops.
    mixer_profile: Option<MixerGuard>,
    drop_guard: Option<DropGuard>,
    ticker: Option<JoinHandle<()>>,
    /// Emits one last `stats.tick` once the threads have stopped and the sources are
    /// latched, so the run's final drops are reported when it ends.
    final_tick: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Stops the engine routing the collection's audio into this program's mixer.
    detach_audio: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Takes the stage's GPU context away from live sources that paint on it, first
    /// when the stage stops. `None` on the CPU path.
    gpu_sources: Option<GpuSourcesGuard>,
    /// The platform's GPU context the render thread composites on, which a video
    /// session opens on when the codecs can take its encode targets. Shared with the
    /// render thread, which lets go of its own once its frames, compositor and captures
    /// are gone. Last, so it goes after the sessions and their encode targets.
    context: Option<Arc<GpuContext>>,
}

impl Program {
    /// The hardware encoder slot this stage's preview streams share.
    pub(crate) fn preview_hardware(&self) -> &crate::preview::HardwareSlot {
        &self.preview_hardware
    }

    /// The encoder sessions this stage's preview streams share.
    pub(crate) fn preview_encodes(&self) -> &crate::preview::SharedEncodes {
        &self.preview_encodes
    }

    /// The encoder sessions for `key`: the open ones, or new ones not yet fed. Call
    /// [`attach`](Self::attach) once the output has subscribed, so a new session's
    /// first packets go to it. While `hardware_held` names outputs, a new video session
    /// opens as [`while_hardware_held`] says, and its refusal is the session limit. A
    /// new session that `prefer` opens on software is logged as a warning naming
    /// `output`, the output it opens for, and why (#443 case 1).
    fn encoders(
        &self,
        engine: &Engine,
        key: EncodeKey,
        output: &OutputId,
        hardware_held: &[OutputId],
    ) -> Result<Arc<Encoders>, StartError> {
        lock(&self.sessions).get_or_open(key.clone(), || {
            let feed = Feed {
                mix: key.0.mix.clone(),
                size: key.0.size.unwrap_or(self.size),
                divisor: key.0.divisor,
                owner: key.0.owner.clone(),
                scene: None,
            };
            // The claim keeps the render thread on the context until it has this
            // session's tap, so a fallback can't land between the open and the attach.
            let mut claim = self.context.as_ref().and_then(|_| self.gpu_gate.claim());
            let context = claim.as_ref().and(self.context.as_deref());
            // A settings error is no refusal: only the encoder's open is classified below.
            let config = video_config(&feed, &key.2, self.base_fps)?;
            let listed =
                !hardware_held.is_empty() && hardware_listed(self.codecs.as_ref(), config.codec);
            let (profile, limited) = while_hardware_held(&key.2, hardware_held, listed);
            let open = || {
                open_video(
                    self.codecs.as_ref(),
                    context,
                    &feed,
                    &profile,
                    self.base_fps,
                )
            };
            let mut video = open();
            // Outputs come first (ADR-0080 §3): when this open wanted a hardware
            // encoder and got none while a preview stream holds one, the stream gives
            // it up and the open is made again. The hold keeps the slot from being
            // taken again until this session is open.
            let missed = config.hardware != HardwarePreference::Avoid
                && video
                    .as_ref()
                    .map_or(true, |video| !video.info().codec.hardware);
            let reclaimed = missed
                .then(|| self.preview_hardware.reclaim(PREVIEW_RECLAIM_WAIT))
                .flatten();
            if reclaimed.is_some() {
                tracing::info!(
                    output_id = %output,
                    "a preview stream gave up its hardware encoder session for the output"
                );
                // The first session, if it opened in software, closes before the next.
                drop(video);
                video = open();
            }
            drop(reclaimed);
            let video = video.map_err(|reason| {
                if limited {
                    StartError::HardwareSessionLimit {
                        outputs: hardware_held.to_vec(),
                        reason,
                    }
                } else {
                    StartError::Failed(reason)
                }
            })?;
            if config.hardware == HardwarePreference::Prefer && !video.info().codec.hardware {
                tracing::warn!(
                    output_id = %output,
                    encoder = %video.info().codec.name,
                    reason = %why_software(self.codecs.as_ref(), config.codec),
                    "the output's video encoder prefers hardware but opened in software"
                );
            }
            let video = Arc::new(video);
            if *video.path() != VideoPath::Gpu {
                claim = None;
            }
            // Its encode targets are allocated here, not on the render thread's first
            // tick for it, where they would hold up every picture it draws (#1689).
            let targets = match (claim.as_ref(), self.context.as_deref()) {
                (Some(_), Some(context)) => encode_targets(self.gpu.as_ref(), context, feed.size),
                _ => Vec::new(),
            };
            let ids = vec![engine.add_drop_source(VideoEncodeDrops::new(Arc::clone(&video)))];
            Ok(Encoders {
                key,
                feed,
                video,
                audio: Mutex::new(None),
                attached: AtomicBool::new(false),
                claim: Mutex::new(claim),
                targets: Mutex::new(targets),
                probe: Arc::new(ProbeTap::default()),
                drop_guard: Some(DropGuard::new(engine.drop_ledger(), ids)),
            })
        })
    }

    /// The master bus's audio encode on `encoders`, shared by every output on them
    /// without an audio chain of its own. Opened by the first such output, and fed by
    /// the mixer thread from then on.
    fn shared_audio(
        &self,
        engine: &Engine,
        encoders: &Encoders,
        origin: MediaTime,
    ) -> Result<Arc<AudioSession>, String> {
        let mut audio = lock(&encoders.audio);
        if let Some(open) = audio.as_ref() {
            return Ok(Arc::clone(&open.session));
        }
        let open = self.open_audio(engine, &encoders.key.2, None, origin)?;
        let session = Arc::clone(&open.session);
        *audio = Some(open);
        Ok(session)
    }

    /// Opens an audio encode for `profile`, for the mixer thread to feed from the master
    /// bus, or from `tap` from `origin` on, once [`fed`](AudioEncode::feed).
    fn open_audio(
        &self,
        engine: &Engine,
        profile: &EncoderProfile,
        tap: Option<OutputTapId>,
        origin: MediaTime,
    ) -> Result<AudioEncode, String> {
        let session = Arc::new(open_audio_encoder(
            self.codecs.as_ref(),
            self.format,
            profile,
        )?);
        let ids = vec![engine.add_drop_source(AudioEncodeDrops::new(Arc::clone(&session)))];
        let pending = AudioTap {
            input: session.input(),
            tap,
            from: origin,
            seen: std::cell::Cell::new(false),
        };
        Ok(AudioEncode {
            session,
            pending: Mutex::new(Some(pending)),
            drop_guard: Some(DropGuard::new(engine.drop_ledger(), ids)),
        })
    }

    /// Starts feeding `encoders`' video from the render thread, once.
    fn attach(&self, encoders: &Encoders) {
        if encoders.attached.swap(true, Ordering::AcqRel) {
            return;
        }
        // The thread holds the receiver until the program stops; a send fails only
        // after that, when nothing is fed anyway.
        let tap = VideoTap {
            input: encoders.video.input().into(),
            gpu: *encoders.video.path() == VideoPath::Gpu,
            claim: lock(&encoders.claim).take(),
            probe: Some(Arc::clone(&encoders.probe)),
            local: false,
            targets: std::mem::take(&mut *lock(&encoders.targets)),
            cut: None,
        };
        let _ = self.video_taps.send((encoders.feed.clone(), tap));
    }

    /// Feeds the program mix, or the monitored `scene`, to a preview stream's encoder
    /// session (ADR-0117 §6): the render thread draws it at `size` on its own
    /// compositor, every `divisor`th base tick, reads it back and pushes it into `input`
    /// until the session closes. At the stage's size the program is its own frame,
    /// drawn once for every consumer; a scene is drawn once per tick for every stream of
    /// it at that size, after the mixes, and skipped when the tick has no time left.
    ///
    /// Returns the tap's cut: set, the thread lets go of the tap before it pushes
    /// another frame, though the session stays open, so the session can be fed another
    /// picture by a new tap (`preview.show`).
    ///
    /// With `gpu`, the session is on the GPU path ([`VideoPath::Gpu`]): the render
    /// thread converts the picture into its encode targets and reads nothing back, as it
    /// does for an output's session. The claim, from [`claim_context`](Self::claim_context),
    /// keeps the thread on the context until it has the tap; the targets are allocated
    /// here, not on the render thread (#1689).
    pub(crate) fn attach_preview(
        &self,
        size: FrameSize,
        divisor: u32,
        scene: Option<SceneId>,
        input: VideoInput,
        gpu: Option<GpuClaim>,
    ) -> Arc<AtomicBool> {
        let cut = Arc::new(AtomicBool::new(false));
        let targets = match (&gpu, self.context.as_deref()) {
            (Some(_), Some(context)) => encode_targets(self.gpu.as_ref(), context, size),
            _ => Vec::new(),
        };
        self.attach_tap(
            size,
            divisor,
            scene,
            input.into(),
            Some(Arc::clone(&cut)),
            (gpu, targets),
        );
        cut
    }

    /// The stage's GPU context, with a claim on it, for a preview stream's encoder
    /// about to open there ([`VideoSession::open_on`]), as an output's session claims
    /// it ([`GpuGate::claim`]). `None` on the CPU path, or once the render thread has
    /// left the context: the encoder then opens for CPU frames.
    pub(crate) fn claim_context(&self) -> Option<(GpuClaim, &GpuContext)> {
        let context = self.context.as_deref()?;
        Some((self.gpu_gate.claim()?, context))
    }

    /// Hands the render thread a preview stream's tap of the program or `scene`: on the
    /// GPU path while `gpu` holds a claim, with its encode targets.
    fn attach_tap(
        &self,
        size: FrameSize,
        divisor: u32,
        scene: Option<SceneId>,
        input: TapInput,
        cut: Option<Arc<AtomicBool>>,
        (claim, targets): (Option<GpuClaim>, Vec<GpuFrame>),
    ) {
        let feed = Feed {
            mix: None,
            size,
            divisor: divisor.max(1),
            owner: None,
            scene,
        };
        let tap = VideoTap {
            input,
            gpu: claim.is_some(),
            claim,
            probe: None,
            local: true,
            targets,
            cut,
        };
        let _ = self.video_taps.send((feed, tap));
    }

    /// Feeds the program mix, or the monitored `scene`, to a JPEG or PNG preview stream
    /// as [`attach_preview`](Self::attach_preview) does for an encoder session: the
    /// render thread pushes each frame read back into `pictures`, whose stream's thread
    /// encodes it, until that thread lets go of them.
    pub(crate) fn attach_pictures(
        &self,
        size: FrameSize,
        divisor: u32,
        scene: Option<SceneId>,
        pictures: PictureInput,
    ) {
        self.attach_tap(
            size,
            divisor,
            scene,
            TapInput::Pictures(pictures),
            None,
            (None, Vec::new()),
        );
    }

    /// The size the stage composites the program at: the canvas when it opened.
    pub(crate) fn size(&self) -> FrameSize {
        self.size
    }

    /// Where an output that starts now puts its stream's time zero: the mixer's
    /// latency before the clock, as the first block it will get is stamped.
    fn origin(&self) -> Result<MediaTime, String> {
        self.clock
            .now()
            .checked_sub(self.latency)
            .map_err(|err| format!("stream origin: {err}"))
    }

    /// Registers the program's stages and starts the once-a-second sampler.
    fn arm_stats(&mut self, engine: &Engine) {
        let ids = vec![
            engine.add_drop_source(self.capture_drops.clone()),
            engine.add_drop_source(AudioBusDrops::new(self.bus.clone())),
        ];
        self.drop_guard = Some(DropGuard::new(engine.drop_ledger(), ids));
        let bus = self.bus.clone();
        self.mixer_profile = Some(engine.profiler().add_mixer(MixerSource {
            meter: Arc::clone(&self.mixer_meter),
            skipped: Box::new(move || bus.stats().skipped_frames),
        }));
        self.ticker = engine.spawn_stats_ticker(Arc::clone(&self.stop));
        *lock(&self.final_tick) = Some(engine.stats_emitter());
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // The browser engine stops painting on the context before the render thread
        // lets go of it.
        self.gpu_sources.take();
        let detach = self
            .detach_audio
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(detach) = detach {
            detach();
        }
        self.stop.store(true, Ordering::Release);
        join("render", self.render.take());
        join("mixer", self.mixer.take());
        // Each input's stream stops before its ring's last handle goes, and its drops
        // are latched before the last tick.
        self.audio
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .close();
        // These end once the render and mixer threads have dropped their senders.
        join("collector", self.collector.take());
        join("program watch", self.forward.take());
        join("capture sizes", self.sizes.take());
        join("device losses", self.device_losses.take());
        join("stats", self.ticker.take());
        // After the threads stop, so the latch sees their final counters.
        self.drop_guard.take();
        let tick = self
            .final_tick
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(tick) = tick {
            tick();
        }
    }
}

/// Live sources painting on the program stage's GPU context ([`Engine::use_gpu`]). The
/// program holds it in a [`GpuSourcesGuard`]; the render thread holds a clone, to take
/// the context away from them when it leaves the GPU path ([`Switch`]).
#[derive(Clone)]
struct GpuSources(Arc<Mutex<Option<GpuRelease>>>);

/// What [`Engine::use_gpu`] returns: takes the context away from the sources.
type GpuRelease = Box<dyn FnOnce() + Send + Sync>;

impl GpuSources {
    fn new(release: GpuRelease) -> Self {
        Self(Arc::new(Mutex::new(Some(release))))
    }

    /// Takes the context away from the sources, once. It takes the collection lock, so
    /// the render thread never calls it itself. The lock is held while it runs, so a
    /// program that stops waits for a release already under way, and the next program's
    /// context is never taken away by this one's.
    fn release(&self) {
        let mut release = lock(&self.0);
        if let Some(release) = release.take() {
            release();
        }
    }
}

/// The program's [`GpuSources`]: dropping it takes the context away from them.
struct GpuSourcesGuard(GpuSources);

impl Drop for GpuSourcesGuard {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// The outputs to tell when the program stage fails. A failure is kept, so an output
/// that registers after it is told at once.
#[derive(Default)]
struct Failures {
    inner: Mutex<FailState>,
}

#[derive(Default)]
struct FailState {
    reason: Option<String>,
    /// Each running output's failure channel, by output and start generation.
    outputs: Vec<(OutputId, u64, Sender<PipelineEvent>)>,
}

impl Failures {
    /// Sends the program's failures to this output until the returned registration
    /// drops. Its watcher waits for every sender to go, so an output leaving a program
    /// others still use has to take its sender with it.
    fn add(
        self: &Arc<Self>,
        output_id: OutputId,
        generation: u64,
        output: Sender<PipelineEvent>,
    ) -> Registration {
        let mut state = lock(&self.inner);
        if let Some(reason) = &state.reason {
            let _ = output.send(PipelineEvent::Failed(reason.clone()));
        }
        state.outputs.push((output_id.clone(), generation, output));
        Registration {
            failures: Arc::clone(self),
            output_id,
            generation,
        }
    }

    fn failed(&self) -> bool {
        lock(&self.inner).reason.is_some()
    }

    fn fail(&self, reason: String) {
        let mut state = lock(&self.inner);
        state
            .outputs
            .retain(|(_, _, output)| output.send(PipelineEvent::Failed(reason.clone())).is_ok());
        state.reason.get_or_insert(reason);
    }
}

/// An output's place in [`Failures`], given up on drop.
struct Registration {
    failures: Arc<Failures>,
    output_id: OutputId,
    generation: u64,
}

impl Drop for Registration {
    fn drop(&mut self) {
        lock(&self.failures.inner)
            .outputs
            .retain(|(output_id, generation, _)| {
                (output_id, *generation) != (&self.output_id, self.generation)
            });
    }
}

/// Passes the program threads' fatal errors on to every output, on its own thread,
/// so the render and mixer threads never take the [`Failures`] lock.
fn forward_failures(events: Receiver<PipelineEvent>, failures: &Failures) {
    for event in events {
        if let PipelineEvent::Failed(reason) = event {
            failures.fail(reason);
        }
    }
}

/// What the render thread draws for one video encoder session: a mix (the program for
/// `None`) at a size, on every `divisor`th base tick. Sessions with the same feed are
/// fed the same frames.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Feed {
    mix: Option<VideoMixId>,
    size: FrameSize,
    divisor: u32,
    /// The output whose own chain it runs through; `None` is shared.
    owner: Option<OutputId>,
    /// A monitored scene drawn in place of `mix`, for a preview stream (ADR-0117 §6).
    scene: Option<SceneId>,
}

/// One video encoder session, and the master bus's audio encode once an output without
/// an audio chain of its own uses them, shared by every running output with the same
/// [`EncodeKey`]. The output that lets go of them last finishes them.
pub(crate) struct Encoders {
    key: EncodeKey,
    /// What the render thread draws for the video session.
    feed: Feed,
    video: Arc<VideoSession>,
    audio: Mutex<Option<AudioEncode>>,
    /// Whether the render thread feeds the video yet.
    attached: AtomicBool,
    /// A GPU-path session's claim on the context, until [`Program::attach`] hands it to
    /// the render thread with the tap. Dropped with the encoders if never attached.
    claim: Mutex<Option<GpuClaim>>,
    /// A GPU-path session's encode targets, allocated when it opened, until
    /// [`Program::attach`] hands them to the render thread with the tap (#1689).
    targets: Mutex<Vec<GpuFrame>>,
    /// Where the render thread copies the frames it feeds the video session while a
    /// `quality.probe` is armed (ADR-0145).
    probe: Arc<ProbeTap>,
    drop_guard: Option<DropGuard>,
}

impl Encoders {
    /// Drains the encoders and ends their subscriptions, so the last output gets every
    /// packet.
    fn finish(&self) {
        if let Err(err) = self.video.finish() {
            tracing::info!(error = %err, "video session finish failed");
        }
        if let Some(audio) = lock(&self.audio).as_ref() {
            audio.finish();
        }
    }

    /// The profile the sessions were opened with, or `None` for the default.
    pub(crate) fn profile_id(&self) -> Option<&EncoderProfileId> {
        self.key.1.as_ref()
    }

    /// Whether the sessions belong to one output because it has its own video chain,
    /// rather than being shared by every output with the same mix and profile.
    pub(crate) fn dedicated(&self) -> bool {
        self.key.0.owner.is_some()
    }

    /// Whether the video encoder is a hardware one now: false once a hardware encoder
    /// that refused its first frame fell back to software (#443).
    pub(crate) fn hardware(&self) -> bool {
        self.video.codec().hardware
    }

    /// What a `quality.probe` of the video session needs (ADR-0145): its tap, a
    /// subscription to its packets, and its size and encoder.
    pub(crate) fn probe_job(&self, codecs: Arc<dyn Codecs>, frames: u32) -> ProbeJob {
        let codec = self.video.codec();
        ProbeJob {
            tap: Arc::clone(&self.probe),
            packets: self.video.subscribe(),
            codecs,
            size: self.feed.size,
            encoder: codec.name.clone(),
            hardware: codec.hardware,
            frames,
        }
    }
}

impl Drop for Encoders {
    fn drop(&mut self) {
        // Latches the sessions' drop counters once they are done.
        self.drop_guard.take();
    }
}

/// One audio encoder session the mixer thread feeds, and its drop counters.
struct AudioEncode {
    session: Arc<AudioSession>,
    /// Its input, until it is handed to the mixer thread.
    pending: Mutex<Option<AudioTap>>,
    drop_guard: Option<DropGuard>,
}

impl AudioEncode {
    /// Hands the input to `program`'s mixer thread, once.
    fn feed(&self, program: &Program) {
        if let Some(tap) = lock(&self.pending).take() {
            // The mixer thread holds the receiver until the program stops; a send fails
            // only after that, when nothing is fed anyway.
            let _ = program.audio_taps.send(tap);
        }
    }

    /// Drains the encoder and ends its subscriptions.
    fn finish(&self) {
        if let Err(err) = self.session.finish() {
            tracing::info!(error = %err, "audio session finish failed");
        }
    }
}

impl Drop for AudioEncode {
    fn drop(&mut self) {
        // Latches the session's drop counters once it is done.
        self.drop_guard.take();
    }
}

/// The audio encode of an output with an audio chain of its own (ADR-0080): an output
/// tap on the master bus runs the chain, and only this output reads the encode. Its
/// drop removes the tap.
pub(crate) struct OwnAudio {
    encode: AudioEncode,
    /// Takes the tap out of the engine's audio routing, which removes it from the mixer.
    release: Option<Release>,
}

impl Drop for OwnAudio {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

/// The threads and sessions of one running output. Dropping it stops them.
pub(crate) struct Running {
    output_id: OutputId,
    generation: u64,
    stop: Arc<AtomicBool>,
    /// When the stop's drain gives up. Set by the drop, just before `stop`, and read by
    /// the output thread once it sees `stop`.
    drain_by: Arc<OnceLock<Instant>>,
    /// Set once the output may leave as soon as nothing is queued for it.
    cut: Arc<AtomicBool>,
    output: Option<JoinHandle<()>>,
    /// Disconnects when the output thread ends. Set for a live publish target only: the
    /// drop then waits for the thread until the drain deadline plus [`OUTPUT_GRACE`],
    /// and no longer. A recording is always joined, so its file is in place when the
    /// stop returns.
    output_done: Option<Receiver<()>>,
    /// The output thread's end of the failure channel, closed by the drop so a thread
    /// it stopped waiting for does not keep the publish watcher waiting too.
    output_fail: FailLine,
    encoders: Option<Arc<Encoders>>,
    /// The audio encode it reads: the master bus's shared one, or its own.
    audio: Option<Arc<AudioSession>>,
    /// Its own audio encode, for an output with an audio chain of its own.
    own_audio: Option<OwnAudio>,
    stats: Arc<PipelineStats>,
    /// Packets the output thread dropped itself: the muxer rejected them, or the stop's
    /// drain deadline ([`STOP_DRAIN`]) passed before they were sent. Distinct from the
    /// encode subscriber queues.
    output_drops: Arc<AtomicU64>,
    /// Tags the publish target dropped while its link was down, as it last reported.
    link_drops: Arc<AtomicU64>,
    /// The output thread's encoder subscriptions, while the thread holds them. The drop
    /// counts what is queued there itself when it stops waiting for the thread (#385).
    /// Weak, so a thread that ended unsubscribes at once. Empty for a camera, which has
    /// no encoder queues.
    queues: Weak<Queues>,
    drop_guard: Option<DropGuard>,
    /// What the output thread has handed its muxer this run, for `stats.tick`.
    sent: Arc<SentCounters>,
    /// When this run's `output.start` call began, for its uptime; a vcam, which has no
    /// meter, takes its launch instead.
    started: Instant,
    /// Its meter in each `stats.tick`'s `outputs`, removed with the drop guard.
    meter: Option<MeterGuard>,
    /// Its stream in `profile.get` (protocol 0.92), removed with the drop guard.
    profiled: Option<StreamGuard>,
    /// Its failure channel's place in the program, given up once its thread is gone.
    registration: Option<Registration>,
    /// The file a recording writes this run, by its finished name (not `.part`), for
    /// `output.status`'s `recording_file`. `None` for every other target.
    recording: Option<std::path::PathBuf>,
    /// Dropped last: when this was the program's last output, that stops the render
    /// and mixer threads.
    program: Option<Arc<Program>>,
}

impl Running {
    pub(crate) fn output_id(&self) -> &OutputId {
        &self.output_id
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// The file this run records to, by its finished name, when it is a recording.
    pub(crate) fn recording(&self) -> Option<&std::path::Path> {
        self.recording.as_deref()
    }

    /// The encoder sessions this output uses.
    pub(crate) fn encoders(&self) -> Option<&Arc<Encoders>> {
        self.encoders.as_ref()
    }

    pub(crate) fn stats(&self) -> OutputStats {
        OutputStats {
            video: self
                .encoders
                .as_ref()
                .map(|e| e.video.stats())
                .unwrap_or_default(),
            audio: self
                .audio
                .as_ref()
                .map(|audio| audio.stats())
                .unwrap_or_default(),
            video_subscriber: *lock(&self.stats.video_subscriber),
            audio_subscriber: *lock(&self.stats.audio_subscriber),
            readbacks: self
                .program
                .as_ref()
                .map_or(0, |p| p.readbacks.load(Ordering::Relaxed)),
            gpu_captures: self
                .program
                .as_ref()
                .map_or(0, |p| p.gpu_captures.load(Ordering::Relaxed)),
            gpu_fallbacks: self
                .program
                .as_ref()
                .map_or(0, |p| p.gpu_fallbacks.load(Ordering::Relaxed)),
            gpu_device_losses: self
                .program
                .as_ref()
                .map_or(0, |p| p.gpu_losses.load(Ordering::Relaxed)),
        }
    }

    /// Registers this output's own packet drops.
    fn arm_stats(&mut self, engine: &Engine) {
        let own = Arc::clone(&self.output_drops);
        let link = Arc::clone(&self.link_drops);
        let ids = vec![engine.add_drop_source(FnDropSource::new(move || {
            output_packet_drops(
                own.load(Ordering::Relaxed)
                    .saturating_add(link.load(Ordering::Relaxed)),
            )
        }))];
        self.drop_guard = Some(DropGuard::new(engine.drop_ledger(), ids));
        self.meter =
            Some(engine.add_output_meter(self.output_id.clone(), self.started, self.read_sample()));
        if let Some(encoders) = &self.encoders {
            let (fps, target_kbps) = streams::encoder_target(
                encoders.video.info(),
                self.audio.as_ref().map(|audio| audio.info()),
            );
            self.profiled = Some(engine.profiler().add_stream(StreamMeter {
                stream: ProfileStream::Output {
                    output_id: self.output_id.clone(),
                },
                fps,
                target_kbps,
                read: self.read_stream(),
                encoder: streams::encoder_of(encoders.video.stats_handle()),
            }));
        }
    }

    /// How this output's stream reads in `profile.get`: its video encoder's frames,
    /// counted from the time it was armed like [`read_sample`](Self::read_sample)'s
    /// drops, then what the output thread sent and lost after it.
    fn read_stream(&self) -> streams::ReadStream {
        let sample = self.read_sample();
        let video = self
            .encoders
            .as_ref()
            .map(|encoders| Arc::downgrade(&encoders.video));
        let read = move || {
            video
                .as_ref()
                .and_then(Weak::upgrade)
                .map(|video| video.stats())
        };
        let base = read().unwrap_or_default();
        // The last reading while the session was alive, so the totals don't fall once it
        // closes.
        let last = Mutex::new(base);
        Box::new(move || {
            let video = match read() {
                Some(stats) => {
                    *lock(&last) = stats;
                    stats
                }
                None => *lock(&last),
            };
            let sent = sample();
            let since = |now: u64, then: u64| now.saturating_sub(then);
            StreamTotals {
                frames_in: since(
                    video.received.saturating_add(video.dropped_queue_full),
                    base.received.saturating_add(base.dropped_queue_full),
                ),
                encoded: since(video.encoded, base.encoded),
                frames_out: sent.frames,
                dropped: sent.dropped_frames,
                late: since(video.late, base.late),
                encode_nanos: since(video.encode_nanos, base.encode_nanos),
                bytes: sent.bytes,
            }
        })
    }

    /// How this output's meter reads its counters: what the output thread sent, and
    /// what it lost on the way, from its video encoder (counted from the time it was
    /// armed: a session another output already ran may have dropped frames before)
    /// to the publish target.
    fn read_sample(&self) -> ReadSample {
        let sent = Arc::clone(&self.sent);
        let stats = Arc::clone(&self.stats);
        let own = Arc::clone(&self.output_drops);
        let link = Arc::clone(&self.link_drops);
        let video = self
            .encoders
            .as_ref()
            .map(|encoders| Arc::downgrade(&encoders.video));
        let encode_drops = |video: &Option<Weak<VideoSession>>| {
            video.as_ref().and_then(Weak::upgrade).map_or(0, |video| {
                let stats = video.stats();
                stats
                    .dropped_queue_full
                    .saturating_add(stats.dropped_encoder_busy)
            })
        };
        let base = encode_drops(&video);
        // The last count while the session was alive, so the total doesn't fall once
        // the session closes.
        let last = AtomicU64::new(0);
        Box::new(move || {
            let (bytes, frames, link_lost_frames) = sent.read();
            let video_sub = *lock(&stats.video_subscriber);
            let audio_sub = *lock(&stats.audio_subscriber);
            let encoded = match video.as_ref().and_then(Weak::upgrade) {
                Some(_) => {
                    let now = encode_drops(&video).saturating_sub(base);
                    last.fetch_max(now, Ordering::Relaxed).max(now)
                }
                None => last.load(Ordering::Relaxed),
            };
            OutputSample {
                bytes,
                frames,
                dropped_frames: encoded.saturating_add(video_sub.dropped),
                dropped_packets: audio_sub
                    .dropped
                    .saturating_add(own.load(Ordering::Relaxed))
                    .saturating_add(link.load(Ordering::Relaxed)),
                link_lost_frames,
            }
        })
    }
}

impl Running {
    /// Joins the output thread, and says whether it ended. A publishing one is waited
    /// for only until `by`: past that it is blocked in a publish target that ignores
    /// the stop deadline, so it is detached and ends on its own once that call returns.
    fn join_output(&mut self, by: Instant) -> bool {
        let Some(handle) = self.output.take() else {
            return true;
        };
        let ended = self.output_done.take().is_none_or(|done| {
            !matches!(
                done.recv_timeout(by.saturating_duration_since(Instant::now())),
                Err(RecvTimeoutError::Timeout)
            )
        });
        if ended {
            join("output", Some(handle));
        } else {
            tracing::warn!(
                "the publish target did not return by the stop deadline; \
                 leaving the output thread to end on its own"
            );
            drop(handle);
        }
        ended
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // The deadline is fixed here, before the joins below, so they count against
        // it and `output.stop` returns by it plus `OUTPUT_GRACE` (#138).
        let deadline = Instant::now() + STOP_DRAIN;
        let _ = self.drain_by.set(deadline);
        self.stop.store(true, Ordering::Release);
        // The last output on a session drains it, so the output thread can send the
        // remaining packets and then see the streams end. An output leaving a session
        // others still use takes what is queued for it and goes.
        if let Some(encoders) = self.encoders.take()
            && let Some(encoders) = Arc::into_inner(encoders)
        {
            encoders.finish();
        }
        // Only this output reads its own audio encode.
        if let Some(own) = &self.own_audio {
            own.encode.finish();
        }
        self.cut.store(true, Ordering::Release);
        let ended = self.join_output(deadline + OUTPUT_GRACE);
        self.output_fail.close();
        // After the output thread, which may still be draining it; removes the tap.
        self.own_audio.take();
        self.audio.take();
        // A thread left behind has not counted what is still queued for it, and won't
        // before the latch below. The stop drops and counts that itself, and latches
        // while it still holds the queues, so a count the thread makes is either wholly
        // in the latch or covers only packets queued after it (#385).
        let queues = if ended { None } else { self.queues.upgrade() };
        let abandoned = queues
            .as_ref()
            .map(|queues| queues.abandon(false, false, &self.output_drops));
        // After the thread stops, or after the count above, so the latch sees the
        // final counters.
        self.drop_guard.take();
        self.meter.take();
        if let Some((left, held)) = abandoned {
            drop(held);
            tracing::warn!(
                packets = left,
                "dropped the packets still queued for the output thread left behind"
            );
        }
        self.registration.take();
        self.program.take();
    }
}

fn stop_and_join(stop: &AtomicBool, handles: Vec<JoinHandle<()>>) {
    stop.store(true, Ordering::Release);
    for handle in handles {
        join("pipeline", Some(handle));
    }
}

fn join(name: &str, handle: Option<JoinHandle<()>>) {
    let Some(handle) = handle else {
        return;
    };
    let started = Instant::now();
    tracing::debug!(thread = name, "waiting for a pipeline thread to stop");
    if let Err(err) = handle.join() {
        tracing::error!(thread = name, panic = ?err, "pipeline thread panicked");
    }
    let took = started.elapsed();
    if took >= SLOW_JOIN {
        // A slow stop shows in the log at the default level, so an exit that waits on
        // one names the thread (#1564).
        tracing::info!(
            thread = name,
            ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            "a pipeline thread was slow to stop"
        );
    }
}

/// How long a pipeline thread may take to stop before [`join`] logs it.
const SLOW_JOIN: Duration = Duration::from_millis(250);

pub(crate) struct Parts {
    clock: Arc<dyn MediaClock>,
    capture: Arc<dyn Capture>,
    video_devices: Arc<dyn VideoDevices>,
    audio: Arc<dyn AudioIo>,
    codecs: Arc<dyn Codecs>,
    gpu: Arc<dyn GpuInterop>,
    draw: OpenDraw,
    open_timeout: Duration,
    render: Arc<RenderHub>,
    audio_sources: Arc<Wanted>,
    /// The collection's canvas (width, height) when the program stage opens: the output
    /// size follows it ([`output_size`]).
    canvas: (u32, u32),
    /// The collection's base frame rate when the stage opens (ADR-0119).
    base_fps: u32,
    /// The device cameras `remote_camera` sources show (ADR-0283).
    cameras: Arc<crate::cameras::Cameras>,
}

impl Parts {
    /// These parts with the engine's device cameras, which `remote_camera` sources show
    /// (ADR-0283). Without them, [`parts_from`] gives a set no device feeds.
    pub(crate) fn with_cameras(mut self, cameras: Arc<crate::cameras::Cameras>) -> Parts {
        self.cameras = cameras;
        self
    }
}

pub(crate) fn parts_from(
    backends: &Backends,
    draw: OpenDraw,
    open_timeout: Duration,
    render: Arc<RenderHub>,
    audio_sources: Arc<Wanted>,
    canvas: (u32, u32),
    base_fps: u32,
) -> Parts {
    Parts {
        canvas,
        base_fps,
        cameras: Arc::new(crate::cameras::Cameras::new(Arc::clone(&backends.clock))),
        clock: Arc::clone(&backends.clock),
        capture: Arc::clone(&backends.capture),
        video_devices: Arc::clone(&backends.video_devices),
        audio: Arc::clone(&backends.audio),
        codecs: Arc::clone(&backends.codecs),
        gpu: Arc::clone(&backends.gpu),
        draw,
        open_timeout,
        render,
        audio_sources,
    }
}

/// The wgpu compositor, reading every frame back to the CPU: on the platform's GPU
/// context when there is one, else on a hardware adapter, or the software one when there
/// is none (`OpenOptions::hardware`; WARP missed the 1/30 s budget at 720p, about 10 fps,
/// #433). Its [`ResourceCache`] keeps
/// the uploads, the imported capture textures and the nested-scene layers from tick to
/// tick. A draw that fails on a lost device says so ([`DrawError::Lost`]).
pub(crate) fn gpu_draw() -> OpenDraw {
    open_gpu_draw(None, EncodeFlights::default())
}

/// Runs before each draw on the compositor it is about to draw with. Tests use it to
/// lose the device mid-run (`gpu_draw_with`); [`gpu_draw`] has none.
pub(crate) type DrawHook = Arc<dyn Fn(&Compositor) + Send + Sync>;

/// [`gpu_draw`], calling `hook` before each draw.
#[cfg(test)]
pub(crate) fn gpu_draw_with(hook: DrawHook) -> OpenDraw {
    open_gpu_draw(Some(hook), EncodeFlights::default())
}

/// [`gpu_draw`], counting its encode-target conversions in `flights`, which the test
/// keeps a clone of.
#[cfg(test)]
pub(crate) fn gpu_draw_flying(flights: EncodeFlights) -> OpenDraw {
    open_gpu_draw(None, flights)
}

fn open_gpu_draw(hook: Option<DrawHook>, flights: EncodeFlights) -> OpenDraw {
    Arc::new(move |context: Option<&GpuContext>| {
        let hook = hook.clone();
        // A count of its own for each compositor, but a test's, which it shares.
        let flights = if cfg!(test) {
            flights.clone()
        } else {
            EncodeFlights::default()
        };
        let mut compositor = match context {
            Some(context) => Compositor::on_context(context),
            None => {
                Compositor::open(OpenOptions::hardware()).map_err(|err| render_open_error(&err))?
            }
        };
        tracing::info!(
            adapter = %compositor.adapter_description(),
            platform = context.is_some(),
            "render compositor opened"
        );
        let mut cache = ResourceCache::<GpuKey>::new();
        // A still drawn small holds only the texels it is drawn with (#1139).
        cache.draw_uploads_small(true);
        let mut chains = Chains::default();
        // This thread never stops for a model's upload (ADR-0177).
        chains.upload_models_aside(&compositor);
        let mut nv12 = Nv12Passes::default();
        let mut readbacks = Readbacks::copied();
        // The pictures scaled down from a larger one rather than drawn.
        let mut scales = Scales::default();
        // Each picture scaled this tick, by its place in the tick's frames, written as
        // the frame it is scaled from is drawn. Kept, so a steady tick allocates nothing.
        let mut scaled: Vec<Option<jstream_render::Output>> = Vec::new();
        // The ticks whose draws the GPU has not finished, whatever they drew.
        let ticks = EncodeFlights::default();
        // Whether the compositor was asked to time the pack passes yet: once a meter
        // guards them (#349).
        let mut timing = false;
        // Chooses the size 3D models are drawn at, once the first tick says what a
        // frame may take (ADR-0197).
        let mut governor: Option<crate::resolution::Governor> = None;
        let draw: DrawFn = Box::new(
            move |program, scenes, live, captures, frames, at, meter, (warm, stills)| {
                if let Some(hook) = &hook {
                    hook(&compositor);
                }
                // A lost device is left at once, even when nothing on it fails: calls on a
                // destroyed device can all succeed, so a tick that waited for an error could
                // draw on it for good (#1457).
                if let Some(why) = compositor.lost() {
                    return Err(DrawError::Lost(why));
                }
                // The pack passes' GPU times that came back since the last tick, a tick or
                // two late, go to the guard (#349), and the built-in 3D extras' too: one
                // of those that ran too long holds them at their cheapest (ADR-0247).
                let mut slow_3d = None;
                if let Some(guard) = meter.pass_guard() {
                    if !timing {
                        timing = true;
                        compositor.time_passes();
                    }
                    compositor.gpu_times(|kind, took| guard.measured(kind, took));
                    guard.end_tick();
                    slow_3d = guard.take_built_in();
                }
                // The units' GPU times that came back, and this tick's timing when it is
                // one of the timed ones (`profile.get`'s `gpu_ms`).
                meter.begin_gpu(&mut compositor);
                // One frame of the cache for every mix of the tick, so the uploads and
                // nested-scene layers they share are kept for all of them. A mix not due on
                // this tick claims its layers without drawing, so they aren't retired and
                // reallocated when it is due again.
                cache.begin_frame();
                readbacks.retain(frames);
                scales.retain(frames);
                scales
                    .begin(&compositor, frames, &mut scaled)
                    .map_err(|err| draw_error(&compositor, &err))?;
                // The warm scenes' models stay uploaded, so showing one uploads nothing
                // (ADR-0177 decision 5).
                chains.keep_models(&compositor, warm);
                // Read once, after the poll above brought back what the GPU has finished:
                // every mix of the tick is converted, or none is.
                let behind = flights.behind();
                // How many pixels this tick's 3D models are drawn with (ADR-0197): fewer
                // while the GPU is short of time, so the outputs' frames are not what
                // gives way.
                // It lowers it only while the frames before this one drew a model.
                let mode = crate::resolution::Mode::of(program.model_resolution());
                let governor = governor.get_or_insert_with(|| {
                    crate::resolution::Governor::new(meter.budget()).with_economy()
                });
                governor.set_floor(program.min_model_resolution());
                if let Some(slow) = slow_3d {
                    governor.hold_economy(&slow.kind_id);
                }
                // An output's first frames are long whatever size models are drawn at.
                if frames.iter().any(|frame| frame.priming && !frame.local) {
                    governor.output_started();
                }
                chains.model_percent = governor.tick(
                    mode,
                    meter.take_gpu_frame(),
                    behind,
                    std::mem::take(&mut chains.model_drawn),
                );
                chains.economy = governor.economy();
                meter.model_percent(chains.model_percent.get());
                let mut converted = false;
                // The GPU is still on the tick before this one: the pictures only this
                // machine sees give way, so the outputs' never queue behind a preview's.
                // With no output's picture to draw there is nothing to give way to.
                let busy = ticks.flying() && frames.iter().any(|frame| frame.due && !frame.local);
                let mut drew = false;
                // A monitored scene not planned (deleted, or not yet) draws nothing.
                let shot_of = |frame: &MixFrame| match &frame.scene {
                    Some(scene) => scenes.get(scene).map(|scene| scene.shot()),
                    None => Some(program),
                };
                // Every chain of the frame's shots is kept for all of them, so a monitored
                // scene drawn after the mixes runs those only it has, rather than finding
                // them retired (or not yet made) by the frame's first shot.
                for frame in frames.iter().filter(|frame| frame.scaled_from.is_none()) {
                    if let Some(shot) = shot_of(frame) {
                        snapshot::want_chains(&mut chains, &cache, shot);
                    }
                }
                // A picture scaled from another draws nothing of its own to keep.
                for frame in frames
                    .iter()
                    .filter(|frame| !frame.due && frame.scaled_from.is_none())
                {
                    let Some(shot) = shot_of(frame) else { continue };
                    let claimed = snapshot::claim_layers(
                        &mut compositor,
                        (&mut cache, &mut chains),
                        shot,
                        view_of(frame),
                        frame.size,
                    );
                    claimed.map_err(|err| draw_error(&compositor, &err))?;
                }
                // The mixes first, then the pictures scaled from them, then the monitored
                // scenes: the program never waits for one (ADR-0117 §6).
                for pass in [Pass::Mixes, Pass::Scaled, Pass::Scenes] {
                    for (index, frame) in frames
                        .iter_mut()
                        .enumerate()
                        .filter(|(_, frame)| frame.due && Pass::of(frame) == pass)
                    {
                        let Some(shot) = shot_of(frame) else { continue };
                        // Scaled from a larger picture, it never draws at its own size.
                        let own = frame.scaled_from.is_none();
                        // Field by field, so the frame's other fields stay free to write.
                        let view = match frame.scene {
                            Some(_) => View::monitored(),
                            None => View::output(frame.mix.as_ref(), frame.owner.as_ref()),
                        };
                        // A monitored scene the tick has no time left for is skipped, its
                        // layers kept, and counted (R-RT-004). So is a local picture
                        // while the GPU is behind.
                        if frame
                            .deadline
                            .is_some_and(|deadline| Instant::now() >= deadline)
                            || yields(frame.local, busy, &mut frame.yielded)
                        {
                            frame.unread += 1;
                            frame.awaiting = true;
                            if own {
                                snapshot::claim_layers(
                                    &mut compositor,
                                    (&mut cache, &mut chains),
                                    shot,
                                    view,
                                    frame.size,
                                )
                                .map_err(|err| draw_error(&compositor, &err))?;
                            }
                            continue;
                        }
                        // The GPU is still running the conversions of two ticks back: this
                        // tick's frame is dropped for the sessions on the GPU path, and
                        // counted, so the queue doesn't grow (ADR-0117 §1, R-RT-004). Its
                        // target goes back to the ring unwritten.
                        if behind && frame.nv12.take().is_some() {
                            frame.starved = true;
                        }
                        // Nothing takes this tick's picture: no target for the GPU sessions,
                        // and no readback. Its layers are kept, as a mix not due keeps them.
                        if frame.starved && !frame.readback {
                            if own {
                                snapshot::claim_layers(
                                    &mut compositor,
                                    (&mut cache, &mut chains),
                                    shot,
                                    view,
                                    frame.size,
                                )
                                .map_err(|err| draw_error(&compositor, &err))?;
                            }
                            continue;
                        }
                        // Read back without waiting for the GPU (ADR-0117 §4): what has mapped
                        // is collected first, freeing its buffer.
                        if frame.readback {
                            let ring = readbacks.ring(frame);
                            let planar = ring.format() == ReadbackFormat::Nv12;
                            // Each frame that lands goes to `out`, and the one it replaces to
                            // `earlier`, so a tick that collects two keeps both.
                            ring.collect(&compositor, &mut frame.landing, |pts, landed| {
                                if let Some(before) = frame.ready.replace(pts) {
                                    let pixels = std::mem::take(&mut frame.out);
                                    frame.earlier.push((before, pixels, frame.out_planar));
                                }
                                std::mem::swap(&mut frame.out, landed);
                                frame.out_planar = planar;
                            });
                            // Every buffer still on its way: the GPU is behind. A mix only read
                            // back skips its composite, so the queue doesn't grow, and the tick
                            // pushes nothing; it is counted (ADR-0117 §1, R-RT-004). Its layers
                            // are kept, as a mix not due keeps them.
                            if ring.is_full() && frame.nv12.is_none() {
                                // A lost device's maps may never finish (DX12), so the ring
                                // stays full and no draw would fail to say so (#349).
                                if let Some(why) = compositor.lost() {
                                    return Err(DrawError::Lost(why));
                                }
                                frame.unread += 1;
                                frame.awaiting = true;
                                if own {
                                    snapshot::claim_layers(
                                        &mut compositor,
                                        (&mut cache, &mut chains),
                                        shot,
                                        view,
                                        frame.size,
                                    )
                                    .map_err(|err| draw_error(&compositor, &err))?;
                                }
                                continue;
                            }
                        }
                        let composed = if own {
                            snapshot::compose_metered(
                                &mut compositor,
                                (&mut cache, &mut chains, &mut *meter),
                                (shot, at),
                                view,
                                live,
                                captures,
                                // The readback is the ring's, recorded after the draw.
                                snapshot::DrawAt {
                                    size: frame.size,
                                    readback: false,
                                },
                            )
                        } else {
                            // The frame it is scaled from gave way or was not drawn this
                            // tick: it misses the tick too, and is counted (R-RT-004).
                            let Some(output) = scaled[index].take() else {
                                frame.unread += 1;
                                frame.awaiting = true;
                                continue;
                            };
                            Ok(output)
                        };
                        drew = true;
                        let drawn = composed.and_then(|output| {
                            // The pictures scaled from this one, before anything draws
                            // into its output again.
                            scales.scale(&compositor, index, &output, &mut scaled)?;
                            let started = Instant::now();
                            // The frame's way out, its conversion for the encoders and
                            // its copy for a readback, is timed with its composite.
                            meter.gpu_unit_composite(&mut compositor);
                            if frame.readback {
                                // Recorded now and collected once mapped, a tick or two on.
                                if !readbacks.record(&compositor, frame, &output, at)? {
                                    frame.unread += 1;
                                }
                                let ring = readbacks.ring(frame);
                                // Pushes wait for what is on its way rather than repeat.
                                frame.awaiting = ring.pending() > 0;
                                let planar = ring.format() == ReadbackFormat::Nv12;
                                // Each frame that lands goes to `out`, and the one it replaces to
                                // `earlier`, so a tick that collects two keeps both.
                                ring.collect(&compositor, &mut frame.landing, |pts, landed| {
                                    if let Some(before) = frame.ready.replace(pts) {
                                        let pixels = std::mem::take(&mut frame.out);
                                        frame.earlier.push((before, pixels, frame.out_planar));
                                    }
                                    std::mem::swap(&mut frame.out, landed);
                                    frame.out_planar = planar;
                                });
                            }
                            let submitted = match &frame.nv12 {
                                Some(target) => nv12
                                    .submit(&compositor, output.texture(), target)
                                    .map(|()| converted = true),
                                None => Ok(()),
                            };
                            meter.gpu_unit_none(&mut compositor);
                            meter.phase_since(Phase::Finish, started);
                            submitted
                        });
                        drawn.map_err(|err| draw_error(&compositor, &err))?;
                    }
                }
                // The warm scenes' stills the cache holds no texture of, after every
                // draw of the tick, so a switch to one draws them at once (ADR-0212).
                snapshot::keep_warm_stills(&compositor, &mut cache, stills)
                    .map_err(|err| draw_error(&compositor, &err))?;
                meter.end_gpu(&mut compositor);
                // After the tick's last submit, so the count comes down once all of it ran.
                if converted {
                    flights.launch(compositor.queue());
                }
                if drew {
                    ticks.launch(compositor.queue());
                }
                // The targets the compositor keeps for itself that no draw has used
                // for a while (a 3D pass turned off, a model removed) go.
                let held = compositor.logs_memory_next().then(|| {
                    compositor.note_cache_bytes(cache.bytes());
                    (snapshot::HeldBreakdown::of(&cache), chains.filter_bytes())
                });
                if compositor.end_tick()
                    && let Some((held, (filter_bytes, filters))) = held
                {
                    // Where the stage's cache holds it (each kind's own textures, then
                    // what was made for them: mip chains and blurred panoramas), and
                    // its filters' scratch, beside the compositor's `gpu memory` line.
                    tracing::info!(
                        %held,
                        filters,
                        filter_scratch_mib = filter_bytes >> 20,
                        "gpu memory held by the stage"
                    );
                }
                // A failed frame skips this: what it retired waits for the next frame's
                // fence, which also covers it, so nothing is freed on this thread.
                Ok(cache.end_frame(&compositor))
            },
        );
        Ok(draw)
    })
}

/// The order a tick draws its pictures in: the mixes, then the pictures scaled from them
/// ([`MixFrame::scaled_from`]), then the monitored scenes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    Mixes,
    Scaled,
    Scenes,
}

impl Pass {
    fn of(frame: &MixFrame) -> Self {
        if frame.scene.is_some() {
            Self::Scenes
        } else if frame.scaled_from.is_some() {
            Self::Scaled
        } else {
            Self::Mixes
        }
    }
}

/// The pictures a draw scales down from a larger one of the same mix instead of drawing
/// the scene again at their size ([`MixFrame::scaled_from`]): one target each, by its
/// feed's identity, kept while it is scaled so a steady tick allocates nothing.
#[derive(Default)]
struct Scales {
    /// Built on the first picture scaled, on the draw's compositor.
    downscaler: Option<Downscaler>,
    targets: Vec<(ReadbackKey, Downscaled)>,
    /// This tick's: each scaled picture's place in the frames, the place of the frame
    /// it is scaled from, and its target's place in `targets`.
    plan: Vec<(usize, usize, usize)>,
}

impl Scales {
    /// Drops the targets of pictures no longer scaled.
    fn retain(&mut self, frames: &[MixFrame]) {
        self.targets.retain(|(key, _)| {
            frames
                .iter()
                .any(|frame| frame.scaled_from.is_some() && key.is(frame))
        });
    }

    /// Plans this tick's scales: each due picture scaled from another gets its target,
    /// made the first time, and `scaled` one empty place for every frame.
    ///
    /// # Errors
    /// A target that cannot be made ([`Downscaler::target`]).
    fn begin(
        &mut self,
        compositor: &Compositor,
        frames: &[MixFrame],
        scaled: &mut Vec<Option<jstream_render::Output>>,
    ) -> Result<(), RenderError> {
        scaled.clear();
        scaled.resize_with(frames.len(), || None);
        self.plan.clear();
        for (at, frame) in frames.iter().enumerate() {
            let Some(from) = frame.scaled_from.filter(|_| frame.due) else {
                continue;
            };
            let target = match self.targets.iter().position(|(key, _)| key.is(frame)) {
                Some(target) => target,
                None => {
                    let downscaler = self
                        .downscaler
                        .get_or_insert_with(|| Downscaler::new(compositor));
                    let made = downscaler.target(compositor, frame.size)?;
                    self.targets.push((ReadbackKey::of(frame), made));
                    self.targets.len() - 1
                }
            };
            self.plan.push((at, from, target));
        }
        Ok(())
    }

    /// Scales `output`, the frame at `from` just drawn, into the target of every picture
    /// this tick scales from it, putting each result in its place in `scaled`.
    ///
    /// # Errors
    /// A scale the device refused ([`Downscaler::submit`]).
    fn scale(
        &mut self,
        compositor: &Compositor,
        from: usize,
        output: &jstream_render::Output,
        scaled: &mut [Option<jstream_render::Output>],
    ) -> Result<(), RenderError> {
        let Self {
            downscaler,
            targets,
            plan,
        } = self;
        let Some(downscaler) = downscaler else {
            return Ok(());
        };
        for &(at, source, target) in plan.iter() {
            if source == from {
                scaled[at] = Some(downscaler.submit(compositor, output, &mut targets[target].1)?);
            }
        }
        Ok(())
    }
}

/// The captures the render thread runs: the program's, those of the monitored scenes it
/// draws, and the warm scenes' (ADR-0117 §7), rebuilt only when the program's snapshot,
/// the scenes', the warm captures or the scenes drawn change.
#[derive(Default)]
struct Watched {
    /// The program's generation, and the scenes' map and warm captures `wanted` was read
    /// from.
    of: Option<(u64, usize, usize)>,
    /// The monitored scenes drawn, which `wanted` holds the captures of.
    scenes: Vec<SceneId>,
    wanted: BTreeSet<CaptureKey>,
}

impl Watched {
    /// The captures to run for `program`, the monitored scenes of `mixes`, from
    /// `scenes`, and the warm scenes, `warm`. What it replaces goes to `free`
    /// (R-RT-003).
    fn of<'a>(
        &'a mut self,
        program: &'a RenderSnapshot,
        scenes: &SceneShots,
        warm: &BTreeSet<CaptureKey>,
        mixes: &[MixFrame],
        free: impl FnOnce(Garbage),
    ) -> &'a BTreeSet<CaptureKey> {
        let drawn = || mixes.iter().filter_map(|frame| frame.scene.as_ref());
        if drawn().next().is_none() && warm.is_empty() {
            // Forgotten, so a later scenes' map at a reused address isn't taken for it.
            self.of = None;
            return program.shot().captures();
        }
        let key = (
            program.generation(),
            std::ptr::from_ref(scenes) as usize,
            std::ptr::from_ref(warm) as usize,
        );
        if self.of != Some(key) || !self.scenes.iter().eq(drawn()) {
            let wanted = program
                .shot()
                .captures()
                .iter()
                .chain(
                    drawn()
                        .filter_map(|scene| scenes.get(scene))
                        .flat_map(|scene| scene.shot().captures()),
                )
                .chain(warm)
                .cloned()
                .collect();
            let wanted = std::mem::replace(&mut self.wanted, wanted);
            let drawn = std::mem::replace(&mut self.scenes, drawn().cloned().collect());
            free(Garbage::Wanted(wanted, drawn));
            self.of = Some(key);
        }
        &self.wanted
    }
}

/// How `frame` is drawn: its mix as the outputs get it, or a monitored scene as its
/// preview stream shows it.
fn view_of(frame: &MixFrame) -> View<'_> {
    match frame.scene {
        Some(_) => View::monitored(),
        None => View::output(frame.mix.as_ref(), frame.owner.as_ref()),
    }
}

/// The readback rings of the mixes read back, one per mix by its feed's identity
/// ([`Frames::add`]), kept in the draw so they go with its compositor's device. Their
/// mapped buffers are copied out on the draw's `jstream-readback` thread, so the render
/// thread copies no pixels (ADR-0117 §4); the thread ends with the draw.
#[derive(Default)]
struct Readbacks {
    rings: Vec<(ReadbackKey, ReadbackRing<MediaTime>)>,
    /// `None` only if the OS refused the thread: the render thread copies, as before.
    copier: Option<Copier>,
    /// For a mix read back as NV12 ([`MixFrame::planar`]): the converter, built on the
    /// first, and each ring's planes and the pass bound to the output it reads.
    nv12: Option<Nv12Converter>,
    planes: Vec<(ReadbackKey, wgpu::Texture, Nv12Planes, Nv12Pass)>,
}

/// A mix's identity, as [`Frames::add`] matches feeds.
#[derive(PartialEq)]
struct ReadbackKey {
    mix: Option<VideoMixId>,
    size: FrameSize,
    divisor: u32,
    owner: Option<OutputId>,
    scene: Option<SceneId>,
}

impl ReadbackKey {
    fn of(frame: &MixFrame) -> Self {
        Self {
            mix: frame.mix.clone(),
            size: frame.size,
            divisor: frame.divisor,
            owner: frame.owner.clone(),
            scene: frame.scene.clone(),
        }
    }

    fn is(&self, frame: &MixFrame) -> bool {
        self.mix == frame.mix
            && self.size == frame.size
            && self.divisor == frame.divisor
            && self.owner == frame.owner
            && self.scene == frame.scene
    }
}

impl Readbacks {
    /// Rings copied out on a `jstream-readback` thread of their own.
    fn copied() -> Self {
        let copier = Copier::spawn()
            .inspect_err(|err| {
                tracing::warn!(%err, "no readback thread: the render thread copies frames");
            })
            .ok();
        Self {
            copier,
            ..Self::default()
        }
    }

    /// Drops the rings of mixes no longer drawn, or no longer read back, and the planes
    /// of those no longer read back as NV12.
    fn retain(&mut self, frames: &[MixFrame]) {
        self.rings
            .retain(|(key, _)| frames.iter().any(|frame| frame.readback && key.is(frame)));
        self.planes.retain(|(key, ..)| {
            frames
                .iter()
                .any(|frame| frame.readback && frame.planar && key.is(frame))
        });
    }

    /// Records `frame`'s readback of `output` at `at`: converted to NV12 on the GPU
    /// first when the frame is [`planar`](MixFrame::planar), into planes kept per ring
    /// and a pass kept while the output texture is the same, so a steady tick allocates
    /// nothing. `Ok(false)` when every buffer is on its way.
    fn record(
        &mut self,
        compositor: &Compositor,
        frame: &MixFrame,
        output: &jstream_render::Output,
        at: MediaTime,
    ) -> Result<bool, RenderError> {
        if !frame.planar {
            return self.ring(frame).record(compositor, output, at);
        }
        let converter = self
            .nv12
            .get_or_insert_with(|| Nv12Converter::new(compositor.device()));
        let found = self.planes.iter().position(|(key, ..)| key.is(frame));
        let at_planes = match found {
            Some(index) if self.planes[index].1 == *output.texture() => index,
            found => {
                let planes = match found {
                    // The output texture changed: the same planes, bound again.
                    Some(index) => self.planes.swap_remove(index).2,
                    None => converter.planes(frame.size)?,
                };
                // BT.709 limited range, as the encoders take it (`push_frame`).
                let pass =
                    converter.bind(output.texture(), &planes.target(), ColorInfo::default())?;
                self.planes.push((
                    ReadbackKey::of(frame),
                    output.texture().clone(),
                    planes,
                    pass,
                ));
                self.planes.len() - 1
            }
        };
        let ring_at = self.ring_at(frame);
        let (_, _, planes, pass) = &self.planes[at_planes];
        self.rings[ring_at]
            .1
            .record_nv12(compositor, pass, planes, at)
    }

    /// The ring of `frame`, made the first time it is read back.
    fn ring(&mut self, frame: &MixFrame) -> &mut ReadbackRing<MediaTime> {
        let at = self.ring_at(frame);
        &mut self.rings[at].1
    }

    /// Where the ring of `frame` is, made the first time it is read back.
    fn ring_at(&mut self, frame: &MixFrame) -> usize {
        match self.rings.iter().position(|(key, _)| key.is(frame)) {
            Some(at) => at,
            None => {
                let ring = match &self.copier {
                    Some(copier) => ReadbackRing::with_copier(copier),
                    None => ReadbackRing::default(),
                };
                self.rings.push((ReadbackKey::of(frame), ring));
                self.rings.len() - 1
            }
        }
    }
}

/// The NV12 conversion of the compositor's output into encode targets, built on the
/// first target. One pass is bound per target and kept while the output texture it
/// reads stays the same, so a steady tick allocates nothing. A pass is found by its
/// target's [`FrameSync`](jstream_platform::FrameSync) hold, which it watches without
/// holding (the ring's free check counts the holds), and is let go of once every clone
/// of its target is gone: feeds come and go with their rings.
#[derive(Default)]
struct Nv12Passes {
    converter: Option<Nv12Converter>,
    /// Each target's hold, the output texture its pass reads, and the pass.
    passes: Vec<(
        Weak<dyn jstream_platform::FrameSync>,
        wgpu::Texture,
        Nv12Pass,
    )>,
}

impl Nv12Passes {
    /// Converts `output` into `frame` in a submit of its own, after the composite's.
    fn submit(
        &mut self,
        compositor: &Compositor,
        output: &wgpu::Texture,
        frame: &GpuFrame,
    ) -> Result<(), RenderError> {
        self.passes.retain(|(sync, _, _)| sync.strong_count() > 0);
        let converter = self
            .converter
            .get_or_insert_with(|| Nv12Converter::new(compositor.device()));
        let sync = frame.sync();
        let at = match self
            .passes
            .iter()
            .position(|(held, _, _)| std::ptr::addr_eq(held.as_ptr(), Arc::as_ptr(sync)))
        {
            Some(at) if self.passes[at].1 == *output => at,
            found => {
                // In the target's own colour: the platform's is the engine's default,
                // BT.709 limited range.
                let pass =
                    converter.bind(output, &Nv12Target::gpu_frame(frame)?, frame.info().color)?;
                let entry = (Arc::downgrade(sync), output.clone(), pass);
                match found {
                    Some(at) => {
                        self.passes[at] = entry;
                        at
                    }
                    None => {
                        self.passes.push(entry);
                        self.passes.len() - 1
                    }
                }
            }
        };
        converter.submit(compositor, &self.passes[at].2, frame)
    }
}

/// `err` from drawing on `compositor`, as a [`DrawError::Lost`] when the device is gone:
/// a lost device's draws fail on its invalid resources, and wgpu reports the loss itself
/// on the poll `Compositor::lost` makes.
fn draw_error(compositor: &Compositor, err: &RenderError) -> DrawError {
    match compositor.lost() {
        Some(why) => DrawError::Lost(why),
        None => DrawError::Failed(err.to_string()),
    }
}

/// What the pipeline threads tell the publish watcher.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PipelineEvent {
    /// A fatal error: the watcher settles `failed`.
    Failed(String),
    /// The publish link went down and is being re-established, or came back after
    /// dropping again soon after a reconnect and is not yet stable: `reconnecting`.
    LinkDown,
    /// The publish link is up again: `active`.
    LinkUp,
}

/// What the program stage's render thread tells the engine about the effect packs it
/// draws (#349), on the engine's `jstream-device-losses` thread.
#[derive(Debug)]
pub(crate) enum GpuEvent {
    /// The device was lost.
    Lost(DeviceLoss),
    /// A pack kind's pass ran too long ([`PassGuard`](crate::runtime::PassGuard)).
    Slow(crate::runtime::SlowPass),
}

/// A lost GPU device on the program stage's render thread (#349), for the engine to
/// blame on the pack effects drawn before it.
#[derive(Debug)]
pub(crate) struct DeviceLoss {
    /// What the compositor said about the loss.
    pub(crate) cause: String,
    /// The effect-pack kinds the shot being drawn when the loss surfaced draws: the
    /// frames submitted just before it drew the same, unless the shot changed in the
    /// frame or two a loss takes to surface.
    pub(crate) drawn: BTreeSet<String>,
    /// Whether the render thread is switching to a new device; `false` when it gave up
    /// and the outputs fail.
    pub(crate) recovering: bool,
    /// Dropped once the engine has handled the loss, which tells the render thread it
    /// may draw on the new device.
    pub(crate) handled: LossHandled,
}

/// Set when dropped: the engine has handled a [`DeviceLoss`] and published the render
/// snapshot without the kinds it quarantined, or the loss was dropped unhandled (the
/// engine is gone). The render thread doesn't draw on a new device before then, so a
/// shader that hangs the GPU at once isn't drawn again (#349).
#[derive(Debug)]
pub(crate) struct LossHandled(Arc<AtomicBool>);

impl LossHandled {
    /// A token, and the flag its drop sets.
    fn new() -> (Self, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (Self(Arc::clone(&flag)), flag)
    }
}

impl Drop for LossHandled {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Sends a fatal pipeline error to the publish watcher, which settles `failed`.
fn report(fail: &Sender<PipelineEvent>, reason: String) {
    tracing::error!(error = %reason, "pipeline failed");
    // The receiver is gone once the pipeline is being torn down; nothing to tell.
    let _ = fail.send(PipelineEvent::Failed(reason));
}

/// The output thread's sender to the publish watcher, which the stop can close. The
/// watcher ends when every sender is gone, and `output.stop` joins it, so an output
/// thread the stop has left behind must not hold one (#138). The lock is taken only
/// to send or close, never across a call into the publish target.
#[derive(Clone)]
pub(crate) struct FailLine(Arc<Mutex<Option<Sender<PipelineEvent>>>>);

impl FailLine {
    pub(crate) fn new(fail: Sender<PipelineEvent>) -> Self {
        Self(Arc::new(Mutex::new(Some(fail))))
    }

    /// Sends `event`, unless the line is closed.
    fn send(&self, event: PipelineEvent) {
        if let Some(fail) = lock(&self.0).as_ref() {
            // The receiver is gone once the pipeline is being torn down.
            let _ = fail.send(event);
        }
    }

    /// [`report`] on this line.
    pub(crate) fn report(&self, reason: String) {
        tracing::error!(error = %reason, "pipeline failed");
        self.send(PipelineEvent::Failed(reason));
    }

    /// Drops the sender. Later sends do nothing.
    fn close(&self) {
        drop(lock(&self.0).take());
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> &str {
    if let Some(text) = panic.downcast_ref::<&str>() {
        text
    } else if let Some(text) = panic.downcast_ref::<String>() {
        text
    } else {
        "a non-string panic"
    }
}

/// The longest the render thread sleeps before it looks again for a stop, a session or
/// the clock: a clock that runs slow or jumps is followed within this.
const MAX_TICK_WAIT: Duration = Duration::from_millis(4);

/// How long until the mixer's next block is `due`, from `now` on the media clock. The
/// mixer counts in its sample rate and the clock in its own time base (100 ns on
/// Windows), so `due` is rescaled to the clock's first: [`until_due`] across two time
/// bases would wait only its floor, and the thread would wake about 10,000 times a
/// second. A `due` that can't be rescaled waits 1 ms, as before the first block.
fn until_block(now: MediaTime, due: MediaTime) -> Duration {
    due.rescale(now.timebase(), Rounding::Up)
        .map_or(Duration::from_millis(1), |due| until_due(now, due))
}

/// How long until `due` on the media clock, from `now`, at most [`MAX_TICK_WAIT`] and
/// never zero, so a clock that cannot say still leaves the thread asleep a moment.
fn until_due(now: MediaTime, due: MediaTime) -> Duration {
    let left = due
        .checked_sub(now)
        .map(|left| left.as_secs_f64())
        .unwrap_or_default();
    let floor = Duration::from_micros(100);
    if left.is_finite() && left > 0.0 {
        Duration::from_secs_f64(left).clamp(floor, MAX_TICK_WAIT)
    } else {
        floor
    }
}

/// Puts the calling thread in its role's scheduling class until the guard drops, when
/// the host gave the engine a [`ThreadPriority`] (ADR-0117 §8). Called once, as the
/// thread starts, before its loop.
fn raise(priority: Option<&dyn ThreadPriority>, role: ThreadRole) -> Option<RaisedThread> {
    priority?.raise(role)
}

/// Opens the program stage: the capture and the audio devices, then the render and
/// mixer threads, and waits for the compositor to open. On failure everything opened
/// is dropped again.
pub(crate) fn launch_program(engine: &Engine, parts: Parts) -> Result<Arc<Program>, String> {
    let size = output_size(parts.canvas)?;
    // `context` is bound first, so on an early return it drops last, after the stream,
    // as in the render loop.
    let OpenedCapture { context, backends } = open_capture(&parts)?;
    let context = context.map(Arc::new);
    // Browser pages paint on the context while the stage runs. Bound before anything
    // else that can fail, so an early return takes the context away again.
    let gpu_sources = context
        .as_deref()
        .map(|context| GpuSourcesGuard(GpuSources::new(engine.use_gpu(context))));
    // Ends once the captures' sender goes, so on an early return it ends by itself.
    let (size_tx, size_rx) = mpsc::channel();
    let sizes = spawn("jstream-capture-sizes", engine.capture_sizes_watch(size_rx))?;
    // Ends once the render thread's sender goes, so on an early return it ends by itself.
    let (loss_tx, loss_rx) = mpsc::channel();
    let device_losses = spawn("jstream-device-losses", engine.device_loss_watch(loss_rx))?;
    let captures = captures::spawn(backends, parts.clock.timebase(), size_tx)?;
    let format = engine_format()?;
    let mixer = Mixer::new(MixerConfig::default()).map_err(|err| format!("mixer: {err}"))?;
    let mixer_meter = {
        let config = mixer.config();
        let block = Duration::from_secs_f64(
            config.block_frames as f64 / f64::from(config.sample_rate.max(1)),
        );
        Arc::new(MixerMeter::new(block))
    };
    // The monitors the audio sources' thread opens hand their feeds to the mixer
    // thread here, at most one per bus at a time.
    let (monitor_routes, monitor_feeds) = mpsc::sync_channel(jstream_audio::MAX_BUSES);
    // On an early return this closes the inputs, each stream before its ring's last
    // handle, so no ring is freed on a real-time thread (docs/RULES.md#R-RT-003).
    let audio = AudioInputs::start(
        mixer.control(),
        Arc::clone(&parts.audio),
        Arc::clone(&parts.video_devices),
        Arc::clone(&parts.clock),
        Arc::clone(&parts.audio_sources),
        engine.drop_ledger(),
        monitor_routes,
    )?;
    let bus = mixer.bus();
    let period = frame_period(parts.clock.timebase(), parts.base_fps)?;
    engine
        .profiler()
        .set_budget(frame_budget_at(parts.base_fps));
    if period.ticks() <= 0 {
        return Err("the media clock is too coarse for the frame rate".into());
    }
    // The mixer timestamps its first block `latency` before the clock, so a stream's
    // origin sits that far back. Later blocks and frames stay at or after it.
    let latency = mixer_latency(parts.clock.as_ref(), &mixer)?;
    let mixer_control = mixer.control();
    let (metering, master_meters) = MasterMetering::new(mixer.config().sample_rate)?;
    let capture_drops = DropSnapshot::new();
    let stop = Arc::new(AtomicBool::new(false));
    let readbacks = Arc::new(AtomicU64::new(0));
    let gpu_captures = Arc::new(AtomicU64::new(0));
    let gpu_fallbacks = Arc::new(AtomicU64::new(0));
    let gpu_losses = Arc::new(AtomicU64::new(0));
    let gpu_gate = Arc::new(GpuGate::default());
    let failures = Arc::new(Failures::default());
    let (ready_tx, ready_rx) = mpsc::channel();
    let (video_taps, video_inputs) = mpsc::channel();
    let (audio_taps, audio_inputs) = mpsc::channel();
    let (vcam_taps, vcam_inputs) = mpsc::channel();
    let (fail_tx, fail_rx) = mpsc::channel();

    let forward = spawn("jstream-program-watch", {
        let failures = Arc::clone(&failures);
        move || forward_failures(fail_rx, &failures)
    })?;
    let (collector, collector_thread) = match Collector::spawn() {
        Ok(collector) => collector,
        Err(err) => {
            drop(fail_tx);
            stop_and_join(&stop, vec![forward]);
            return Err(err);
        }
    };
    let mixer_collector = collector.clone();
    let priority = engine.thread_priority();
    let render = spawn("jstream-render", {
        let priority = priority.clone();
        let job = RenderJob {
            context: context.clone(),
            gpu: Arc::clone(&parts.gpu),
            captures,
            gpu_sources: gpu_sources.as_ref().map(|guard| guard.0.clone()),
            reader: RenderReader::new(Arc::clone(&parts.render), collector.clone()),
            collector,
            open: Arc::clone(&parts.draw),
            open_timeout: parts.open_timeout,
            clock: Arc::clone(&parts.clock),
            inputs: video_inputs,
            cams: vcam_inputs,
            size,
            period,
            base_fps: parts.base_fps,
            stop: Arc::clone(&stop),
            ready: ready_tx,
            readbacks: Arc::clone(&readbacks),
            gpu_captures: Arc::clone(&gpu_captures),
            gpu_fallbacks: Arc::clone(&gpu_fallbacks),
            gpu_losses: Arc::clone(&gpu_losses),
            gpu_gate: Arc::clone(&gpu_gate),
            drops: capture_drops.clone(),
            fail: fail_tx.clone(),
            losses: loss_tx,
            meter: {
                let mut meter = engine.profiler().program_meter();
                meter.guard_passes();
                meter
            },
        };
        move || {
            let _raised = raise(priority.as_deref(), ThreadRole::Video);
            render_thread(job);
        }
    });
    // The render and mixer threads own the collector's senders, so the collector ends
    // once both have (or here, if they never started).
    let render = match render {
        Ok(handle) => handle,
        Err(err) => {
            drop(mixer_collector);
            drop(fail_tx);
            stop_and_join(&stop, vec![collector_thread, forward]);
            return Err(err);
        }
    };
    let scope_taps = Arc::new(ScopeTaps::default());
    let mixer_thread = match spawn("jstream-mixer", {
        let clock = Arc::clone(&parts.clock);
        let stop = Arc::clone(&stop);
        let fail = fail_tx;
        let collector = mixer_collector;
        let out = MixOut {
            inputs: audio_inputs,
            format,
            scopes: engine.audio_scopes(),
            taps: Arc::clone(&scope_taps),
            monitors: monitor_feeds,
        };
        let mixing = Mixing {
            mixer,
            metering,
            meter: Arc::clone(&mixer_meter),
        };
        move || {
            let _raised = raise(priority.as_deref(), ThreadRole::Audio);
            mixer_thread(mixing, clock, &out, stop, fail, &collector);
        }
    }) {
        Ok(handle) => handle,
        Err(err) => {
            stop_and_join(&stop, vec![render, collector_thread, forward]);
            return Err(err);
        }
    };

    let mut program = Program {
        stop,
        render: Some(render),
        collector: Some(collector_thread),
        mixer: Some(mixer_thread),
        forward: Some(forward),
        sizes: Some(sizes),
        device_losses: Some(device_losses),
        clock: Arc::clone(&parts.clock),
        codecs: Arc::clone(&parts.codecs),
        gpu: Arc::clone(&parts.gpu),
        size,
        base_fps: parts.base_fps,
        format,
        latency,
        preview_hardware: crate::preview::HardwareSlot::default(),
        preview_encodes: crate::preview::SharedEncodes::default(),
        video_taps,
        audio_taps,
        vcam_taps,
        failures,
        sessions: Mutex::new(SessionRegistry::new()),
        readbacks,
        gpu_captures,
        gpu_fallbacks,
        gpu_losses,
        gpu_gate,
        audio: Mutex::new(audio),
        capture_drops,
        bus,
        mixer_meter,
        mixer_profile: None,
        drop_guard: None,
        ticker: None,
        final_tick: Mutex::new(None),
        detach_audio: Mutex::new(None),
        gpu_sources,
        context,
    };
    match ready_rx.recv_timeout(parts.open_timeout) {
        Ok(Ok(())) => {
            program.arm_stats(engine);
            let detach = engine.attach_mixer(MixerHandles {
                control: mixer_control,
                master: program.bus.clone(),
                meters: master_meters,
                scopes: engine.audio_scopes(),
                taps: scope_taps,
                wanted: Arc::clone(&parts.audio_sources),
            });
            *lock(&program.detach_audio) = Some(detach);
            Ok(Arc::new(program))
        }
        Ok(Err(reason)) => {
            drop(program);
            Err(reason)
        }
        Err(RecvTimeoutError::Timeout) => {
            drop(program);
            Err(format!(
                "the compositor did not open within {}s",
                parts.open_timeout.as_secs()
            ))
        }
        Err(RecvTimeoutError::Disconnected) => {
            drop(program);
            Err("the render thread stopped before the compositor opened".into())
        }
    }
}

/// Starts one output on `program`: its encoder sessions (shared with the running
/// outputs that have the same `key`; with `own_audio`, an audio encode of its own from
/// an output tap that runs its audio chain), then the destination, then its output
/// thread.
/// On failure the publish target is dropped: a one-shot target has to be set again,
/// an opener opens a new one on the next start. A recording opened before the failure
/// is removed, so its `.part` file doesn't block the next start.
pub(crate) fn launch(
    engine: &Engine,
    program: Arc<Program>,
    encode: OutputEncode,
    destination: Destination,
    output_id: OutputId,
    generation: u64,
    fail_tx: Sender<PipelineEvent>,
) -> Result<Running, StartError> {
    let registration = program
        .failures
        .add(output_id.clone(), generation, fail_tx.clone());
    let OutputEncode {
        key,
        own_audio,
        hardware_held,
        started,
    } = encode;
    let encoders = program.encoders(engine, key, &output_id, &hardware_held)?;
    let origin = program.origin()?;
    let own_audio = if own_audio {
        let (tap, release) = engine.add_output_tap(&output_id)?;
        match program.open_audio(engine, &encoders.key.2, Some(tap), origin) {
            Ok(encode) => Some(OwnAudio {
                encode,
                release: Some(release),
            }),
            Err(err) => {
                release();
                return Err(err.into());
            }
        }
    } else {
        None
    };
    let audio = match &own_audio {
        Some(own) => Arc::clone(&own.encode.session),
        None => program.shared_audio(engine, &encoders, origin)?,
    };
    // Set once the start has succeeded; until then a recording is provisional.
    let keep = Arc::new(AtomicBool::new(false));
    let info = stream_info(&encoders.feed, origin, &encoders.key.2, program.base_fps)?;
    let publishing = matches!(destination, Destination::Publish(_));
    let recording = match &destination {
        Destination::Record(path) => Some(path.clone()),
        Destination::Publish(_) | Destination::Cast(_) => None,
    };
    let sink = Sink::open(destination, &info, Arc::clone(&keep))?;
    let stop = Arc::new(AtomicBool::new(false));
    let drain_by = Arc::new(OnceLock::new());
    let cut = Arc::new(AtomicBool::new(false));
    let stats = PipelineStats::new();
    let output_drops = Arc::new(AtomicU64::new(0));
    let link_drops = Arc::new(AtomicU64::new(0));
    let sent = Arc::new(SentCounters::default());

    // Subscribe before a new session is fed, so its first packets (the first video
    // keyframe among them) are not encoded before the output thread is listening. A
    // session already running gives this output a keyframe on request.
    let queues = Arc::new(Queues {
        video: Mutex::new(encoders.video.subscribe()),
        audio: Mutex::new(audio.subscribe()),
        abandon: Mutex::new(()),
    });
    let shared_queues = Arc::downgrade(&queues);
    program.attach(&encoders);
    match &own_audio {
        Some(own) => own.encode.feed(&program),
        None => {
            if let Some(shared) = lock(&encoders.audio).as_ref() {
                shared.feed(&program);
            }
        }
    }
    let (started_tx, started_rx) = mpsc::channel();
    let output_fail = FailLine::new(fail_tx);
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let output = spawn("jstream-output", {
        let thread_output = output_id.clone();
        let stats = Arc::clone(&stats);
        let own = Arc::clone(&output_drops);
        let link = Arc::clone(&link_drops);
        let sent = Arc::clone(&sent);
        let stop = Arc::clone(&stop);
        let drain_by = Arc::clone(&drain_by);
        let cut = Arc::clone(&cut);
        let fail = output_fail.clone();
        move || {
            // Dropped when this thread ends, even by a panic: `join_output` waits on it.
            let _done = done_tx;
            output_loop(OutputJob {
                output_id: thread_output,
                sink,
                queues,
                stats,
                output_drops: own,
                link_drops: link,
                sent,
                stop,
                drain_by,
                cut,
                fail,
                started: started_tx,
            });
        }
    })?;
    // Returns once the destination has taken the stream's header, or refused it: a
    // refusal is then already on the failure channel, so the start sees it.
    let _ = started_rx.recv();
    let mut running = Running {
        output_id,
        generation,
        stop,
        drain_by,
        cut,
        output: Some(output),
        output_done: publishing.then_some(done_rx),
        output_fail,
        encoders: Some(encoders),
        audio: Some(audio),
        own_audio,
        stats,
        output_drops,
        link_drops,
        queues: shared_queues,
        drop_guard: None,
        sent,
        started,
        meter: None,
        profiled: None,
        registration: Some(registration),
        recording,
        program: Some(program),
    };
    running.arm_stats(engine);
    keep.store(true, Ordering::Release);
    Ok(running)
}

/// Starts a virtual-camera output on `program`: starts the camera at `canvas`, as BGRA8
/// at [`VCAM_FPS`] (30 fps, the camera contract, not the base rate), hands the render
/// thread a tap that sends it every camera tick, and starts the camera thread that
/// publishes them. No encoder session opens.
/// On failure `vcam` drops, which stops the camera and returns its sink to the engine.
/// The stop sets the output's stop flag and waits for the camera thread to stop the
/// camera, as long as it waits for any output thread.
pub(crate) fn launch_vcam(
    program: Arc<Program>,
    mut vcam: VcamOut,
    canvas: FrameSize,
    (output_id, owner): (OutputId, Option<OutputId>),
    generation: u64,
    fail_tx: Sender<PipelineEvent>,
) -> Result<Running, String> {
    let registration = program
        .failures
        .add(output_id.clone(), generation, fail_tx.clone());
    vcam.start(VcamFormat {
        size: canvas,
        pixel_format: PixelFormat::Bgra8,
        frame_period: Timebase::new(1, VCAM_FPS).map_err(|err| format!("frame period: {err}"))?,
    })?;
    let stop = Arc::new(AtomicBool::new(false));
    let output_drops = Arc::new(AtomicU64::new(0));
    let (tap, frames, spare) = camera_channels(Arc::clone(&stop), Arc::clone(&output_drops), owner);
    // The tap goes first: a tap the render thread can't take drops here, with `vcam`
    // still on this thread. A camera thread that fails to start drops its channel
    // ends, and the tap leaves.
    program
        .vcam_taps
        .send(tap)
        .map_err(|_| "the render thread has stopped".to_string())?;
    let fail = FailLine::new(fail_tx);
    let (done_tx, done_rx) = mpsc::channel();
    let output = {
        let (stop, fail) = (Arc::clone(&stop), fail.clone());
        spawn("jstream-vcam", move || {
            run_camera(vcam, canvas, frames, spare, stop, fail, done_tx);
        })?
    };
    Ok(Running {
        output_id,
        generation,
        stop,
        drain_by: Arc::new(OnceLock::new()),
        cut: Arc::new(AtomicBool::new(false)),
        output: Some(output),
        output_done: Some(done_rx),
        output_fail: fail,
        encoders: None,
        audio: None,
        own_audio: None,
        stats: PipelineStats::new(),
        output_drops,
        link_drops: Arc::new(AtomicU64::new(0)),
        queues: Weak::new(),
        drop_guard: None,
        sent: Arc::default(),
        started: Instant::now(),
        meter: None,
        profiled: None,
        registration: Some(registration),
        recording: None,
        program: Some(program),
    })
}

/// Starts a pipeline thread under the caller's `tracing` dispatcher, so what it logs
/// goes where the caller's does: the global one in a host, a test's own in a test.
fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, String> {
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    thread::Builder::new()
        .name(name.into())
        .spawn(move || tracing::dispatcher::with_default(&dispatch, body))
        .map_err(|err| format!("starting the {name} thread: {err}"))
}

fn engine_format() -> Result<AudioFormat, String> {
    AudioFormat::new(
        SAMPLE_RATE,
        ChannelLayout::Stereo,
        SampleFormat::F32Interleaved,
    )
    .map_err(|err| format!("engine audio format: {err}"))
}

/// The base frame period at `fps` in the clock's time base, as the render thread steps.
pub(crate) fn frame_period(clock: Timebase, fps: u32) -> Result<MediaTime, String> {
    let base =
        Timebase::new(FRAME_NUM, fps.max(1)).map_err(|err| format!("frame period: {err}"))?;
    MediaTime::new(1, base)
        .rescale(clock, Rounding::Nearest)
        .map_err(|err| format!("frame period on the media clock: {err}"))
}

/// The size the program stage renders and encodes at: the canvas, rounded down to even
/// sizes (NV12, the encoders' input, halves both for chroma), and at least 2x2. Each
/// capture keeps its own size and is scaled by its item's placement (#433).
pub(crate) fn output_size((width, height): (u32, u32)) -> Result<FrameSize, String> {
    let even = |edge: u32| (edge & !1).max(2);
    FrameSize::new(even(width), even(height)).map_err(|err| format!("output size: {err}"))
}

/// The capture backends, and the platform's GPU context when the render thread
/// composites on it.
pub(crate) struct OpenedCapture {
    pub(crate) backends: captures::Backends,
    pub(crate) context: Option<GpuContext>,
}

/// Picks the capture path (ARCH › GPU pipeline, step 6). Nothing is captured yet: the
/// render thread starts what its snapshots capture ([`RenderCaptures`]).
///
/// The GPU path needs the platform's GPU interop to open a device and the capture
/// backend to deliver frames on it ([`Capture::on_context`]), and likewise the
/// video-device backend for webcams and capture cards ([`VideoDevices::on_context`]).
/// Their streams' frames are textures the render thread samples where they are. When the
/// interop has no device (the fakes, CI, a machine without one), the render thread opens
/// its own and captures deliver CPU frames. When there is a device but a backend has no
/// GPU path, or a GPU capture does not start, captures deliver CPU frames and the render
/// thread still composites on the platform's device. Each fallback is logged.
pub(crate) fn open_capture(parts: &Parts) -> Result<OpenedCapture, String> {
    let context = match parts.gpu.open_device() {
        Ok(context) => Some(context),
        Err(err) => {
            tracing::info!(error = %err, "no GPU interop; compositing on the render thread's own device");
            None
        }
    };
    let gpu = context
        .as_ref()
        .and_then(|context| gpu_capture(parts.capture.as_ref(), context));
    let gpu_devices = context
        .as_ref()
        .and_then(|context| gpu_video_devices(parts.video_devices.as_ref(), context));
    Ok(OpenedCapture {
        backends: captures::Backends {
            cpu: Arc::clone(&parts.capture),
            gpu,
            devices: Arc::clone(&parts.video_devices),
            gpu_devices,
            codecs: Arc::clone(&parts.codecs),
            cameras: Arc::clone(&parts.cameras),
        },
        context,
    })
}

/// The capture backend on `context`, or `None`, logged, when it has no GPU path.
fn gpu_capture(capture: &dyn Capture, context: &GpuContext) -> Option<Arc<dyn Capture>> {
    match capture.on_context(context) {
        Ok(Some(capture)) => Some(capture),
        Ok(None) => {
            tracing::info!("the capture backend has no GPU path; capturing CPU frames");
            None
        }
        Err(err) => {
            tracing::warn!(error = %err, "capture refused the GPU context; capturing CPU frames");
            None
        }
    }
}

/// The video-device backend on `context`, or `None`, logged, when it has no GPU path.
fn gpu_video_devices(
    devices: &dyn VideoDevices,
    context: &GpuContext,
) -> Option<Arc<dyn VideoDevices>> {
    match devices.on_context(context) {
        Ok(Some(devices)) => Some(devices),
        Ok(None) => {
            tracing::info!("the video-device backend has no GPU path; webcams deliver CPU frames");
            None
        }
        Err(err) => {
            tracing::warn!(error = %err, "the video-device backend refused the GPU context; webcams deliver CPU frames");
            None
        }
    }
}

/// The codec `profile` encodes video in. A machine without that encoder fails at the
/// open, and [`check_video_encoder`] names the ones a platform lacks.
fn video_codec(profile: &EncoderProfile) -> Result<Codec, String> {
    match profile.video.codec {
        VideoCodec::H264 => Ok(Codec::H264),
        VideoCodec::Hevc => Ok(Codec::Hevc),
        VideoCodec::Av1 => Ok(Codec::Av1),
        _ => Err("the encoder profile's video codec is not one this engine knows".into()),
    }
}

/// A codec's name in a message.
fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
        Codec::Av1 => "AV1",
        Codec::Aac => "AAC",
        _ => "this codec",
    }
}

/// Why opening a video encoder for `config` failed with `err`, as `output.start`
/// reports it. A missing component keeps the platform's own error, whose remedy (a
/// driver package, the OpenH264 download) says more than any list could (ADR-0060 §6).
/// Otherwise, when the platform's encoder list explains the failure, that names what the
/// machine lacks ([`check_video_encoder`]), with the open's own error logged, and else
/// the open's error stands.
fn video_open_failure(
    codecs: &dyn Codecs,
    config: &VideoEncoderConfig,
    err: &EncodeError,
) -> String {
    let opening = format!("opening the video encoder: {err}");
    if matches!(
        err,
        EncodeError::Open(jstream_platform::PlatformError::MissingComponent { .. })
    ) {
        return opening;
    }
    match check_video_encoder(codecs, config) {
        Err(lacks) => {
            // The list's message replaces the open's error for the user; log the open's
            // own so a list that disagrees with the open (#812) still shows the cause.
            tracing::warn!(error = %err, "{lacks}");
            lacks
        }
        Ok(()) => opening,
    }
}

/// Whether `codecs` lists a hardware encoder for `codec`, or can't list its encoders:
/// only then can a held hardware session be what refuses a new one.
fn hardware_listed(codecs: &dyn Codecs, codec: Codec) -> bool {
    codecs
        .list()
        .map_or(true, |list| lists_hardware(&list, codec))
}

/// Whether `list` has a hardware video encoder for `codec`.
fn lists_hardware(list: &[CodecInfo], codec: Codec) -> bool {
    list.iter()
        .any(|info| info.role == CodecRole::VideoEncoder && info.codec == codec && info.hardware)
}

/// Why a session that prefers hardware for `codec` opened in software, from the
/// encoders `codecs` lists: the machine lists none, or one is listed but refused the
/// session (its settings, or a session limit outside this engine), or the platform
/// can't list them.
fn why_software(codecs: &dyn Codecs, codec: Codec) -> String {
    let name = codec_name(codec);
    match codecs.list() {
        Ok(list) if lists_hardware(&list, codec) => {
            format!("the hardware {name} encoder refused the session")
        }
        Ok(_) => format!("this machine has no hardware {name} encoder"),
        Err(err) => {
            format!("no hardware {name} encoder opened, and the encoders can't be listed: {err}")
        }
    }
}

/// Why `codecs` can't encode `config`'s codec with its hardware preference, from the
/// encoders the platform lists, so that a failed `output.start` names what the machine
/// lacks ("this machine has no hardware AV1 encoder") rather than how an open failed.
/// The codec in a profile is collection state, valid on any machine, so this is only
/// consulted when an output's encoder fails to open, never when the profile is edited,
/// and never before the open, which stays the authority. A platform that can't list its
/// codecs passes.
fn check_video_encoder(codecs: &dyn Codecs, config: &VideoEncoderConfig) -> Result<(), String> {
    let Ok(list) = codecs.list() else {
        return Ok(());
    };
    let found: Vec<bool> = list
        .iter()
        .filter(|info| info.role == CodecRole::VideoEncoder && info.codec == config.codec)
        .map(|info| info.hardware)
        .collect();
    let name = codec_name(config.codec);
    let (hardware, software) = (found.contains(&true), found.contains(&false));
    match config.hardware {
        _ if found.is_empty() => Err(format!("this machine has no {name} encoder")),
        HardwarePreference::Require if !hardware => Err(format!(
            "this machine has no hardware {name} encoder, and the encoder profile requires one"
        )),
        HardwarePreference::Avoid if !software => Err(format!(
            "this machine has no software {name} encoder, and the encoder profile avoids hardware"
        )),
        _ => Ok(()),
    }
}

/// The video encoder settings for `profile` at `feed`'s size and rate.
fn video_config(
    feed: &Feed,
    profile: &EncoderProfile,
    base_fps: u32,
) -> Result<VideoEncoderConfig, String> {
    let period = Timebase::new(FRAME_NUM.saturating_mul(feed.divisor), base_fps.max(1))
        .map_err(|err| format!("frame period: {err}"))?;
    let video = &profile.video;
    let rate_control = match video.rate_control {
        ProfileRate::Cbr { kbps } => RateControl::Cbr { kbps },
        ProfileRate::Vbr { kbps, max_kbps } => RateControl::Vbr { kbps, max_kbps },
        _ => return Err("the encoder profile's rate control is not one this engine knows".into()),
    };
    let hardware = match video.hardware {
        ProfileHardware::Avoid => HardwarePreference::Avoid,
        ProfileHardware::Require => HardwarePreference::Require,
        _ => HardwarePreference::Prefer,
    };
    Ok(VideoEncoderConfig {
        codec: video_codec(profile)?,
        size: feed.size,
        // The mix is read back as NV12 when only encoders take it (ADR-0117 §4); a
        // session converts an RGBA8 frame on its own thread.
        input_format: PixelFormat::Nv12,
        frame_period: period,
        rate_control,
        // Frames per keyframe interval at the mix's rate, at least one.
        keyframe_interval: video
            .keyframe_interval_s
            .saturating_mul(base_fps.max(1))
            .checked_div(FRAME_NUM.saturating_mul(feed.divisor))
            .unwrap_or(1)
            .max(1),
        hardware,
    })
}

/// Opens the video session on the platform's GPU context when the codecs take its
/// encode targets there, and otherwise for CPU frames (ARCH › GPU pipeline, step 6).
/// A fallback from a context is logged.
fn open_video(
    codecs: &dyn Codecs,
    context: Option<&GpuContext>,
    feed: &Feed,
    profile: &EncoderProfile,
    base_fps: u32,
) -> Result<VideoSession, String> {
    let config = video_config(feed, profile, base_fps)?;
    let session = VideoSession::open_on(codecs, context, config, SessionOptions::default())
        .map_err(|err| video_open_failure(codecs, &config, &err))?;
    match session.path() {
        VideoPath::Gpu => tracing::info!("the video encoder takes GPU frames"),
        VideoPath::Cpu {
            fallback: Some(why),
        } => tracing::info!(reason = %why, "the video encoder takes CPU frames"),
        VideoPath::Cpu { fallback: None } => {}
    }
    Ok(session)
}

fn open_audio_encoder(
    codecs: &dyn Codecs,
    format: AudioFormat,
    profile: &EncoderProfile,
) -> Result<AudioSession, String> {
    let config = AudioEncoderConfig {
        codec: Codec::Aac,
        input_format: format,
        kbps: profile.audio.kbps,
    };
    AudioSession::open(codecs, config, SessionOptions::default())
        .map_err(|err| format!("opening the audio encoder: {err}"))
}

/// How far behind the clock the mixer stamps its blocks, on the clock's timebase.
fn mixer_latency(clock: &dyn MediaClock, mixer: &Mixer) -> Result<MediaTime, String> {
    let config = mixer.config();
    let frames = i64::try_from(config.latency_frames)
        .map_err(|_| "mixer latency does not fit a timestamp".to_string())?;
    let sample =
        Timebase::per_second(config.sample_rate).map_err(|err| format!("mixer timebase: {err}"))?;
    MediaTime::new(frames, sample)
        .rescale(clock.timebase(), Rounding::Up)
        .map_err(|err| format!("mixer latency: {err}"))
}

fn stream_info(
    feed: &Feed,
    origin: MediaTime,
    profile: &EncoderProfile,
    base_fps: u32,
) -> Result<StreamInfo, String> {
    let video_kbps = match profile.video.rate_control {
        ProfileRate::Cbr { kbps } | ProfileRate::Vbr { kbps, .. } => kbps,
        _ => 0,
    };
    Ok(StreamInfo {
        codec: video_codec(profile)?,
        size: feed.size,
        origin,
        frame_rate: f64::from(base_fps.max(1)) / f64::from(FRAME_NUM.saturating_mul(feed.divisor)),
        video_kbps,
        audio_kbps: profile.audio.kbps,
        sample_rate: SAMPLE_RATE,
    })
}

/// A video session the render thread pushes frames into, and which kind it takes.
pub(crate) struct VideoTap {
    pub(crate) input: TapInput,
    /// GPU frames: NV12 encode targets on the render thread's context
    /// ([`VideoPath::Gpu`]). Otherwise CPU RGBA8.
    gpu: bool,
    /// A GPU session's claim on the context, released once the render thread has the
    /// tap ([`Frames::add`]), from when [`Frames::feeds_gpu`] keeps it there.
    claim: Option<GpuClaim>,
    /// Where the frames pushed are copied while a `quality.probe` is armed (ADR-0145):
    /// an output's session has one, a preview's none.
    probe: Option<Arc<ProbeTap>>,
    /// A preview stream's tap: its picture stays on this machine, and gives way to the
    /// outputs' while the GPU is behind ([`yields`]).
    local: bool,
    /// A GPU session's encode targets, allocated by the thread that started it so the
    /// render thread does not stall on them (#1689): they become its mix's ring when
    /// that has none yet ([`Frames::add`]). Empty for any other tap.
    targets: Vec<GpuFrame>,
    /// A preview's tap whose session moved to another picture once this is set
    /// ([`Program::attach_preview`]): it takes no more frames, and goes.
    cut: Option<Arc<AtomicBool>>,
}

impl VideoTap {
    /// Whether a probe is armed on the session, so its frames are copied.
    fn probed(&self) -> bool {
        self.probe.as_ref().is_some_and(|probe| probe.armed())
    }

    /// Whether its session moved to another picture, so it takes no more frames.
    fn is_cut(&self) -> bool {
        self.cut
            .as_ref()
            .is_some_and(|cut| cut.load(Ordering::Acquire))
    }
}

/// Where a [`VideoTap`]'s frames go.
pub(crate) enum TapInput {
    /// An encoder session's input.
    Session(VideoInput),
    /// A JPEG or PNG preview stream's pictures (ADR-0117 §6).
    Pictures(PictureInput),
}

impl From<VideoInput> for TapInput {
    fn from(input: VideoInput) -> Self {
        Self::Session(input)
    }
}

impl TapInput {
    /// Pushes the frame `pixels` of `size`, stamped `pts`: NV12 when `planar`, else
    /// RGBA8. A picture stream and a session opened for RGBA8 (a preview's H.264 at an
    /// odd size) take only RGBA8, so they skip an NV12 frame, one left from before they were
    /// attached. `false` once its reader has gone.
    fn push(&self, size: FrameSize, pts: MediaTime, pixels: &[u8], planar: bool) -> bool {
        match self {
            Self::Session(input) if planar && input.format() != PixelFormat::Nv12 => true,
            Self::Session(input) => push_frame(input, size, pts, pixels, planar),
            Self::Pictures(_) if planar => true,
            Self::Pictures(pictures) => pictures.push(size, pts, || Arc::new(pixels.to_vec())),
        }
    }

    /// [`Self::push`] for the mix's shown frame, which the reader shares rather than
    /// takes a copy of: a session's frame is planes over `pixels`, and a picture is
    /// `pixels` itself.
    fn push_shared(
        &self,
        size: FrameSize,
        pts: MediaTime,
        pixels: &Arc<Vec<u8>>,
        planar: bool,
    ) -> bool {
        match self {
            Self::Session(input) if planar && input.format() != PixelFormat::Nv12 => true,
            Self::Session(input) => push_shared_frame(input, size, pts, pixels, planar),
            Self::Pictures(_) if planar => true,
            Self::Pictures(pictures) => pictures.push(size, pts, || Arc::clone(pixels)),
        }
    }

    /// The collector's share of it, once its reader has gone (R-RT-003).
    fn into_garbage(self) -> Garbage {
        match self {
            Self::Session(input) => Garbage::Video(input),
            Self::Pictures(pictures) => Garbage::Pictures(pictures),
        }
    }
}

/// How many pictures a JPEG or PNG preview stream on the program stage may have waiting.
/// The sender takes one off the queue before it encodes it, so two can wait while a
/// third is being encoded. The render thread drops a frame beyond that.
const PICTURE_DEPTH: usize = 2;

/// One frame the program stage read back for a JPEG or PNG preview stream.
pub(crate) struct Picture {
    pub(crate) size: FrameSize,
    /// The time it was drawn for.
    pub(crate) pts: MediaTime,
    /// Tightly packed RGBA8, shared with the stage, which never writes it again while
    /// a picture holds it.
    pub(crate) rgba: Arc<Vec<u8>>,
}

/// The render thread's end of a JPEG or PNG preview stream's pictures: never blocks, and
/// allocates a frame only when the stream has room for it.
#[derive(Clone)]
pub(crate) struct PictureInput {
    pictures: mpsc::SyncSender<Picture>,
    shared: Arc<PictureQueue>,
}

/// What both ends of a picture queue read.
#[derive(Default)]
struct PictureQueue {
    /// Pictures sent and not yet received.
    waiting: AtomicUsize,
    /// The reader has gone.
    closed: AtomicBool,
}

/// The stream's end of its pictures, read on its own thread.
pub(crate) struct PictureOutput {
    pictures: Receiver<Picture>,
    shared: Arc<PictureQueue>,
}

/// A JPEG or PNG preview stream's picture queue, [`PICTURE_DEPTH`] deep.
pub(crate) fn picture_queue() -> (PictureInput, PictureOutput) {
    let (sender, pictures) = mpsc::sync_channel(PICTURE_DEPTH);
    let shared = Arc::new(PictureQueue::default());
    (
        PictureInput {
            pictures: sender,
            shared: Arc::clone(&shared),
        },
        PictureOutput { pictures, shared },
    )
}

impl PictureInput {
    /// Queues a picture of the pixels `rgba` returns, unless the stream already has
    /// [`PICTURE_DEPTH`] waiting, when this frame is dropped (R-RT-004) and `rgba` is not
    /// called. `false` once the reader has gone.
    fn push(&self, size: FrameSize, pts: MediaTime, rgba: impl FnOnce() -> Arc<Vec<u8>>) -> bool {
        if self.shared.closed.load(Ordering::Acquire) {
            return false;
        }
        if self.shared.waiting.load(Ordering::Acquire) >= PICTURE_DEPTH {
            return true;
        }
        self.shared.waiting.fetch_add(1, Ordering::AcqRel);
        let picture = Picture {
            size,
            pts,
            rgba: rgba(),
        };
        match self.pictures.try_send(picture) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => {
                self.shared.waiting.fetch_sub(1, Ordering::AcqRel);
                true
            }
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        }
    }
}

impl PictureOutput {
    /// The next picture, waiting at most `wait`; an error once the stage let go of its
    /// end ([`RecvTimeoutError::Disconnected`]).
    pub(crate) fn recv(&self, wait: Duration) -> Result<Picture, RecvTimeoutError> {
        let picture = self.pictures.recv_timeout(wait)?;
        self.shared.waiting.fetch_sub(1, Ordering::AcqRel);
        Ok(picture)
    }
}

impl Drop for PictureOutput {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}

/// Whether video sessions may open on the platform's GPU context, shared by
/// [`Program::encoders`] and the render thread.
///
/// A session that opens on the GPU path needs the render thread to stay on the context,
/// but the thread learns of it only when it drains the session's tap. A fallback in
/// between would leave it with no encode targets for the session, failing every output
/// on the stage (#699, #733). So the session claims the context before it opens, and the
/// claim lasts until the thread has the tap. A fallback shuts the gate first and then
/// looks for claims: either the session sees the gate shut and opens on the CPU path, or
/// the thread sees its claim and stays (every access is `SeqCst`, so one of the two
/// sees the other's write).
#[derive(Debug, Default)]
pub(crate) struct GpuGate {
    /// Set once the render thread has left the context, and never cleared after that.
    shut: AtomicBool,
    /// GPU sessions opened whose tap the render thread doesn't have yet.
    claims: AtomicUsize,
}

/// One session's claim on the context ([`GpuGate`]), released when dropped.
#[derive(Debug)]
pub(crate) struct GpuClaim(Arc<GpuGate>);

impl Drop for GpuClaim {
    fn drop(&mut self) {
        self.0.claims.fetch_sub(1, Ordering::SeqCst);
    }
}

impl GpuGate {
    /// A claim for a session about to open on the context, or `None` once the render
    /// thread has left it: the session then opens on the CPU path.
    ///
    /// It is taken before the encoder opens, since a later claim would reopen the race,
    /// so it holds a composite-error fallback off for the whole open, also for an encoder
    /// that ends up on the CPU path (whose claim is then dropped).
    fn claim(self: &Arc<Self>) -> Option<GpuClaim> {
        self.claims.fetch_add(1, Ordering::SeqCst);
        let claim = GpuClaim(Arc::clone(self));
        (!self.shut.load(Ordering::SeqCst)).then_some(claim)
    }

    /// Shuts the gate for a fallback, unless a session has claimed the context: then it
    /// stays open and the render thread must stay on the context too. Returns whether
    /// it shut.
    fn leave(&self) -> bool {
        self.shut.store(true, Ordering::SeqCst);
        if self.claims.load(Ordering::SeqCst) == 0 {
            return true;
        }
        self.shut.store(false, Ordering::SeqCst);
        false
    }

    /// Shuts the gate whatever the claims: the context's device is lost.
    fn shut(&self) {
        self.shut.store(true, Ordering::SeqCst);
    }
}

struct RenderJob {
    /// The captures, whose streams and backends use the platform's GPU context: dropped
    /// before it, here and in the render loop.
    captures: RenderCaptures,
    /// The platform's GPU context the compositor opens on, or `None` for its own device.
    /// The render loop drops it last, after the encode targets, the compositor and the
    /// captures, also when it has left the GPU path.
    context: Option<Arc<GpuContext>>,
    /// Allocates the encode targets on `context`.
    gpu: Arc<dyn GpuInterop>,
    /// The live sources painting on `context`, to take it away from them when the thread
    /// leaves the GPU path. `None` without a context.
    gpu_sources: Option<GpuSources>,
    reader: RenderReader,
    /// Takes the input of a session that has finished, so the render thread never drops
    /// the last reference to it (R-RT-003).
    collector: Collector,
    open: OpenDraw,
    /// How long a fallback from the GPU path may take to open the compositor on a device
    /// of its own: the bound `output.start` gives the first open.
    open_timeout: Duration,
    clock: Arc<dyn MediaClock>,
    /// The sessions to push frames into, as they are opened, with what each is fed.
    inputs: Receiver<(Feed, VideoTap)>,
    /// The virtual cameras to publish frames to, as their outputs start.
    cams: Receiver<VcamTap>,
    size: FrameSize,
    period: MediaTime,
    /// The base frame rate this stage opened at (ADR-0119).
    base_fps: u32,
    stop: Arc<AtomicBool>,
    ready: mpsc::Sender<Result<(), String>>,
    readbacks: Arc<AtomicU64>,
    gpu_captures: Arc<AtomicU64>,
    gpu_fallbacks: Arc<AtomicU64>,
    gpu_losses: Arc<AtomicU64>,
    /// Shut once the thread leaves the platform's context ([`GpuGate`]).
    gpu_gate: Arc<GpuGate>,
    drops: DropSnapshot,
    fail: Sender<PipelineEvent>,
    /// Told of each lost device, with the pack kinds drawn before it, and of each pack
    /// kind whose pass ran too long (#349): the engine handles them on its
    /// `jstream-device-losses` thread, never on this one.
    losses: Sender<GpuEvent>,
    /// Times each tick and its units for `profile.get` (ADR-0103), and guards the pack
    /// passes' GPU time (#349, [`PassGuard`](crate::runtime::PassGuard)).
    meter: DrawMeter,
}

/// The render thread's boundary: a panic outside a tick (opening the compositor,
/// stopping the captures) is caught here and reported as fatal.
fn render_thread(job: RenderJob) {
    let fail = job.fail.clone();
    if let Err(panic) = panic::catch_unwind(AssertUnwindSafe(|| render_loop(job))) {
        report(
            &fail,
            format!("the render thread panicked: {}", panic_message(&*panic)),
        );
    }
}

/// What the render thread keeps between ticks. The buffers are reused, so a tick
/// allocates only the frames the encoders take ownership of.
struct Frames {
    /// The pictures drawn for the sessions, one per [`Feed`]: where a tick composites.
    mixes: Vec<MixFrame>,
    /// For each of `mixes`, the last frame composited in full, repeated when a tick
    /// cannot draw; a frame read back takes its place when a draw succeeds. Shared with
    /// the readers it is pushed to, so no push copies it.
    shown: Vec<Arc<Vec<u8>>>,
    /// For each of `mixes`, the sessions it feeds.
    targets: Vec<Vec<VideoTap>>,
    /// For each of `mixes`, its encode targets, for the sessions on the GPU path.
    encode: Vec<MixEncode>,
    /// The owners of the program frames at the program stage's size that the virtual
    /// cameras need, so each is drawn even with no session on it: `None` for a camera
    /// without its own video chain, which shares the program frame of an output that
    /// shows no mix, or the camera's output for one with a chain (ADR-0080 §2).
    held: Vec<Option<OutputId>>,
    /// Frames GPU sessions missed because the GPU was behind, one per such session,
    /// since the render loop last took the count ([`Frames::draw`]).
    behind: u64,
}

impl Frames {
    /// Feeds `input` the frames of `feed`, drawn alongside an existing session's with
    /// the same feed. The tap's encode targets become the mix's ring when it has none
    /// yet; otherwise they go to `free`, so the render thread frees nothing (R-RT-003).
    fn add(&mut self, feed: Feed, mut tap: VideoTap, mut free: impl FnMut(Garbage)) {
        // From here `feeds_gpu` keeps the thread on the context, so the claim can go.
        drop(tap.claim.take());
        let targets = std::mem::take(&mut tap.targets);
        let found = self.mixes.iter().position(|frame| {
            frame.mix == feed.mix
                && frame.size == feed.size
                && frame.divisor == feed.divisor
                && frame.owner == feed.owner
                && frame.scene == feed.scene
        });
        let at = match found {
            Some(at) => {
                self.targets[at].push(tap);
                at
            }
            None => {
                self.mixes.push(MixFrame {
                    scene: feed.scene,
                    ..MixFrame::new(feed.mix, feed.size, feed.divisor, feed.owner)
                });
                self.shown.push(Arc::default());
                self.targets.push(vec![tap]);
                self.encode.push(MixEncode::default());
                self.mixes.len() - 1
            }
        };
        if targets.is_empty() {
            return;
        }
        let ring = &mut self.encode[at].ring;
        if ring.slots.is_empty() && targets.len() == encode_ring_len() {
            ring.slots = targets;
        } else {
            free(Garbage::Targets(targets));
        }
    }

    /// Stops drawing the mixes that feed no session any more, handing their buffers to
    /// `free` so the render thread frees nothing (R-RT-003).
    fn prune(&mut self, mut free: impl FnMut(Garbage)) {
        // A tap whose session moved to another picture goes even if its mix isn't due.
        for targets in &mut self.targets {
            if targets.iter().any(VideoTap::is_cut) {
                free(Garbage::Inputs(
                    targets.extract_if(.., |tap| tap.is_cut()).collect(),
                ));
            }
        }
        let mut at = 0;
        while at < self.targets.len() {
            let held = self.holds(&self.mixes[at], self.mixes[at].size);
            if self.targets[at].is_empty() && !held {
                free(Garbage::Inputs(self.targets.swap_remove(at)));
                let mut mix = self.mixes.swap_remove(at);
                mix.recycle_earlier(&mut free);
                free(Garbage::Pixels(mix.out));
                if mix.landing.capacity() > 0 {
                    free(Garbage::Pixels(mix.landing));
                }
                for buffer in mix.retired.drain(..) {
                    free(Garbage::Shared(buffer));
                }
                free(Garbage::Shared(self.shown.swap_remove(at)));
                // `shown` is a clone of one of the ring's targets.
                let MixEncode { ring, shown, .. } = self.encode.swap_remove(at);
                drop(shown);
                free(Garbage::Targets(ring.slots));
            } else {
                at += 1;
            }
        }
    }

    /// Keeps the program at the program stage's `size` drawn on every tick for each of
    /// `owners`, the virtual cameras' ([`Frames::held`]), adding its frame if no session
    /// has it yet. Once no longer held, [`prune`](Self::prune) drops it like any feed
    /// with no session left. Allocates only when the owners change.
    fn hold_program<'a>(
        &mut self,
        owners: impl Iterator<Item = Option<&'a OutputId>> + Clone,
        size: FrameSize,
    ) {
        let same = owners.clone().count() == self.held.len()
            && owners
                .clone()
                .zip(&self.held)
                .all(|(new, old)| new == old.as_ref());
        if !same {
            self.held = owners.map(Option::<&OutputId>::cloned).collect();
        }
        for at in 0..self.held.len() {
            if self.program_frame(size, self.held[at].as_ref()).is_none() {
                let owner = self.held[at].clone();
                self.mixes.push(MixFrame::new(None, size, 1, owner));
                self.shown.push(Arc::default());
                self.targets.push(Vec::new());
                self.encode.push(MixEncode::default());
            }
        }
    }

    /// Whether a virtual camera needs `frame`, the program at the program stage's
    /// `size`.
    fn holds(&self, frame: &MixFrame, size: FrameSize) -> bool {
        self.held
            .iter()
            .any(|owner| is_program(frame, size, owner.as_ref()))
    }

    /// Where the program at the program stage's `size` for `owner`, drawn on every
    /// tick, is kept.
    fn program_frame(&self, size: FrameSize, owner: Option<&OutputId>) -> Option<usize> {
        self.mixes
            .iter()
            .position(|frame| is_program(frame, size, owner))
    }

    /// Marks the mixes due on base tick `index` and returns how many are. A mix is due
    /// once `index` reaches its `next` tick, which is then `divisor` ticks on, so an
    /// overrun that skips its tick delays it rather than starving it, and it never gets
    /// frames closer together than its divisor.
    ///
    /// A picture only preview streams take that a larger one of the same mix can be
    /// scaled down to ([`scale_source`]) is scaled from it ([`MixFrame::scaled_from`])
    /// and waits for it: due on a tick it is due, and otherwise on the next of that
    /// one's ticks, so the scene is never drawn a second time for it.
    fn schedule(&mut self, index: u64) -> u64 {
        for frame in &mut self.mixes {
            frame.due = index >= frame.next;
            frame.priming = false;
        }
        for at in 0..self.mixes.len() {
            let from = scale_source(&self.mixes, &self.targets, at);
            if let Some(from) = from
                && !self.mixes[from].due
            {
                self.mixes[at].due = false;
            }
            self.mixes[at].scaled_from = from;
        }
        let mut due = 0;
        for frame in &mut self.mixes {
            if frame.due {
                frame.next = index.saturating_add(u64::from(frame.divisor.max(1)));
            }
            due += u64::from(frame.due);
        }
        due
    }

    /// Whether a session takes this program's GPU frames (encode targets).
    fn feeds_gpu(&self) -> bool {
        self.targets.iter().flatten().any(|tap| tap.gpu)
    }

    /// Sets out what each due mix is drawn into on this tick: a readback while a session
    /// on the CPU path is fed it (or, for the program at the stage's `size`, while a
    /// virtual camera needs it, [`Frames::held`]), and the next free encode target of its ring
    /// while a session on the GPU path is. A mix whose ring has none free gets no
    /// target, and its GPU sessions miss the tick's frame. Returns how many sessions
    /// missed it, for [`encode_frame_drops`].
    ///
    /// # Errors
    /// A ring that cannot be allocated ([`EncodeRing::next`]), which is fatal. No mix
    /// gets a target then.
    fn prepare(
        &mut self,
        gpu: &dyn GpuInterop,
        context: Option<&GpuContext>,
        size: FrameSize,
    ) -> Result<u64, String> {
        let held = &self.held;
        let mut missed: u64 = 0;
        for ((frame, taps), encode) in self
            .mixes
            .iter_mut()
            .zip(&self.targets)
            .zip(&mut self.encode)
        {
            let held = held
                .iter()
                .any(|owner| is_program(frame, size, owner.as_ref()));
            // A GPU session is read back too while a probe is armed on it: the readback
            // is its reference frame (ADR-0145).
            let fed = held || taps.iter().any(|tap| !tap.gpu);
            let probed = taps.iter().any(|tap| tap.probed());
            frame.readback = fed || probed;
            frame.probe_only = frame.readback && !fed;
            // Only encoder sessions opened for NV12 take it, a preview's H.264 at an
            // even size among them: a camera, a picture stream and a session opened
            // for RGBA (a preview's at an odd size) need RGBA, and so does a probe's
            // reference.
            frame.planar = fed
                && !held
                && !probed
                && taps.iter().all(|tap| {
                    tap.gpu
                        || matches!(&tap.input, TapInput::Session(input) if input.format() == PixelFormat::Nv12)
                })
                && frame.size.width() % 2 == 0
                && frame.size.height() % 2 == 0;
            frame.local = only_local(frame.scene.is_some(), held, taps);
            // A first draw is not read back: its frame would reach the sessions a long
            // tick before the next. Its encode target is still set out, so the ring
            // and the converter are made on this tick too.
            frame.priming = frame.due && !frame.primed;
            if frame.priming {
                frame.readback = false;
                frame.probe_only = false;
            }
            encode.starved = false;
            frame.starved = false;
            let gpu_taps = taps.iter().filter(|tap| tap.gpu).count() as u64;
            if !frame.due || gpu_taps == 0 {
                continue;
            }
            match encode
                .ring
                .next(gpu, context, frame.size, encode.shown.as_ref())
            {
                Ok(Some(target)) => frame.nv12 = Some(target),
                Ok(None) => {
                    encode.starved = true;
                    frame.starved = true;
                    missed = missed.saturating_add(gpu_taps);
                }
                Err(err) => {
                    for frame in &mut self.mixes {
                        frame.nv12 = None;
                    }
                    return Err(err);
                }
            }
        }
        Ok(missed)
    }

    /// Composites the due mixes of `shot` as it is at `at`, with the live values `live`
    /// applied, into what [`prepare`](Self::prepare) set out, and, on success, makes each
    /// the shown frame:
    /// its readback swapped into `shown`, and its encode target kept as the mix's
    /// `shown` one. Returns the GPU images the compositor let go of.
    ///
    /// A monitored scene not begun by `deadline` is skipped and counted.
    fn draw(
        &mut self,
        draw: &mut DrawFn,
        (shot, scenes, live, warm): (&Shot, &SceneShots, &LiveParams, (&WarmModels, &WarmStills)),
        captures: &RenderCaptures,
        (at, deadline): (MediaTime, Instant),
        meter: &mut DrawMeter,
    ) -> Result<Option<Reclaimed>, DrawError> {
        for frame in &mut self.mixes {
            frame.deadline = frame.scene.is_some().then_some(deadline);
        }
        let drawn = draw(
            shot,
            scenes,
            live,
            captures,
            &mut self.mixes,
            at,
            meter,
            warm,
        );
        self.settle(drawn.is_ok());
        drawn
    }

    /// What follows a tick's draw, which succeeded or not (`drawn`): each mix's frame
    /// read back and its encode target become its shown ones, and a mix drawn for the
    /// first time is primed.
    fn settle(&mut self, drawn: bool) {
        for (((frame, shown), encode), taps) in self
            .mixes
            .iter_mut()
            .zip(&mut self.shown)
            .zip(&mut self.encode)
            .zip(&self.targets)
        {
            let target = frame.nv12.take();
            // The draw gave the target up: the GPU was behind ([`EncodeFlights`]).
            if std::mem::take(&mut frame.starved) && !encode.starved {
                encode.starved = true;
                let gpu_taps = taps.iter().filter(|tap| tap.gpu).count() as u64;
                self.behind = self.behind.saturating_add(gpu_taps);
            }
            // A frame read back reaches `shown` once its map has finished, whatever this
            // tick's draw did.
            if let Some(pts) = frame.ready.take() {
                let read = Arc::new(std::mem::take(&mut frame.out));
                frame.out = frame.retire(std::mem::replace(shown, read));
                frame.shown_planar = frame.out_planar;
                frame.fresh = Some(pts);
            }
            if frame.due
                && drawn
                && let Some(target) = target
            {
                encode.shown = Some(target);
            }
            if frame.priming && drawn {
                frame.primed = true;
            }
        }
    }

    /// Whether this tick drew a mix for the first time, and otherwise only pictures this
    /// machine alone sees ([`MixFrame::local`]): no output was owed the ticks it ran
    /// over, so the next is due at once and none counts as skipped. A running preview
    /// just misses those ticks, as it does while it gives way ([`yields`]).
    fn only_primed(&self) -> bool {
        let mut primed = false;
        for frame in self.mixes.iter().filter(|frame| frame.due) {
            if frame.priming && frame.primed {
                primed = true;
            } else if !frame.local {
                return false;
            }
        }
        primed
    }
}

/// Composites on every base-rate tick of the media clock.
///
/// Each tick first adopts the render snapshot the control side published last, then the
/// live values on the parameter channel, which costs two pointer compares unless a new
/// one arrived ([`RenderReader::adopt`]); the thread never takes the collection lock,
/// and hands a lost device to the engine's `jstream-device-losses` thread. Its generation is stamped as the thread
/// starts and whenever it changes. The stopped marker is published when the loop ends,
/// and when a fatal error stops the drawing.
///
/// Recoverable: the capture mailbox failing or having no new frame repeats the last
/// capture, and a composite error repeats the last composited frame, up to
/// [`MAX_DRAW_ERRORS`] in a row. On the platform's context, [`GPU_FALLBACK_ERRORS`] in a
/// row leave the GPU path once ([`Switch`]): while the compositor opens on a device of
/// its own, the thread repeats the last frames, and the count starts again after it.
/// No fallback starts while a session takes the context's GPU frames
/// ([`Frames::feeds_gpu`]), or has claimed the context and its tap is on the way
/// ([`GpuGate`]): the errors then run on to [`MAX_DRAW_ERRORS`].
/// Fatal, reported on the failure channel: more composite errors than
/// [`MAX_DRAW_ERRORS`], a lost context device while a session takes its GPU frames, an
/// encode ring that cannot be had ([`EncodeRing::next`]), a fallback whose compositor
/// does not open, panics or does not open in time, a panic inside a tick (the compositor's state is unknown), and a frame
/// time that overflows. After a fatal error the thread keeps pushing the last
/// frame until the pipeline stops, so the stream does not freeze before teardown. A
/// tick that falls a whole period or more behind the clock skips to the current tick
/// and counts the ticks it skipped in `render_ticks` (R-RT-004), so video pts stay on
/// the clock that stamps audio.
///
/// Each session the program hands the thread names its [`Feed`]: the mix to draw, its
/// size, and every how many base ticks. The thread draws each feed once per due tick,
/// all of them in one frame of the compositor's cache, and pushes it to every session
/// with that feed; a feed whose mix the collection has deleted draws the program. Every
/// virtual camera's tap gets the program at the program stage's size on every tick, so while a
/// camera runs that feed is drawn even with no session on it. A session that refuses
/// input because it has finished is let go of, and so is a tap whose output is stopping
/// or whose camera thread has ended, both to the collector; a feed with no session (and
/// for the program, no camera) left stops being drawn. The thread runs until the program
/// stops. While it has no session and no camera it draws nothing.
fn render_loop(job: RenderJob) {
    // `context` is bound first, so on an early return it drops last, after the captures.
    let RenderJob {
        context,
        gpu,
        mut captures,
        mut gpu_sources,
        mut reader,
        collector,
        open,
        open_timeout,
        clock,
        inputs,
        cams: cam_inputs,
        size,
        period,
        base_fps,
        stop,
        ready,
        readbacks,
        gpu_captures,
        gpu_fallbacks,
        gpu_losses,
        gpu_gate,
        drops,
        fail,
        losses: loss_sender,
        mut meter,
    } = job;
    let max_errors = max_draw_errors(base_fps);
    let fallback_errors = gpu_fallback_errors(base_fps);
    let camera_every = u64::from(base_fps / VCAM_FPS).max(1);
    let mut cams: Vec<VcamTap> = Vec::new();
    let mut draw = match open(context.as_deref()) {
        Ok(draw) => draw,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    reader.start();
    captures.set_on_gpu(context.is_some());
    // Whether the compositor is on the context, so it can still leave it.
    let mut on_context = context.is_some();
    // A fallback from the GPU path that is opening: no drawing until it is done.
    let mut switch: Option<Switch> = None;
    let mut frames = Frames {
        mixes: Vec::new(),
        shown: Vec::new(),
        targets: Vec::new(),
        encode: Vec::new(),
        held: Vec::new(),
        behind: 0,
    };
    let mut next: Option<MediaTime> = None;
    // Base ticks since the thread started, skipped ones included: the mixes with a
    // divisor draw on every `divisor`th, or later when an overrun skips one.
    let mut index: u64 = 0;
    let mut skipped: u64 = 0;
    // Frames not read back because every readback buffer was still on its way.
    let mut unread: u64 = 0;
    // Frames GPU sessions missed because their mix's every encode target was held, or
    // because the GPU was behind.
    let mut encode_held: u64 = 0;
    let mut draw_errors: u32 = 0;
    // When the device was lost, within the last `LOSS_WINDOW`: at most
    // `MAX_DEVICE_LOSSES`, as the third ends the drawing.
    let mut losses: Vec<Instant> = Vec::with_capacity(MAX_DEVICE_LOSSES);
    // Set once the engine has handled the last loss: a new device draws only after.
    let mut loss_handled: Option<Arc<AtomicBool>> = None;
    // Set by a fatal error: stop drawing and repeat `shown` until the pipeline stops. A
    // session that arrives afterwards with a new feed has nothing drawn to repeat, so
    // it gets no frames until the pipeline (already failing) stops.
    let mut broken = false;
    // Audio motion modifiers' meters and envelopes (ADR-0100), followed once a tick.
    let mut follower = crate::reactive::Follower::default();
    let mut watched = Watched::default();
    let budget = frame_budget_at(base_fps);
    while !stop.load(Ordering::Relaxed) {
        for (feed, tap) in inputs.try_iter() {
            frames.add(feed, tap, |garbage| collector.free(garbage));
        }
        cams.extend(cam_inputs.try_iter());
        frames.hold_program(cams.iter().map(VcamTap::owner), size);
        frames.prune(|garbage| collector.free(garbage));
        if frames.mixes.is_empty() {
            // No session to draw for, so no tick is due and none counts as skipped;
            // the first tick after a session arrives is the next one on the frame grid,
            // so its frame and the next are a whole period apart (#1851). It still
            // adopts the latest snapshot, so a gesture never waits on it.
            next = None;
            if !broken {
                reader.adopt();
            }
            thread::sleep(Duration::from_millis(1));
            continue;
        }
        let now = clock.now();
        // A first tick, or the one after a first draw alone, is the next on the grid,
        // kept while the thread sleeps until it.
        let due = match next {
            Some(due) => due,
            None => match on_frame_grid(now, period) {
                Some(first) => {
                    next = Some(first);
                    first
                }
                None => {
                    report(&fail, "frame time overflow: the first tick".to_string());
                    break;
                }
            },
        };
        if now < due {
            // Asleep until the tick is due, rather than waking every millisecond to
            // look (ADR-0117 §8); a long wait wakes on the way, for a stop or a session.
            thread::sleep(until_due(now, due));
            continue;
        }
        let (due, missed) = match catch_up(due, now, period) {
            Ok(caught) => caught,
            Err(err) => {
                report(&fail, err);
                break;
            }
        };
        skipped = skipped.saturating_add(missed);
        meter.skip(missed);
        index = index.saturating_add(missed);
        // The tick being drawn, before `index` steps to the next one. The camera
        // contract is slower than the base rate, so it takes this tick only when
        // the base tick lands on one of its own.
        let tick = index;
        let camera_due = tick.is_multiple_of(camera_every);
        let drawn = frames.schedule(index);
        index = index.saturating_add(1);
        // Encode targets only while compositing on the context: after a fallback a
        // session on the GPU path has none, which fails the pipeline.
        let tick_started = Instant::now();
        if !broken && switch.is_none() && drawn > 0 {
            let on = context.as_deref().filter(|_| on_context);
            match frames.prepare(gpu.as_ref(), on, size) {
                Ok(missed) => encode_held = encode_held.saturating_add(missed),
                Err(err) => {
                    broken = true;
                    reader.stop();
                    report(&fail, err);
                }
            }
        }
        if broken {
            // Repeating the shown frames, below.
        } else if let Some(pending) = &switch {
            // The last frames repeat while the compositor opens; snapshots are still
            // adopted, so a gesture never waits on the fallback. After a loss the new
            // device waits for the engine to quarantine the blamed pack effects, and
            // adopts the snapshot it published before drawing.
            let handled = loss_handled
                .as_ref()
                .is_none_or(|handled| handled.load(Ordering::Acquire));
            let adopted = panic::catch_unwind(AssertUnwindSafe(|| {
                reader.adopt();
            }));
            let done = match adopted {
                Ok(()) if handled => {
                    loss_handled = None;
                    pending.poll(Instant::now())
                }
                Ok(()) => None,
                Err(panic) => Some(Err(format!("panicked: {}", panic_message(&*panic)))),
            };
            if let Some(done) = done {
                let (why, leave_gpu) = (pending.why.clone(), pending.leave_gpu);
                switch = None;
                let switched = done.and_then(|own| {
                    panic::catch_unwind(AssertUnwindSafe(|| {
                        if leave_gpu {
                            captures.leave_gpu();
                        }
                        draw = own;
                    }))
                    .map_err(|panic| format!("panicked: {}", panic_message(&*panic)))
                });
                match switched {
                    Ok(()) => {
                        match &why {
                            SwitchWhy::Failing { cause, errors } => tracing::warn!(
                                error = %cause,
                                errors,
                                "compositing kept failing on the GPU path; fell back to CPU \
                                 capture on the render thread's own device"
                            ),
                            SwitchWhy::Lost { cause } => tracing::warn!(
                                reason = %cause,
                                platform = leave_gpu,
                                "the GPU device was lost; the compositor reopened on a new \
                                 device and the output kept streaming"
                            ),
                        }
                        if leave_gpu {
                            gpu_fallbacks.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Err(fell) => {
                        broken = true;
                        reader.stop();
                        report(&fail, why.failed(&fell));
                    }
                }
            }
        } else if drawn > 0 {
            let started = Instant::now();
            let waits_before = jstream_render::pipeline_waits_on_this_thread();
            // Only this frame's are named below.
            drop(jstream_render::take_pipeline_stalls_on_this_thread());
            let tick = panic::catch_unwind(AssertUnwindSafe(|| {
                reader.adopt();
                let (snapshot, live) = reader.held();
                let scenes = reader.scenes();
                let shot = snapshot.shot();
                // The shot's captures cover every mix's passes, so a display or window
                // only a video mix shows is started too; so do the monitored scenes',
                // and the warm scenes' stay running, so showing one starts nothing.
                let wanted =
                    watched.of(snapshot, scenes, reader.warm(), &frames.mixes, |garbage| {
                        collector.free(garbage);
                    });
                captures.tick(wanted, now);
                // Every mix this tick reads the same audio levels.
                follower.follow(shot.audio(), due);
                // A monitored scene not begun within the tick's period is skipped.
                let deadline = started + budget;
                frames.draw(
                    &mut draw,
                    (
                        shot,
                        scenes,
                        live,
                        (reader.warm_models(), reader.warm_stills()),
                    ),
                    &captures,
                    (due, deadline),
                    &mut meter,
                )
            }));
            if !matches!(tick, Ok(Ok(_))) {
                // A tick that failed part-way leaves its units' time uncounted.
                meter.discard_frame();
            }
            // A pack kind that ran too long on the GPU is quarantined by the engine, on
            // its own thread, as a lost device's are (#349). Its passes draw until the
            // engine publishes the snapshot without it, a tick or two.
            if let Some(slow) = meter.pass_guard().and_then(|guard| guard.take()) {
                let _unsent = loss_sender.send(GpuEvent::Slow(slow));
            }
            match tick {
                Ok(Ok(freed)) => {
                    // The totals it replaces go to the collector (R-RT-003).
                    meter.submitted(jstream_render::submits_on_this_thread());
                    let waits = jstream_render::pipeline_waits_on_this_thread().since(waits_before);
                    let stalls = jstream_render::take_pipeline_stalls_on_this_thread();
                    if waits.made + waits.waited > 0 {
                        // A pipeline no prime made ahead: what the frame stalled on, the
                        // first few by name.
                        let pipelines = stalls
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ");
                        tracing::info!(
                            made = waits.made,
                            waited = waits.waited,
                            wait_ms = waits.time.as_millis() as u64,
                            frame_ms = started.elapsed().as_millis() as u64,
                            pipelines,
                            "a program frame stalled on pipeline compiles"
                        );
                    }
                    meter.end_frame(started.elapsed(), Instant::now(), |old| {
                        collector.free(Garbage::Profile(old));
                    });
                    draw_errors = 0;
                    reader.count_drawn();
                    let read = frames
                        .mixes
                        .iter()
                        .filter(|frame| frame.due && frame.readback)
                        .count();
                    readbacks.fetch_add(read as u64, Ordering::Relaxed);
                    if let Some(freed) = freed {
                        reader.free(freed);
                    }
                }
                Ok(Err(DrawError::Lost(cause))) => {
                    // Nothing the compositor holds comes back, so it is replaced at once,
                    // without waiting for the error count (#349).
                    let at = Instant::now();
                    gpu_losses.fetch_add(1, Ordering::Relaxed);
                    losses.retain(|lost: &Instant| at.duration_since(*lost) < LOSS_WINDOW);
                    losses.push(at);
                    let why = SwitchWhy::Lost {
                        cause: cause.clone(),
                    };
                    let started = if losses.len() >= MAX_DEVICE_LOSSES {
                        Err(format!(
                            "it was lost {} times within {}s, so the engine stopped \
                             opening new devices",
                            losses.len(),
                            LOSS_WINDOW.as_secs()
                        ))
                    } else if on_context && frames.feeds_gpu() {
                        // The encode targets are the lost context's, and a compositor on
                        // a device of its own couldn't write new ones.
                        Err("an encoder takes the context's GPU frames, so the program \
                             can't leave it"
                            .to_owned())
                    } else {
                        let leave_gpu = on_context;
                        let sources = if leave_gpu { gpu_sources.take() } else { None };
                        Switch::start(&open, sources, open_timeout, why.clone(), leave_gpu)
                    };
                    on_context = false;
                    gpu_gate.shut();
                    draw_errors = 0;
                    // The pack effects the lost frames drew are blamed for the loss and
                    // quarantined (#349); a loss with none drawn had another cause. The
                    // engine does that on its own thread: this one takes no lock and
                    // writes no file. A loss it can't take is handled (dropped) here.
                    let (handled, flag) = LossHandled::new();
                    loss_handled = Some(flag);
                    let _unsent = loss_sender.send(GpuEvent::Lost(DeviceLoss {
                        cause,
                        drawn: reader.held().0.shot().pack_kinds(),
                        recovering: started.is_ok(),
                        handled,
                    }));
                    match started {
                        Ok(started) => switch = Some(started),
                        Err(fell) => {
                            broken = true;
                            reader.stop();
                            report(&fail, why.failed(&fell));
                        }
                    }
                }
                Ok(Err(DrawError::Failed(err))) => {
                    draw_errors += 1;
                    if draw_errors == 1 {
                        tracing::warn!(error = %err, "composite failed; repeating the last frame");
                    }
                    // The CPU path has no encode targets for a session that takes the
                    // context's GPU frames, so while one runs there is no fallback: the
                    // errors run on to MAX_DRAW_ERRORS, as without one.
                    if on_context
                        && draw_errors >= fallback_errors
                        && !frames.feeds_gpu()
                        && gpu_gate.leave()
                    {
                        on_context = false;
                        let why = SwitchWhy::Failing {
                            cause: err,
                            errors: draw_errors,
                        };
                        let started = Switch::start(
                            &open,
                            gpu_sources.take(),
                            open_timeout,
                            why.clone(),
                            true,
                        );
                        match started {
                            Ok(started) => {
                                switch = Some(started);
                                draw_errors = 0;
                            }
                            Err(fell) => {
                                broken = true;
                                reader.stop();
                                report(&fail, why.failed(&fell));
                            }
                        }
                    } else if draw_errors > max_errors {
                        broken = true;
                        // No longer adopting snapshots, so it holds no gesture up.
                        reader.stop();
                        report(
                            &fail,
                            format!("compositing failed {draw_errors} times in a row: {err}"),
                        );
                    }
                }
                Err(panic) => {
                    broken = true;
                    reader.stop();
                    report(
                        &fail,
                        format!("the render thread panicked: {}", panic_message(&*panic)),
                    );
                }
            }
        } else {
            // No mix is due on this tick; it still adopts the latest snapshot, so a
            // gesture never waits on a mix with a divisor.
            reader.adopt();
        }
        for frame in &mut frames.mixes {
            let (dropped, local) = frame.take_unread();
            unread = unread.saturating_add(dropped);
            meter.preview_skip(local);
        }
        encode_held = encode_held.saturating_add(std::mem::take(&mut frames.behind));
        drops.publish(
            capture_drops(captures.dropped())
                .saturating_add(render_tick_drops(skipped.saturating_add(unread)))
                .saturating_add(encode_frame_drops(encode_held)),
        );
        gpu_captures.store(captures.gpu_captures(), Ordering::Relaxed);
        for frame in &mut frames.mixes {
            // A first draw pushes nothing, so it leaves no time behind it either: the
            // next frame may carry the same one.
            frame.push_at = if frame.priming {
                None
            } else {
                frame.push_time(due, broken)
            };
        }
        for (((frame, shown), targets), encode) in frames
            .mixes
            .iter()
            .zip(&mut frames.shown)
            .zip(&mut frames.targets)
            .zip(&mut frames.encode)
        {
            // A missed frame is this tick's alone: a broken stage repeats the last one.
            let starved = std::mem::take(&mut encode.starved);
            // A first draw's frame is pushed to no one ([`MixFrame::priming`]).
            if frame.due && !frame.priming {
                push_each(
                    targets,
                    |tap| {
                        if tap.is_cut() {
                            return false;
                        }
                        // A probe's reference: the frame a CPU session is pushed, or
                        // for a GPU one the frame newly read back, at the time it was
                        // drawn for, which the GPU frame of that draw went out with.
                        if let (Some(probe), Some(pts)) = (&tap.probe, frame.push_at)
                            && !shown.is_empty()
                            && !frame.shown_planar
                            && (!tap.gpu || frame.push_fresh)
                        {
                            probe.offer(frame.size, pts, shown);
                        }
                        match (&tap.input, tap.gpu, &encode.shown) {
                            // Every target was held, or a covered draw failed: the
                            // frame is dropped, not repeated.
                            (_, true, _) if starved => true,
                            (TapInput::Session(input), true, Some(target)) => {
                                push_gpu(input, target, due)
                            }
                            (input, false, _) if !shown.is_empty() => match frame.push_at {
                                // An encoder takes every frame read back; a picture stream
                                // only the newest.
                                Some(pts) => {
                                    (!matches!(input, TapInput::Session(_))
                                        || frame.earlier_pushed().all(|(at, pixels, planar)| {
                                            input.push(frame.size, *at, pixels, *planar)
                                        }))
                                        && input.push_shared(
                                            frame.size,
                                            pts,
                                            shown,
                                            frame.shown_planar,
                                        )
                                }
                                None => true,
                            },
                            _ => true,
                        }
                    },
                    |tap| collector.free(tap.input.into_garbage()),
                );
            }
        }
        for frame in &mut frames.mixes {
            frame.recycle_earlier(|garbage| collector.free(garbage));
        }
        // A camera whose output is stopping, or whose thread has ended, goes to the
        // collector.
        let mut at = 0;
        while at < cams.len() {
            let cam = &mut cams[at];
            // A camera takes RGBA: an NV12 frame from before it was attached is skipped.
            let program = frames
                .program_frame(size, cam.owner())
                .filter(|at| !frames.mixes[*at].shown_planar)
                .map(|at| (&frames.shown[at], frames.mixes[at].push_at));
            let stays = match program {
                Some((shown, Some(pts))) if camera_due && !shown.is_empty() => {
                    cam.push(size, pts, shown)
                }
                _ => cam.stay(),
            };
            if stays {
                at += 1;
            } else {
                collector.free(Garbage::Vcam(cams.swap_remove(at)));
            }
        }
        // The next tick on the frame grid, where the live sources' thread plans for it
        // (ADR-0117 §3): a period on from a tick on the grid, and sooner from the first,
        // which is drawn at once wherever it falls.
        let after = due
            .checked_add(MediaTime::new(1, due.timebase()))
            .ok()
            .and_then(|after| on_frame_grid(after, period));
        // Once per mix, so a slow start can be told from a slow frame in the log.
        for frame in frames.mixes.iter().filter(|frame| frame.priming) {
            tracing::info!(
                width = frame.size.width(),
                height = frame.size.height(),
                ms = tick_started.elapsed().as_millis(),
                drawn = frame.primed,
                "a mix's first draw, which is pushed to no one"
            );
        }
        next = match after {
            // After a first draw alone the next tick is the next one on the grid, as
            // the first is, so the sessions' first frame is followed on time.
            Some(_) if frames.only_primed() => None,
            Some(next) => Some(next),
            None => {
                report(&fail, "frame time overflow: the next tick".to_string());
                break;
            }
        };
    }
    // The held frames, the compositor and the streams all use the context's device: they
    // go before the context, as its platform state requires (README › GPU frames).
    captures.release_frames();
    drop(frames);
    drop(draw);
    captures.stop();
    drop(context);
}

/// A fallback from the GPU path mid-run (#451), opening: compositing kept failing on the
/// platform's context, because the captures' GPU frames failed to import or because the
/// context's device went away. A thread of its own takes the context away from the live
/// sources painting on it (which takes the collection lock) and opens the compositor
/// without the context (`open(None)`), so the render thread keeps repeating the last
/// frames meanwhile and can give up at a deadline: an adapter that hangs while opening
/// fails the output instead of freezing it (#577). A panic there comes back as an
/// error. When the deadline has passed the thread is left to finish on its own, and
/// drops what it opened there; none of it uses the context. Starting it spawns that
/// thread, once per program stage.
///
/// Once it is done, the render thread moves the captures to the CPU path
/// ([`RenderCaptures::leave_gpu`], which first lets go of the frames on the context's
/// device) and puts the new compositor in place of the old one, which goes on the render
/// thread: it is owned there and never shared, so it is not the collector's to free
/// (R-RT-003). The context itself stays until the render loop ends, after the captures
/// have stopped, as its platform state requires (README › GPU frames).
///
/// A lost device (#349) starts one too, at once: on the context it leaves the GPU path as
/// above, and on the render thread's own device it opens the compositor on a new one
/// (`open(None)` again, so the hardware adapter or, if that is gone, the software one).
/// The captures are already on the CPU path then, and stay there.
struct Switch {
    done: Receiver<Result<DrawFn, String>>,
    by: Instant,
    timeout: Duration,
    why: SwitchWhy,
    /// Whether the compositor was on the platform's context, so the captures move to the
    /// CPU path once it is done ([`RenderCaptures::leave_gpu`]).
    leave_gpu: bool,
}

/// What set a [`Switch`] off.
#[derive(Clone, Debug)]
enum SwitchWhy {
    /// Compositing on the platform's context kept failing: the last error, and how many
    /// there were in a row.
    Failing { cause: String, errors: u32 },
    /// The compositor's device was lost: why, as wgpu said.
    Lost { cause: String },
}

impl SwitchWhy {
    /// Why the output failed, when the switch did not finish: `fell`.
    fn failed(&self, fell: &str) -> String {
        match self {
            Self::Failing { cause, errors } => format!(
                "compositing failed {errors} times in a row on the GPU path ({cause}), and \
                 falling back failed: {fell}"
            ),
            Self::Lost { cause } => format!(
                "the GPU was lost ({cause}), and the compositor could not reopen on a new \
                 device: {fell}"
            ),
        }
    }
}

impl Switch {
    fn start(
        open: &OpenDraw,
        gpu_sources: Option<GpuSources>,
        timeout: Duration,
        why: SwitchWhy,
        leave_gpu: bool,
    ) -> Result<Self, String> {
        let (sent, done) = mpsc::channel();
        let open = Arc::clone(open);
        let by = Instant::now() + timeout;
        spawn("jstream-gpu-fallback", move || {
            let opened = panic::catch_unwind(AssertUnwindSafe(|| {
                if let Some(sources) = gpu_sources {
                    sources.release();
                }
                open(None)
            }))
            .unwrap_or_else(|panic| Err(format!("panicked: {}", panic_message(&*panic))));
            // Gone once the render thread gave up; what opened then drops here.
            let _ = sent.send(opened);
        })?;
        Ok(Self {
            done,
            by,
            timeout,
            why,
            leave_gpu,
        })
    }

    /// The compositor the fallback opened, or why it failed, once it is done or out of
    /// time. `None` while it is still opening.
    fn poll(&self, now: Instant) -> Option<Result<DrawFn, String>> {
        match self.done.try_recv() {
            Ok(done) => Some(done),
            Err(TryRecvError::Empty) if now < self.by => None,
            Err(TryRecvError::Empty) => Some(Err(format!(
                "the compositor did not open on a device of its own within {}s",
                self.timeout.as_secs()
            ))),
            Err(TryRecvError::Disconnected) => {
                Some(Err("the fallback thread stopped before it was done".into()))
            }
        }
    }
}

/// Whether `frame` is the program at the program stage's `size` on every base tick: what an
/// output with no mix, and every virtual camera, is fed.
/// For a camera with its own video chain, `owner` is its output, whose frame it alone
/// is fed (ADR-0080 §2).
fn is_program(frame: &MixFrame, size: FrameSize, owner: Option<&OutputId>) -> bool {
    frame.mix.is_none()
        && frame.scene.is_none()
        && frame.size == size
        && frame.divisor == 1
        && frame.owner.as_ref() == owner
}

/// One mix's encode targets, for the sessions on the GPU path it feeds.
#[derive(Default)]
struct MixEncode {
    ring: EncodeRing,
    /// The target the last frame was converted into, repeated as `shown` is.
    shown: Option<GpuFrame>,
    /// Whether every target was held on this tick, or a covered tick's draw failed, so
    /// its GPU sessions miss the frame rather than get the last one again.
    starved: bool,
}

/// The encode targets of one feed ([`encode_ring_len`] of them), used in turn.
#[derive(Default)]
struct EncodeRing {
    slots: Vec<GpuFrame>,
    next: usize,
}

impl EncodeRing {
    /// The target to convert the next frame into, allocating the ring on first use:
    /// the next one only the ring holds, besides `shown` (the last frame converted, held
    /// to repeat it). `None` when a queued or encoding frame holds every target: the
    /// caller drops the frame rather than rewrite one (R-RT-004).
    ///
    /// # Errors
    /// No context, which a session on the GPU path cannot be opened without, or the
    /// platform refusing a target. Either is fatal: the session cannot be fed.
    fn next(
        &mut self,
        gpu: &dyn GpuInterop,
        context: Option<&GpuContext>,
        size: FrameSize,
        shown: Option<&GpuFrame>,
    ) -> Result<Option<GpuFrame>, String> {
        // Checked on every call: targets left from before a fallback are the context's,
        // which the compositor on its own device can't write.
        let context = context.ok_or("a GPU encoder session without the platform's GPU context")?;
        if self.slots.is_empty() {
            for _ in 0..encode_ring_len() {
                let target = gpu
                    .encode_target(context, size)
                    .map_err(|err| format!("allocating an encode target: {err}"))?;
                self.slots.push(target);
            }
        }
        let len = self.slots.len();
        for step in 0..len {
            let at = (self.next + step) % len;
            let sync = self.slots[at].sync();
            let shown = shown.is_some_and(|frame| Arc::ptr_eq(frame.sync(), sync));
            if Arc::strong_count(sync) == 1 + usize::from(shown) {
                self.next = (at + 1) % len;
                return Ok(Some(self.slots[at].clone()));
            }
        }
        Ok(None)
    }
}

/// The tick to draw when the clock reads `now` and the next tick was `due`, and how
/// many whole periods before it were missed. Not late by a period: `due`, none missed.
/// The first program tick at or after `at`: the render thread ticks on multiples of
/// `period` on the media clock, so other threads can time their work to its ticks
/// (ADR-0117 §3). `None` on overflow; `at` itself for a period too fine to step.
pub(crate) fn on_frame_grid(at: MediaTime, period: MediaTime) -> Option<MediaTime> {
    let step = period
        .rescale(at.timebase(), Rounding::Nearest)
        .ok()?
        .ticks();
    if step <= 0 {
        return Some(at);
    }
    let ticks = at.ticks();
    let frames = ticks.div_euclid(step) + i64::from(ticks.rem_euclid(step) != 0);
    Some(MediaTime::new(frames.checked_mul(step)?, at.timebase()))
}

fn catch_up(due: MediaTime, now: MediaTime, period: MediaTime) -> Result<(MediaTime, u64), String> {
    let overflow = |err: jstream_media::MediaError| format!("frame time overflow: {err}");
    let late = now.checked_sub(due).map_err(overflow)?.ticks();
    let step = period.ticks();
    if step <= 0 || late < step {
        return Ok((due, 0));
    }
    let missed = late / step;
    let by = missed
        .checked_mul(step)
        .ok_or_else(|| "frame time overflow: skipped ticks".to_string())?;
    let tick = due
        .checked_add(MediaTime::new(by, period.timebase()))
        .map_err(overflow)?;
    Ok((tick, missed.unsigned_abs()))
}

fn render_open_error(err: &RenderError) -> String {
    if err.is_no_adapter() {
        err.to_string()
    } else {
        format!("opening the compositor: {err}")
    }
}

/// Pushes one frame, NV12 (`width * height` Y bytes then the interleaved CbCr plane)
/// when `planar`, else RGBA8. `false` when the session has closed.
///
/// It copies `pixels` for the session: only a frame read back before the newest goes
/// this way (two readbacks that land on one tick), and the mix's shown frame is shared
/// instead ([`push_shared_frame`]). A session takes NV12 ([`encoder_config`]) and
/// converts an RGBA8 frame on its own thread.
fn push_frame(
    input: &VideoInput,
    size: FrameSize,
    pts: MediaTime,
    pixels: &[u8],
    planar: bool,
) -> bool {
    push_shared_frame(input, size, pts, &Arc::new(pixels.to_vec()), planar)
}

/// Pushes the frame `pixels` of `size`, stamped `pts`, as planes over `pixels` itself:
/// NV12 when `planar` (luma, then interleaved chroma), else RGBA8. Nothing is copied;
/// the session holds `pixels` until it has encoded or dropped the frame. `false` when
/// the session has closed.
fn push_shared_frame(
    input: &VideoInput,
    size: FrameSize,
    pts: MediaTime,
    pixels: &Arc<Vec<u8>>,
    planar: bool,
) -> bool {
    let width = size.width() as usize;
    let luma = width * size.height() as usize;
    let plane = |range, stride| Plane::shared(Arc::clone(pixels), range, stride);
    let (info, planes) = if planar {
        let info = VideoFrameInfo {
            size,
            format: PixelFormat::Nv12,
            // As the GPU conversion was bound (`Readbacks::record`).
            color: ColorInfo::default(),
            pts,
        };
        (
            info,
            [
                plane(0..luma.min(pixels.len()), width),
                plane(luma..pixels.len(), width),
            ]
            .into_iter()
            .collect::<Option<Vec<_>>>(),
        )
    } else {
        let info = VideoFrameInfo {
            size,
            format: PixelFormat::Rgba8,
            color: ColorInfo {
                space: ColorSpace::Bt709,
                range: ColorRange::Full,
            },
            pts,
        };
        (
            info,
            plane(0..pixels.len(), width * 4).map(|plane| vec![plane]),
        )
    };
    // A frame shorter than its luma plane has no chroma to point at; `VideoFrame::new`
    // refuses every other wrong size.
    let frame = match planes.map(|planes| VideoFrame::new(info, planes)) {
        Some(Ok(frame)) => frame,
        Some(Err(err)) => {
            tracing::warn!(error = %err, "encoded frame rejected");
            return true;
        }
        None => {
            tracing::warn!("encoded frame rejected: shorter than its luma plane");
            return true;
        }
    };
    match input.push(VideoSurface::Cpu(frame)) {
        Ok(()) | Err(PushError::Full) => true,
        Err(PushError::Closed) => false,
    }
}

/// Pushes the encode target `frame` holds, stamped `pts`. `false` when the session has
/// closed.
fn push_gpu(input: &VideoInput, frame: &GpuFrame, pts: MediaTime) -> bool {
    match input.push(VideoSurface::Gpu(frame.clone().with_pts(pts))) {
        Ok(()) | Err(PushError::Full) => true,
        Err(PushError::Closed) => false,
    }
}

/// Pushes into every session in `targets` with `push`, which says whether the session
/// still takes input. A finished one is taken out and given to `retire`, which hands it
/// to the collector rather than dropping it here: once its session has dropped, this is
/// the last reference to the session's shared state and input channel, and freeing them
/// is not a real-time thread's job (R-RT-003). The order of `targets` does not matter.
fn push_each<T>(targets: &mut Vec<T>, mut push: impl FnMut(&T) -> bool, mut retire: impl FnMut(T)) {
    let mut i = 0;
    while i < targets.len() {
        if push(&targets[i]) {
            i += 1;
        } else {
            retire(targets.swap_remove(i));
        }
    }
}

/// Where the mixer thread's blocks go.
struct MixOut {
    /// The encoder sessions the program hands the thread.
    inputs: Receiver<AudioTap>,
    /// The blocks' format.
    format: AudioFormat,
    /// What the `waveform` and `spectrum` sources draw: the program mix's scope gets
    /// each block.
    scopes: Arc<AudioScopes>,
    /// The bus and source scopes, each fed its bus's or input's block.
    taps: Arc<ScopeTaps>,
    /// The bus monitors' feeds, as the audio sources' thread opens them.
    monitors: Receiver<MonitorRoute>,
}

/// The mixer thread's boundary: a panic is caught and reported as fatal. The encoders
/// then get no more audio, so the outputs cannot keep running.
fn mixer_thread(
    mixing: Mixing,
    clock: Arc<dyn MediaClock>,
    out: &MixOut,
    stop: Arc<AtomicBool>,
    fail: Sender<PipelineEvent>,
    collector: &Collector,
) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        mixer_loop(mixing, clock.as_ref(), out, &stop, &fail, collector);
    }));
    if let Err(panic) = result {
        report(
            &fail,
            format!("the mixer thread panicked: {}", panic_message(&*panic)),
        );
    }
}

/// What the mixer thread owns: the mixer, and the master's true-peak and loudness meters, which
/// it runs on every block.
struct Mixing {
    mixer: Mixer,
    metering: MasterMetering,
    /// Counts each block and how long its mix took.
    meter: Arc<MixerMeter>,
}

/// Mixes on the media clock, meters the master, and pushes each block into the program
/// mix's audio scope and each drawn bus's and source's block into its scope (pushes
/// neither lock nor allocate, and the list of scopes is adopted lock-free), and into every
/// encoder session the program has handed it, letting go of one that has finished: the
/// master bus's block, or for an output tap's session that tap's block, from its origin
/// on. A rejected block or a poll error is fatal: both mean the mixer and the encoder
/// disagree about the format, which no retry fixes.
fn mixer_loop(
    Mixing {
        mut mixer,
        mut metering,
        meter,
    }: Mixing,
    clock: &dyn MediaClock,
    out: &MixOut,
    stop: &AtomicBool,
    fail: &Sender<PipelineEvent>,
    collector: &Collector,
) {
    let MixOut {
        inputs,
        format,
        scopes,
        taps,
        monitors: monitor_feeds,
    } = out;
    let format = *format;
    let scope = scopes.program();
    let mut scope_taps = taps.reader();
    let samples_len = mixer.config().block_frames.saturating_mul(2);
    let mut samples = vec![0.0f32; samples_len];
    // What a silent drawn source's scope gets.
    let silence = vec![0.0f32; samples_len];
    let mut targets: Vec<AudioTap> = Vec::new();
    // Room for every bus's monitor and as many being replaced, so taking one never
    // allocates here.
    let mut monitors: Vec<MonitorRoute> = Vec::with_capacity(2 * jstream_audio::MAX_BUSES);
    'mix: while !stop.load(Ordering::Relaxed) {
        // A block's mix is the poll that makes it and everything done with it after.
        let began = Instant::now();
        match mixer.poll(clock.now(), &mut samples) {
            Ok(Some(block)) => {
                metering.process(&samples);
                scope.push(format.sample_rate(), &samples);
                let (drawn, replaced) = scope_taps.adopt();
                for tap in drawn {
                    let block = match tap.feed {
                        TapFeed::Bus(bus) => mixer.bus_block(bus),
                        TapFeed::Input(input) => mixer.input_block(input),
                        TapFeed::Silence => Some(&silence[..]),
                    };
                    if let Some(block) = block {
                        tap.scope.push(format.sample_rate(), block);
                    }
                }
                if let Some(replaced) = replaced {
                    collector.free(Garbage::Scopes(replaced));
                }
                feed_monitors(&mixer, &block, &mut monitors, monitor_feeds, collector);
                targets.extend(inputs.try_iter());
                let mut rejected = None;
                // The mix itself does not allocate. `AudioInput::push` takes an owned
                // buffer and keeps it, so each block needs its own per session: this
                // clone is forced by that API. `Full` is counted by the session.
                // `Closed` means the session finished; the outputs on it report an
                // early end themselves.
                push_each(
                    &mut targets,
                    |target| {
                        let (pts, block) = match target.tap {
                            None => (block.pts, samples.as_slice()),
                            Some(tap) => match mixer.output_block(tap) {
                                Some(tapped) => {
                                    target.seen.set(true);
                                    tapped
                                }
                                // Not installed yet, or removed once its output stopped.
                                None => return !target.seen.get(),
                            },
                        };
                        if pts < target.from {
                            return true;
                        }
                        match AudioBuffer::new(format, pts, block.to_vec()) {
                            Ok(buffer) => {
                                !matches!(target.input.push(buffer), Err(PushError::Closed))
                            }
                            Err(err) => {
                                rejected = Some(err);
                                true
                            }
                        }
                    },
                    |target| collector.free(Garbage::Audio(target.input)),
                );
                if let Some(err) = rejected {
                    report(fail, format!("mixer block rejected: {err}"));
                    break 'mix;
                }
                meter.mixed(began.elapsed());
            }
            // Asleep until the next block is due on the media clock (ADR-0117 §9), not
            // in 1 ms polls; before the first block, a short wait.
            Ok(None) => thread::sleep(mixer.next_due().map_or(Duration::from_millis(1), |due| {
                until_block(clock.now(), due)
            })),
            Err(err) => {
                report(fail, format!("mixer poll failed: {err}"));
                break;
            }
        }
    }
    collector.free(Garbage::Scopes(scope_taps.into_held()));
    for route in monitors {
        collector.free(Garbage::Monitor(route));
    }
}

/// Lets go of the monitors whose device closed (to the collector), takes the newly
/// opened ones while there is room, and pushes each the block it hears. Never locks,
/// waits or allocates: `monitors` has its room already.
fn feed_monitors(
    mixer: &Mixer,
    block: &jstream_audio::Block,
    monitors: &mut Vec<MonitorRoute>,
    feeds: &Receiver<MonitorRoute>,
    collector: &Collector,
) {
    let mut at = 0;
    while at < monitors.len() {
        if monitors[at].closed.load(Ordering::Acquire) {
            collector.free(Garbage::Monitor(monitors.swap_remove(at)));
        } else {
            at += 1;
        }
    }
    while monitors.len() < monitors.capacity() {
        match feeds.try_recv() {
            Ok(route) => monitors.push(route),
            Err(_) => break,
        }
    }
    for route in monitors.iter_mut() {
        if let Some(heard) = mixer.monitor_block(route.bus, route.tap) {
            route.feed.push(block.frame, heard);
        }
    }
}

/// An output thread's encoder subscriptions, shared with the stop so that, when it
/// stops waiting for a thread blocked in a send, it can drop and count what is queued
/// itself (#385). Each is locked only for a receive, never over a send, so a thread
/// blocked in a send leaves them free.
struct Queues {
    video: Mutex<Subscription>,
    audio: Mutex<Subscription>,
    /// Held by whichever side drops and counts what is queued, until its count is in
    /// `output_drops`; the stop also holds it over its latch. So a count the thread
    /// makes is either wholly in the latch or wholly after it, and then covers only
    /// packets queued after the stop's count. (No packet is counted twice in any case:
    /// each count takes what it counts off the queue.)
    abandon: Mutex<()>,
}

impl Queues {
    /// Drops the packets still queued on both streams, adds how many to `drops`, and
    /// returns that count with the lock still held. A stream already `done` is skipped.
    fn abandon(
        &self,
        video_done: bool,
        audio_done: bool,
        drops: &AtomicU64,
    ) -> (u64, MutexGuard<'_, ()>) {
        let held = lock(&self.abandon);
        let left = discard(&lock(&self.video), video_done)
            .saturating_add(discard(&lock(&self.audio), audio_done));
        drops.fetch_add(left, Ordering::Relaxed);
        (left, held)
    }
}

struct OutputJob {
    /// The output it runs, which a warning about its video encoder names.
    output_id: OutputId,
    sink: Sink,
    queues: Arc<Queues>,
    stats: Arc<PipelineStats>,
    output_drops: Arc<AtomicU64>,
    link_drops: Arc<AtomicU64>,
    /// What it hands the muxer while the link is up.
    sent: Arc<SentCounters>,
    stop: Arc<AtomicBool>,
    drain_by: Arc<OnceLock<Instant>>,
    cut: Arc<AtomicBool>,
    fail: FailLine,
    /// Told once the sink has started, or has failed to and reported why.
    started: Sender<()>,
}

/// Logs a warning naming `output_id` when its video encoder opened as `opened` in
/// hardware and now encodes in `now`'s software: a hardware encoder that refused its
/// first frame under `prefer` and fell back (#443 case 3, #965). The fallback comes
/// before the first packet, so the output thread checks once, on its first one; the
/// platform's own warning gives the refusal.
fn warn_fallback(output_id: &OutputId, opened: &CodecInfo, now: &CodecInfo) {
    if opened.hardware && !now.hardware {
        tracing::warn!(
            output_id = %output_id,
            hardware = %opened.name,
            software = %now.name,
            "the output's hardware video encoder refused its first frame; encoding in software"
        );
    }
}

/// Muxes both encoder streams and publishes or records them. A publish or write
/// error, or an encoder
/// stream that ends before the pipeline was told to stop (the encoder failed, or its
/// session closed), is fatal and goes to the failure channel. A lost link is not an
/// error: the publish target drops and counts tags while it reconnects, and this
/// loop reports each change of its [`LinkState`] on the same channel.
///
/// Once it sees the stop flag, the loop keeps sending what the encoders queued until
/// the stop's deadline (`drain_by`, [`STOP_DRAIN`] after the stop began), and tells the
/// publish target that deadline. When the deadline
/// passes, or a send fails while stopping, it drops the packets still queued, counts
/// them in `output_drops` (unless the stop, done waiting, has counted them already), and
/// finishes the target, which past the deadline closes
/// without its goodbye. A failure while stopping is logged, not reported: the output
/// is already on its way to `stopped`. An output leaving encoder sessions that other
/// outputs still use is `cut` instead of waiting for the streams to end: it sends what
/// is queued for it and finishes as soon as a pass finds nothing more.
fn output_loop(job: OutputJob) {
    let OutputJob {
        output_id,
        mut sink,
        queues,
        stats,
        output_drops,
        link_drops,
        sent,
        stop,
        drain_by,
        cut,
        fail: fail_tx,
        started,
    } = job;
    if let Err(err) = sink.start() {
        fail_tx.report(err);
        let _ = started.send(());
        sink.finish();
        return;
    }
    let _ = started.send(());
    let mut video_done = false;
    let mut audio_done = false;
    // Whether this output has had a video packet, and so checked for a fallback.
    let mut video_seen = false;
    let mut failed: Option<String> = None;
    let mut link = LinkState::Active;
    // Set when the loop first sees `stop`: when the drain gives up.
    let mut drain: Option<Instant> = None;
    let mut abandoned = false;
    // An end after `stop` is our own teardown; any other end is a failure.
    let ended = |kind: &str, end: StreamEnd| -> Option<String> {
        if stop.load(Ordering::Acquire) {
            tracing::info!(%end, "{kind} subscription ended");
            None
        } else {
            Some(format!("the {kind} encoder stream ended: {end}"))
        }
    };
    while failed.is_none() && (!video_done || !audio_done) {
        if drain.is_none() && stop.load(Ordering::Acquire) {
            // `drain_by` is set before `stop`; the fallback is for a stop that did not.
            let deadline = drain_by
                .get()
                .copied()
                .unwrap_or_else(|| Instant::now() + STOP_DRAIN);
            sink.stop_by(deadline);
            drain = Some(deadline);
        }
        if drain.is_some_and(|deadline| Instant::now() >= deadline) {
            abandoned = true;
            break;
        }
        // Read before this pass's receives, so a pass that finds nothing after the cut
        // has drained everything queued before it.
        let leaving = cut.load(Ordering::Acquire);
        let mut got = false;
        if !video_done {
            // Bound first, so the lock is not held over the send.
            let video = lock(&queues.video);
            let received = video.recv_timeout(Duration::from_millis(2));
            if !video_seen && matches!(received, Ok(Some(_))) {
                video_seen = true;
                warn_fallback(&output_id, &video.info().codec, video.codec());
            }
            drop(video);
            match received {
                Ok(Some(packet)) => {
                    got = true;
                    match sink.forward(&packet, &output_drops) {
                        Ok(taken) => count_sent(&sent, &packet, taken, link, true),
                        Err(err) => failed = Some(err),
                    }
                }
                Ok(None) => {}
                Err(end) => {
                    video_done = true;
                    failed = ended("video", end);
                }
            }
        }
        // Checked again between the two sends, so a target that ignores the deadline
        // keeps the thread past it by one send at most, inside `OUTPUT_GRACE`, and
        // what is left is still counted before the stop reads the final drops.
        if drain.is_some_and(|deadline| Instant::now() >= deadline) {
            abandoned = true;
            break;
        }
        if failed.is_none() && !audio_done {
            let received = lock(&queues.audio).recv_timeout(Duration::from_millis(2));
            match received {
                Ok(Some(packet)) => {
                    got = true;
                    match sink.forward(&packet, &output_drops) {
                        Ok(taken) => count_sent(&sent, &packet, taken, link, false),
                        Err(err) => failed = Some(err),
                    }
                }
                Ok(None) => {}
                Err(end) => {
                    audio_done = true;
                    failed = ended("audio", end);
                }
            }
        }
        // One lock at a time.
        let video_stats = lock(&queues.video).stats();
        let audio_stats = lock(&queues.audio).stats();
        *lock(&stats.video_subscriber) = video_stats;
        *lock(&stats.audio_subscriber) = audio_stats;
        if failed.is_none()
            && let Err(err) = sink.poll()
        {
            failed = Some(err);
        }
        if failed.is_none() {
            link = report_link(&sink, link, &fail_tx);
        }
        link_drops.store(sink.dropped(), Ordering::Relaxed);
        if leaving && !got {
            break;
        }
    }
    if let Some(err) = failed {
        if stop.load(Ordering::Acquire) {
            tracing::warn!(error = %err, "publishing failed while stopping");
            abandoned = true;
        } else {
            fail_tx.report(err);
        }
    }
    if abandoned {
        let (left, held) = queues.abandon(video_done, audio_done, &output_drops);
        drop(held);
        tracing::warn!(
            packets = left,
            "stop did not drain the output in time; dropped the packets still queued"
        );
    }
    link_drops.store(sink.dropped(), Ordering::Relaxed);
    sink.finish();
}

/// Counts a packet the muxer `taken` in `sent`, unless the link is not active: the
/// publish target then drops it and counts it with the link's drops, or delivers it on
/// a link that came back but isn't stable yet. A video frame either way is counted as
/// lost for the health, so a flapping server stays `poor` (#994). `link` is the state
/// the previous pass read, so this pass's packets count by the link before it changed,
/// video and audio alike: those of the pass in which the link drops as sent, and the
/// video frame of the pass in which it becomes `active` again as lost, though it
/// reached the server.
fn count_sent(
    sent: &SentCounters,
    packet: &jstream_media::Packet,
    taken: bool,
    link: LinkState,
    video: bool,
) {
    if !taken {
        return;
    }
    if link == LinkState::Active {
        sent.add(packet.data().len(), video);
    } else if video {
        sent.lose_on_link();
    }
}

/// Takes and counts the packets queued on `sub` without sending them. Nothing when
/// the stream has already ended (`done`). An encoder still running can queue a few
/// more while this drains; they are taken and counted too, so the count can include
/// packets queued just after the deadline (#136 review N1).
fn discard(sub: &Subscription, done: bool) -> u64 {
    let mut count: u64 = 0;
    if done {
        return count;
    }
    while let Ok(Some(_)) = sub.try_recv() {
        count = count.saturating_add(1);
    }
    count
}

/// Tells the watcher when the publish link has changed from `last`, and returns
/// the link's state now. Giving up (`Failed`) is not reported here: the next send
/// or poll fails with it, and that error settles the output `failed`.
fn report_link(sink: &Sink, last: LinkState, fail: &FailLine) -> LinkState {
    let now = sink.link_state();
    let event = match (last, now) {
        (LinkState::Active, LinkState::Reconnecting) => PipelineEvent::LinkDown,
        (LinkState::Reconnecting, LinkState::Active) => PipelineEvent::LinkUp,
        _ => return now,
    };
    tracing::info!(link = ?now, "publish link changed");
    fail.send(event);
    now
}

#[cfg(test)]
mod tests {
    use super::{
        DrawFn, EncodeRing, FRAME_DEN, Feed, Frames, GpuGate, GpuSources, LOCAL_YIELD_TICKS,
        MixFrame, OpenDraw, Switch, SwitchWhy, VideoTap, catch_up, check_video_encoder,
        encode_ring_len, encode_targets, lock, only_local, open_video, output_size, push_each,
        stream_info, until_block, video_config, yields,
    };
    use crate::runtime::captures::rgba_from_surface;
    use crate::runtime::render::Garbage;
    use crate::snapshot::{CaptureFrame, CaptureImage, Captures, LiveParams, Shot};
    use jstream_media::{
        Codec, ColorInfo, ColorRange, ColorSpace, FrameSize, MediaTime, PixelFormat, Plane,
        Timebase, VideoFrame, VideoFrameInfo,
    };
    use jstream_platform::GpuContext;
    use jstream_platform::wgpu;
    use jstream_platform::{HardwarePreference, RateControl, VideoSurface};
    use jstream_protocol::{
        EncoderProfile, HardwarePreference as ProfileHardware, OutputId,
        RateControl as ProfileRate, VideoCodec, VideoMixId,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};

    /// Encode targets on a software device: plain textures with a sync that does
    /// nothing, enough for the ring's bookkeeping.
    struct Targets(jstream_render::Compositor);

    #[derive(Debug)]
    struct NoSync;

    impl jstream_platform::FrameSync for NoSync {
        fn stage(&self, _queue: &wgpu::Queue) -> Result<(), jstream_platform::PlatformError> {
            Ok(())
        }
    }

    impl jstream_platform::GpuInterop for Targets {
        fn open_device(
            &self,
        ) -> Result<jstream_platform::GpuContext, jstream_platform::PlatformError> {
            Ok(jstream_platform::GpuContext::new(
                self.0.adapter().clone(),
                self.0.device().clone(),
                self.0.queue().clone(),
                jstream_platform::AdapterId {
                    luid: None,
                    vendor: 0,
                },
                None,
            ))
        }

        fn encode_target(
            &self,
            context: &jstream_platform::GpuContext,
            size: FrameSize,
        ) -> Result<jstream_platform::GpuFrame, jstream_platform::PlatformError> {
            let texture = context.device().create_texture(&wgpu::TextureDescriptor {
                label: Some("jstream-core-test-ring"),
                size: wgpu::Extent3d {
                    width: size.width(),
                    height: size.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let info = VideoFrameInfo {
                size,
                format: PixelFormat::Nv12,
                color: ColorInfo::default(),
                pts: MediaTime::zero(Timebase::MICROS),
            };
            Ok(jstream_platform::GpuFrame::new(
                texture,
                info,
                std::sync::Arc::new(NoSync),
            ))
        }
    }

    /// A GPU session's encode targets allocated ahead, as it opened, become its new
    /// mix's ring: the render thread allocates none on its first tick for it (#1689). A
    /// second session on the same mix finds a ring there, so its targets are freed
    /// through the collector, not on the render thread.
    #[test]
    fn targets_allocated_ahead_become_the_new_mixs_ring() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let compositor =
            match jstream_render::Compositor::open(jstream_render::OpenOptions::headless()) {
                Ok(compositor) => compositor,
                Err(err) => {
                    assert!(
                        std::env::var_os("CI").is_none(),
                        "CI has no wgpu adapter: {err}"
                    );
                    return;
                }
            };
        let gpu = Targets(compositor);
        let context = jstream_platform::GpuInterop::open_device(&gpu).expect("context");
        let size = FrameSize::new(4, 2).expect("size");
        let ahead = encode_targets(&gpu, &context, size);
        assert_eq!(ahead.len(), encode_ring_len());
        // Addresses only: a clone of a target's sync would hold it, so the ring would
        // not hand it out.
        let syncs: Vec<_> = ahead
            .iter()
            .map(|t| std::sync::Arc::as_ptr(t.sync()).cast::<()>())
            .collect();
        let feed = Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: None,
        };
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed,
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let tap = |targets| VideoTap {
            targets,
            ..cpu_tap(session.input())
        };
        let mut frames = no_frames();
        let mut freed = 0;
        frames.add(feed.clone(), tap(ahead), |_| freed += 1);
        assert_eq!(freed, 0);
        // The fake interop allocates nothing: every target comes from those given.
        let refuses = jstream_platform::fake::FakeGpuInterop;
        let first = frames.encode[0]
            .ring
            .next(&refuses, Some(&context), size, None)
            .expect("ring")
            .expect("a target");
        assert!(syncs.contains(&std::sync::Arc::as_ptr(first.sync()).cast::<()>()));

        frames.add(feed, tap(encode_targets(&gpu, &context, size)), |garbage| {
            assert!(matches!(garbage, Garbage::Targets(_)));
            freed += 1;
        });
        assert_eq!(freed, 1, "the mix kept its ring");
        assert_eq!(frames.mixes.len(), 1);
        assert_eq!(
            encode_targets(&refuses, &context, size).len(),
            0,
            "a refusal leaves the render thread to allocate"
        );
    }

    /// The ring never hands out a target a queued or encoding frame still holds: with
    /// every target held it gives none (the tick's frame is dropped), and a target comes
    /// back once its frames are let go of. The last frame shown, which the render thread
    /// holds to repeat, does not count as held.
    #[test]
    fn the_encode_ring_skips_targets_a_frame_still_holds() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let compositor =
            match jstream_render::Compositor::open(jstream_render::OpenOptions::headless()) {
                Ok(compositor) => compositor,
                Err(err) => {
                    assert!(
                        std::env::var_os("CI").is_none(),
                        "CI has no wgpu adapter: {err}"
                    );
                    return;
                }
            };
        let gpu = Targets(compositor);
        let context = jstream_platform::GpuInterop::open_device(&gpu).expect("context");
        let size = FrameSize::new(4, 2).expect("size");
        let mut ring = EncodeRing::default();
        let mut queued = Vec::new();
        for _ in 0..encode_ring_len() {
            let frame = ring
                .next(&gpu, Some(&context), size, None)
                .expect("ring")
                .expect("a free target");
            assert!(
                queued
                    .iter()
                    .all(|q: &jstream_platform::GpuFrame| !std::sync::Arc::ptr_eq(
                        q.sync(),
                        frame.sync()
                    )),
                "a held target was handed out again"
            );
            queued.push(frame);
        }
        // The encoder has fallen behind: every target is queued.
        assert!(
            ring.next(&gpu, Some(&context), size, None)
                .expect("ring")
                .is_none()
        );
        // The shown frame alone does not hold its target.
        let shown = queued.pop().expect("one");
        let again = ring
            .next(&gpu, Some(&context), size, Some(&shown))
            .expect("ring")
            .expect("the shown target is free");
        assert!(std::sync::Arc::ptr_eq(again.sync(), shown.sync()));
        drop(again);
        // A frame the encoder read comes back; the others stay held.
        let read = queued.remove(0);
        let read_at = std::sync::Arc::as_ptr(read.sync()).cast::<()>();
        drop(read);
        let freed = ring
            .next(&gpu, Some(&context), size, Some(&shown))
            .expect("ring")
            .expect("the read target is free");
        assert_eq!(std::sync::Arc::as_ptr(freed.sync()).cast::<()>(), read_at);
        drop(freed);
        assert!(
            ring.next(&gpu, Some(&context), size, Some(&shown))
                .expect("ring")
                .is_some(),
            "the shown target is free again"
        );
    }

    /// Every target is pushed once; exactly the ones that refuse are taken out and
    /// retired (handed to the collector), and the rest stay.
    #[test]
    fn a_finished_target_is_retired_not_dropped() {
        let mut targets = vec![1, 2, 3, 4, 5];
        let mut pushed = Vec::new();
        let mut retired = Vec::new();
        push_each(
            &mut targets,
            |&target| {
                pushed.push(target);
                target % 2 == 1
            },
            |target| retired.push(target),
        );
        pushed.sort_unstable();
        targets.sort_unstable();
        retired.sort_unstable();
        assert_eq!(pushed, [1, 2, 3, 4, 5]);
        assert_eq!(targets, [1, 3, 5]);
        assert_eq!(retired, [2, 4]);
    }

    /// A profile maps onto the encoder config field by field; its keyframe interval in
    /// seconds becomes frames at the program's 30 fps.
    #[test]
    fn a_profile_maps_to_the_encoder_config() {
        let size = &Feed {
            mix: None,
            size: FrameSize::new(64, 36).expect("size"),
            divisor: 1,
            owner: None,
            scene: None,
        };
        let config = video_config(size, &EncoderProfile::DEFAULT, FRAME_DEN).expect("default");
        assert_eq!(config.rate_control, RateControl::Cbr { kbps: 8000 });
        assert_eq!(config.frame_period, Timebase::new(1, 30).expect("30 fps"));
        assert_eq!(config.keyframe_interval, 60);
        let fast = video_config(size, &EncoderProfile::DEFAULT, 60).expect("60 fps");
        assert_eq!(fast.frame_period, Timebase::new(1, 60).expect("60 fps"));
        assert_eq!(fast.keyframe_interval, 120);
        assert_eq!(config.hardware, HardwarePreference::Prefer);

        let mut profile = EncoderProfile::DEFAULT;
        profile.video.rate_control = ProfileRate::Vbr {
            kbps: 12_000,
            max_kbps: 20_000,
        };
        profile.video.keyframe_interval_s = 4;
        profile.video.hardware = ProfileHardware::Require;
        let config = video_config(size, &profile, FRAME_DEN).expect("vbr");
        assert_eq!(
            config.rate_control,
            RateControl::Vbr {
                kbps: 12_000,
                max_kbps: 20_000
            }
        );
        assert_eq!(config.keyframe_interval, 120);
        assert_eq!(config.hardware, HardwarePreference::Require);

        profile.video.hardware = ProfileHardware::Prefer;
        let config = video_config(size, &profile, FRAME_DEN).expect("prefer");
        assert_eq!(config.hardware, HardwarePreference::Prefer);
        profile.video.hardware = ProfileHardware::Avoid;
        let config = video_config(size, &profile, FRAME_DEN).expect("avoid");
        assert_eq!(config.hardware, HardwarePreference::Avoid);
        profile.video.rate_control = ProfileRate::Unknown;
        assert!(video_config(size, &profile, FRAME_DEN).is_err());

        let mut profile = EncoderProfile::DEFAULT;
        for (codec, want) in [
            (VideoCodec::H264, Codec::H264),
            (VideoCodec::Hevc, Codec::Hevc),
            (VideoCodec::Av1, Codec::Av1),
        ] {
            profile.video.codec = codec;
            assert_eq!(
                video_config(size, &profile, FRAME_DEN)
                    .expect("known")
                    .codec,
                want
            );
            assert_eq!(
                stream_info(size, MediaTime::zero(Timebase::MICROS), &profile, FRAME_DEN)
                    .expect("known")
                    .codec,
                want
            );
        }
        profile.video.codec = VideoCodec::Unknown;
        assert!(video_config(size, &profile, FRAME_DEN).is_err());
        assert!(stream_info(size, MediaTime::zero(Timebase::MICROS), &profile, FRAME_DEN).is_err());
    }

    /// #965: an output whose hardware encoder fell back to software at its first frame
    /// is named in one warning with both encoders; an encoder that stayed, or opened in
    /// software, warns of nothing here.
    #[test]
    fn a_first_frame_fallback_warns_naming_the_output() {
        use super::warn_fallback;
        use jstream_platform::{CodecInfo, CodecRole};
        let info = |name: &str, hardware| CodecInfo {
            name: name.into(),
            codec: Codec::H264,
            role: CodecRole::VideoEncoder,
            hardware,
        };
        let (hw, sw) = (info("HW", true), info("SW", false));
        let output = OutputId::new("yt");
        let ((), logged) = crate::tests::warnings(|| {
            warn_fallback(&output, &hw, &sw);
            warn_fallback(&output, &hw, &hw);
            warn_fallback(&output, &sw, &sw);
        });
        assert_eq!(logged.len(), 1, "{logged:?}");
        for part in [
            "output_id=yt ",
            "hardware=HW ",
            "software=SW ",
            "refused its first frame",
        ] {
            assert!(logged[0].contains(part), "{part}: {}", logged[0]);
        }
    }

    /// The platform's encoder list decides which codec and hardware preference an
    /// output can start with, and the refusal names what the machine lacks (F6b).
    #[test]
    fn a_missing_encoder_is_named() {
        use jstream_platform::{
            AudioEncoder, AudioEncoderConfig, CodecInfo, CodecRole, Codecs, PlatformError,
            VideoDecoder, VideoDecoderConfig, VideoEncoder, VideoEncoderConfig, fake::FakeCodecs,
        };
        /// Lists `encoders` (codec, hardware) and opens nothing: its open fails as
        /// unsupported, or, with `missing`, as a missing component with a remedy.
        struct Listed(Result<Vec<(Codec, bool)>, ()>, bool);
        impl Codecs for Listed {
            fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
                let listed = self.0.clone().map_err(|()| PlatformError::Os {
                    call: "listing",
                    code: None,
                    message: "refused".into(),
                })?;
                Ok(listed
                    .into_iter()
                    .map(|(codec, hardware)| CodecInfo {
                        name: "listed".into(),
                        codec,
                        role: CodecRole::VideoEncoder,
                        hardware,
                    })
                    .chain([CodecInfo {
                        name: "a decoder".into(),
                        codec: Codec::Av1,
                        role: CodecRole::VideoDecoder,
                        hardware: true,
                    }])
                    .collect())
            }
            fn video_encoder(
                &self,
                _: &VideoEncoderConfig,
            ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
                Err(if self.1 {
                    PlatformError::MissingComponent {
                        component: "Cisco's OpenH264 (software H.264)",
                        remedy: "download it from Cisco through JStream".into(),
                    }
                } else {
                    PlatformError::Unsupported { what: "x".into() }
                })
            }
            fn audio_encoder(
                &self,
                _: &AudioEncoderConfig,
            ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
                Err(PlatformError::Unsupported { what: "x".into() })
            }
            fn video_decoder(
                &self,
                _: &VideoDecoderConfig,
            ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
                Err(PlatformError::Unsupported { what: "x".into() })
            }
        }
        let feed = Feed {
            mix: None,
            size: FrameSize::new(64, 36).expect("size"),
            divisor: 1,
            owner: None,
            scene: None,
        };
        let config = |codec, hardware| VideoEncoderConfig {
            codec,
            hardware,
            ..video_config(&feed, &EncoderProfile::DEFAULT, FRAME_DEN).expect("default")
        };
        use HardwarePreference::{Avoid, Prefer, Require};
        let mf = Listed(
            Ok(vec![
                (Codec::H264, true),
                (Codec::H264, false),
                (Codec::Hevc, true),
            ]),
            false,
        );
        for hardware in [Prefer, Require, Avoid] {
            assert_eq!(
                check_video_encoder(&mf, &config(Codec::H264, hardware)),
                Ok(())
            );
        }
        assert_eq!(
            check_video_encoder(&mf, &config(Codec::Hevc, Prefer)),
            Ok(())
        );
        assert_eq!(
            check_video_encoder(&mf, &config(Codec::Hevc, Require)),
            Ok(())
        );
        assert_eq!(
            check_video_encoder(&mf, &config(Codec::Hevc, Avoid)),
            Err(
                "this machine has no software HEVC encoder, and the encoder profile avoids \
                 hardware"
                    .into()
            )
        );
        // An AV1 decoder is no AV1 encoder.
        assert_eq!(
            check_video_encoder(&mf, &config(Codec::Av1, Prefer)),
            Err("this machine has no AV1 encoder".into())
        );
        let software = Listed(Ok(vec![(Codec::H264, false)]), false);
        assert_eq!(
            check_video_encoder(&software, &config(Codec::H264, Require)),
            Err(
                "this machine has no hardware H.264 encoder, and the encoder profile \
                 requires one"
                    .into()
            )
        );
        // A platform that can't list its codecs leaves it to the open.
        let unlisted = Listed(Err(()), false);
        assert_eq!(
            check_video_encoder(&unlisted, &config(Codec::Av1, Require)),
            Ok(())
        );
        // The fake platform lists the encoder it opens, so every engine test still starts.
        assert_eq!(
            check_video_encoder(&FakeCodecs, &config(Codec::H264, Prefer)),
            Ok(())
        );
        // `open_video` names what the machine lacks when the open fails...
        let require = {
            let mut profile = EncoderProfile::DEFAULT;
            profile.video.hardware = ProfileHardware::Require;
            profile
        };
        let err = open_video(&software, None, &feed, &require, FRAME_DEN).err();
        assert_eq!(
            err.as_deref(),
            Some(
                "this machine has no hardware H.264 encoder, and the encoder profile requires one"
            )
        );
        // ...but a missing component keeps the platform's remedy (ADR-0060 §6), even
        // when the list has no encoder at all: Linux without a VA-API H.264 driver and
        // without OpenH264 (#807 B1).
        let bare = Listed(Ok(vec![]), true);
        let Err(err) = open_video(&bare, None, &feed, &EncoderProfile::DEFAULT, FRAME_DEN) else {
            panic!("refused");
        };
        assert!(
            err.contains("download it from Cisco through JStream"),
            "{err}"
        );
        // The open fails for a reason the list doesn't explain: its own error stands.
        let Err(err) = open_video(&mf, None, &feed, &EncoderProfile::DEFAULT, FRAME_DEN) else {
            panic!("refused");
        };
        assert!(err.starts_with("opening the video encoder:"), "{err}");
        // And the list never blocks an encoder that opens: here one it doesn't name.
        struct Unlisting;
        impl Codecs for Unlisting {
            fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
                Ok(Vec::new())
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
        assert!(open_video(&Unlisting, None, &feed, &EncoderProfile::DEFAULT, FRAME_DEN).is_ok());
    }

    /// #433: the program renders and encodes at the canvas, rounded down to even sizes
    /// for NV12, whatever the display's size.
    #[test]
    fn the_output_size_follows_the_canvas() {
        let size = |w, h| FrameSize::new(w, h).expect("size");
        assert_eq!(output_size((1280, 720)), Ok(size(1280, 720)));
        assert_eq!(output_size((1281, 721)), Ok(size(1280, 720)));
        assert_eq!(output_size((1, 1)), Ok(size(2, 2)));
    }

    fn frame(
        format: PixelFormat,
        w: u32,
        h: u32,
        color: ColorInfo,
        planes: Vec<Plane>,
    ) -> VideoSurface {
        let info = VideoFrameInfo {
            size: FrameSize::new(w, h).expect("size"),
            format,
            color,
            pts: MediaTime::zero(Timebase::NANOS),
        };
        VideoSurface::Cpu(VideoFrame::new(info, planes).expect("frame"))
    }

    /// An NV12 capture of 2x2 blocks: white, black, red and a mid grey, BT.709 limited
    /// range (what Windows' display capture delivers), rows padded.
    fn nv12_blocks() -> VideoSurface {
        let luma = [235, 235, 16, 16, 63, 63, 126, 126, 0xEE, 0xEE];
        let chroma = [128, 128, 128, 128, 102, 240, 128, 128, 0xEE, 0xEE];
        let mut y = Vec::new();
        y.extend_from_slice(&luma);
        y.extend_from_slice(&luma);
        frame(
            PixelFormat::Nv12,
            8,
            2,
            ColorInfo::default(),
            vec![Plane::new(y, 10), Plane::new(chroma.to_vec(), 10)],
        )
    }

    /// #433: a capture converts at its own size whatever the output's, and NV12 is
    /// converted with its matrix and range.
    #[test]
    fn captures_convert_to_rgba_at_their_own_size() {
        let mut out = Vec::new();
        let size = rgba_from_surface(&nv12_blocks(), &mut out).expect("NV12");
        assert_eq!(size, FrameSize::new(8, 2).expect("size"));
        assert_eq!(out.len(), 8 * 2 * 4);
        let px = |x: usize| &out[x * 4..x * 4 + 4];
        assert_eq!(px(0), [255, 255, 255, 255]);
        assert_eq!(px(2), [0, 0, 0, 255]);
        let red = px(4);
        assert!(red[0] >= 253 && red[1] <= 2 && red[2] <= 2, "red {red:?}");
        assert_eq!(px(6), [128, 128, 128, 255]);
        assert_eq!(&out[32..], &out[..32], "both rows share the chroma");

        // Full range: luma as is.
        let full = ColorInfo {
            space: ColorSpace::Bt709,
            range: ColorRange::Full,
        };
        let grey = frame(
            PixelFormat::Nv12,
            2,
            2,
            full,
            vec![Plane::new(vec![200; 4], 2), Plane::new(vec![128; 2], 2)],
        );
        rgba_from_surface(&grey, &mut out).expect("NV12 full");
        assert_eq!(&out[..4], [200, 200, 200, 255]);

        // BGRA is swizzled, and its alpha read as opaque (#451); another format is
        // refused and leaves `out` alone.
        let bgra = frame(
            PixelFormat::Bgra8,
            1,
            1,
            ColorInfo::default(),
            vec![Plane::new(vec![1, 2, 3, 4], 4)],
        );
        rgba_from_surface(&bgra, &mut out).expect("BGRA");
        assert_eq!(out, [3, 2, 1, 255]);
        let rgba = frame(
            PixelFormat::Rgba8,
            1,
            1,
            ColorInfo::default(),
            vec![Plane::new(vec![1, 2, 3, 4], 4)],
        );
        rgba_from_surface(&rgba, &mut out).expect("RGBA");
        assert_eq!(out, [1, 2, 3, 255]);
        let i420 = VideoSurface::Cpu(
            VideoFrame::zeroed(VideoFrameInfo {
                size: FrameSize::new(2, 2).expect("size"),
                format: PixelFormat::I420,
                color: ColorInfo::default(),
                pts: MediaTime::zero(Timebase::NANOS),
            })
            .expect("frame"),
        );
        assert_eq!(rgba_from_surface(&i420, &mut out), None);
        assert_eq!(out, [1, 2, 3, 255]);
    }

    /// Frames with no mix and no session yet.
    fn no_frames() -> Frames {
        Frames {
            mixes: Vec::new(),
            shown: Vec::new(),
            targets: Vec::new(),
            encode: Vec::new(),
            held: Vec::new(),
            behind: 0,
        }
    }

    /// A tap for a session on the CPU path.
    fn cpu_tap(input: jstream_encode::VideoInput) -> VideoTap {
        VideoTap {
            input: input.into(),
            gpu: false,
            claim: None,
            probe: None,
            local: false,
            targets: Vec::new(),
            cut: None,
        }
    }

    /// A mix's size and divisor set the encoder's frame size and period, and its
    /// keyframe interval counts frames at the mix's rate.
    #[test]
    fn a_mix_sets_the_encoders_size_and_rate() {
        let feed = Feed {
            mix: Some(VideoMixId::new("half")),
            size: FrameSize::new(1280, 720).expect("size"),
            divisor: 2,
            owner: None,
            scene: None,
        };
        let config = video_config(&feed, &EncoderProfile::DEFAULT, FRAME_DEN).expect("default");
        assert_eq!(config.size, feed.size);
        assert_eq!(config.frame_period, Timebase::new(2, 30).expect("timebase"));
        // 2 s at 15 fps.
        assert_eq!(config.keyframe_interval, 30);
        let slow = Feed {
            divisor: 60,
            ..feed.clone()
        };
        let config = video_config(&slow, &EncoderProfile::DEFAULT, FRAME_DEN).expect("slow");
        assert_eq!(config.keyframe_interval, 1, "at least one frame");
        assert_eq!(
            stream_info(&feed, us(0), &EncoderProfile::DEFAULT, FRAME_DEN)
                .expect("h264")
                .frame_rate,
            15.0
        );
        let fast = video_config(&feed, &EncoderProfile::DEFAULT, 60).expect("60 fps");
        assert_eq!(fast.frame_period, Timebase::new(1, 30).expect("half of 60"));
        assert_eq!(fast.keyframe_interval, 60);
        assert_eq!(
            stream_info(&feed, us(0), &EncoderProfile::DEFAULT, 60)
                .expect("h264")
                .frame_rate,
            30.0
        );
    }

    /// A session opened for RGBA8, as a preview's H.264 at an odd size is, skips an NV12 frame: one
    /// shown before it joined a mix read back as NV12. It takes the next RGBA8 frame.
    #[test]
    fn a_session_opened_for_rgba_skips_an_nv12_frame() {
        let size = FrameSize::new(4, 2).expect("size");
        let feed = Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: None,
        };
        let config = super::VideoEncoderConfig {
            input_format: PixelFormat::Rgba8,
            ..video_config(&feed, &EncoderProfile::DEFAULT, FRAME_DEN).expect("config")
        };
        let session = super::VideoSession::open(
            &jstream_platform::fake::FakeCodecs,
            config,
            super::SessionOptions::default(),
        )
        .expect("fake session");
        let tap = super::TapInput::Session(session.input());
        let nv12 = vec![0u8; 4 * 2 * 3 / 2];
        assert!(tap.push(size, us(0), &nv12, true), "skipped, not closed");
        assert_eq!(session.stats().received, 0, "the NV12 frame was skipped");
        let rgba = vec![255u8; 4 * 2 * 4];
        assert!(tap.push(size, us(33_333), &rgba, false));
        assert_eq!(session.stats().received, 1, "the RGBA8 frame was taken");
        session
            .finish()
            .expect("the encoder took every frame it was given");
    }

    /// A picture only preview streams take gives way while the GPU is behind, for at
    /// most [`LOCAL_YIELD_TICKS`] due ticks in a row, and an output's never does: the
    /// stream keeps its frames and the preview's rate falls instead.
    #[test]
    fn a_local_picture_gives_way_while_the_gpu_is_behind() {
        let mut yielded = 0;
        assert!(!yields(false, true, &mut yielded), "an output's picture");
        assert!(!yields(true, false, &mut yielded), "the GPU keeps up");
        for tick in 0..LOCAL_YIELD_TICKS {
            assert!(yields(true, true, &mut yielded), "tick {tick}");
        }
        assert!(
            !yields(true, true, &mut yielded),
            "drawn anyway after the limit"
        );
        assert!(
            yields(true, true, &mut yielded),
            "and the count starts again"
        );
        assert!(!yields(true, false, &mut yielded), "the GPU caught up");
        assert_eq!(yielded, 0);
    }

    /// A monitored scene is local, and so is a picture only preview streams take; an
    /// output's session on it, or a camera holding it, makes it the stream's own.
    #[test]
    fn only_preview_streams_make_a_picture_local() {
        let size = FrameSize::new(64, 36).expect("size");
        let feed = Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: None,
        };
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed,
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let output = || cpu_tap(session.input());
        let preview = || VideoTap {
            local: true,
            ..cpu_tap(session.input())
        };
        assert!(only_local(false, false, &[preview(), preview()]));
        assert!(!only_local(false, false, &[preview(), output()]));
        assert!(!only_local(false, true, &[preview()]), "a camera holds it");
        assert!(!only_local(false, false, &[]), "kept for a camera alone");
        assert!(only_local(true, false, &[]), "a monitored scene");
    }

    /// A smaller picture of the program that only preview streams take is scaled from
    /// the program's frame rather than drawn, and is due only on that frame's ticks; a
    /// monitored scene, an output's picture, another shape or another mix is drawn.
    #[test]
    fn a_preview_smaller_than_the_program_is_scaled_from_it() {
        let size = |w, h| FrameSize::new(w, h).expect("size");
        let feed = |mix: Option<&str>, size, divisor, scene: Option<&str>| Feed {
            mix: mix.map(VideoMixId::new),
            size,
            divisor,
            owner: None,
            scene: scene.map(super::SceneId::new),
        };
        let mut frames = no_frames();
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(None, size(64, 36), 1, None),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let output = || cpu_tap(session.input());
        let preview = || VideoTap {
            local: true,
            ..cpu_tap(session.input())
        };
        // 0: the program at 64x36 at half rate, which an output takes.
        frames.add(feed(None, size(64, 36), 2, None), output(), drop);
        // 1: a preview of it at 32x18, every tick: scaled.
        frames.add(feed(None, size(32, 18), 1, None), preview(), drop);
        // 2: a preview at another shape: drawn.
        frames.add(feed(None, size(32, 32), 1, None), preview(), drop);
        // 3: an output at 32x18 at its own rate: drawn.
        frames.add(feed(None, size(32, 18), 2, None), output(), drop);
        // 4: a monitored scene at 32x18: drawn.
        frames.add(feed(None, size(32, 18), 1, Some("s")), preview(), drop);
        // 5: another mix's preview: no larger picture of it, drawn.
        frames.add(feed(Some("m"), size(32, 18), 1, None), preview(), drop);
        assert_eq!(frames.mixes.len(), 6);
        let of = |frames: &Frames| {
            frames
                .mixes
                .iter()
                .map(|frame| frame.scaled_from)
                .collect::<Vec<_>>()
        };
        frames.schedule(0);
        assert_eq!(of(&frames), [None, Some(0), None, None, None, None]);
        assert!(frames.mixes[0].due && frames.mixes[1].due);
        // Tick 1: the program's frame isn't due, so neither is the preview scaled from
        // it; the pictures drawn at their own size are.
        frames.schedule(1);
        assert!(!frames.mixes[0].due && !frames.mixes[1].due);
        assert!(frames.mixes[2].due && frames.mixes[4].due && frames.mixes[5].due);
        frames.schedule(2);
        assert!(frames.mixes[0].due && frames.mixes[1].due);
        // An output on the preview's picture makes it the stream's own: drawn.
        frames.targets[1].push(output());
        frames.schedule(3);
        assert_eq!(of(&frames)[1], None);
        assert!(frames.mixes[1].due);
    }

    /// Sessions with the same feed share one drawn mix; a mix whose sessions are gone
    /// stops being drawn; the divisor decides on which base ticks a mix is due.
    #[test]
    fn frames_draw_each_feed_once_on_its_ticks() {
        let size = FrameSize::new(64, 36).expect("size");
        let feed = |mix: Option<&str>, divisor| Feed {
            mix: mix.map(VideoMixId::new),
            size,
            divisor,
            owner: None,
            scene: None,
        };
        let mut frames = no_frames();
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(None, 1),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let input = || cpu_tap(session.input());
        frames.add(feed(None, 1), input(), drop);
        frames.add(feed(Some("half"), 2), input(), drop);
        frames.add(feed(None, 1), input(), drop);
        assert_eq!(frames.mixes.len(), 2);
        assert_eq!(frames.targets[0].len(), 2);
        assert_eq!(frames.schedule(0), 2);
        assert_eq!(frames.schedule(1), 1);
        assert!(frames.mixes[0].due && !frames.mixes[1].due);
        // An overrun that skips tick 2 and lands on 3 still draws the half-rate mix,
        // so a steady overrun landing on odd ticks can't starve it (review N5), and
        // the tick after that is too soon for it.
        assert_eq!(frames.schedule(3), 2);
        assert_eq!(frames.schedule(4), 1);
        assert_eq!(frames.schedule(5), 2);
        frames.targets[0].clear();
        let mut freed = 0;
        frames.prune(|_| freed += 1);
        assert_eq!(
            freed, 4,
            "the session list, both buffers and the encode targets"
        );
        assert_eq!(frames.mixes.len(), 1);
        assert_eq!(frames.mixes[0].mix, Some(VideoMixId::new("half")));
        assert_eq!(frames.shown.len(), 1);
    }

    /// A preview's tap whose session moved to another picture (`preview.show`) goes at
    /// the next prune, though its mix isn't due and its session is open; the mix it
    /// leaves with no session stops being drawn, and the tap of the new picture stays.
    #[test]
    fn a_cut_preview_tap_goes_and_its_new_tap_stays() {
        use crate::runtime::render::Garbage;
        use jstream_protocol::SceneId;
        let size = FrameSize::new(64, 36).expect("size");
        let feed = |scene: Option<&str>| Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: scene.map(SceneId::new),
        };
        let mut frames = no_frames();
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(None),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let tap = |cut: &Arc<AtomicBool>| VideoTap {
            local: true,
            cut: Some(Arc::clone(cut)),
            ..cpu_tap(session.input())
        };
        let old = Arc::new(AtomicBool::new(false));
        frames.add(feed(Some("a")), tap(&old), drop);
        let mut freed = 0;
        frames.prune(|_| freed += 1);
        assert_eq!((freed, frames.mixes.len()), (0, 1), "an uncut tap stays");

        old.store(true, Ordering::Release);
        let new = Arc::new(AtomicBool::new(false));
        frames.add(feed(Some("b")), tap(&new), drop);
        let mut inputs = 0;
        frames.prune(|garbage| inputs += usize::from(matches!(garbage, Garbage::Inputs(_))));
        assert!(inputs >= 1, "the cut tap went to the collector");
        assert_eq!(frames.mixes.len(), 1, "the old scene's mix stopped");
        assert_eq!(frames.mixes[0].scene, Some(SceneId::new("b")));
        assert_eq!(frames.targets[0].len(), 1);
        assert!(!frames.targets[0][0].is_cut());
    }

    /// An output with its own video chain gets its own drawn frame even when another
    /// session shows the same mix at the same size and rate (ADR-0080 §3).
    #[test]
    fn an_owned_feed_is_drawn_on_its_own() {
        let shared = Feed {
            mix: None,
            size: FrameSize::new(64, 36).expect("size"),
            divisor: 1,
            owner: None,
            scene: None,
        };
        let owned = Feed {
            owner: Some(OutputId::new("rec")),
            ..shared.clone()
        };
        let mut frames = no_frames();
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &shared,
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        frames.add(shared.clone(), cpu_tap(session.input()), drop);
        frames.add(owned.clone(), cpu_tap(session.input()), drop);
        frames.add(owned, cpu_tap(session.input()), drop);
        frames.add(shared, cpu_tap(session.input()), drop);
        assert_eq!(frames.mixes.len(), 2);
        assert_eq!(frames.mixes[1].owner, Some(OutputId::new("rec")));
        assert_eq!((frames.targets[0].len(), frames.targets[1].len()), (2, 2));
        assert_eq!(frames.schedule(0), 2, "both are drawn");
    }

    /// A session on the GPU path keeps the render thread from falling back off the
    /// context, since the CPU path has no encode targets to feed it; CPU sessions don't.
    #[test]
    fn only_a_gpu_session_rules_out_the_fallback() {
        let feed = || Feed {
            mix: None,
            size: FrameSize::new(2, 1).expect("size"),
            divisor: 1,
            owner: None,
            scene: None,
        };
        let mut frames = no_frames();
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        assert!(!frames.feeds_gpu());
        frames.add(feed(), cpu_tap(session.input()), drop);
        assert!(!frames.feeds_gpu(), "a CPU session can follow a fallback");
        frames.add(
            feed(),
            VideoTap {
                input: session.input().into(),
                gpu: true,
                claim: None,
                probe: None,
                local: false,
                targets: Vec::new(),
                cut: None,
            },
            drop,
        );
        assert!(frames.feeds_gpu());
    }

    /// #733: a session that claimed the context before a fallback keeps the render
    /// thread on it until the thread has its tap, and a session that opens after the
    /// fallback gets no claim, so it opens on the CPU path.
    #[test]
    fn a_claimed_context_holds_off_the_fallback_until_the_tap_arrives() {
        let feed = || Feed {
            mix: None,
            size: FrameSize::new(2, 1).expect("size"),
            divisor: 1,
            owner: None,
            scene: None,
        };
        let gate = Arc::new(GpuGate::default());
        let claim = gate.claim().expect("open before a fallback");
        let other = gate.claim().expect("a second session");
        drop(other);
        assert!(!gate.leave(), "a claimed context isn't left");
        assert!(
            gate.claim().is_some(),
            "the gate stays open after holding off"
        );

        // The tap arrives with its claim: the thread takes it, and from then
        // `feeds_gpu` is what keeps it on the context.
        let mut frames = no_frames();
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        frames.add(
            feed(),
            VideoTap {
                input: session.input().into(),
                gpu: true,
                claim: Some(claim),
                probe: None,
                local: false,
                targets: Vec::new(),
                cut: None,
            },
            drop,
        );
        assert!(frames.feeds_gpu());
        assert!(frames.targets[0].iter().all(|tap| tap.claim.is_none()));
        assert_eq!(gate.claims.load(Ordering::SeqCst), 0);

        assert!(gate.leave(), "no claim left");
        assert!(gate.claim().is_none(), "after the fallback, the CPU path");
        assert_eq!(
            gate.claims.load(Ordering::SeqCst),
            0,
            "a refused claim is let go"
        );
    }

    /// A mix's first draw is not read back and counts as its priming; the tick after
    /// is read back as any other. A first draw that failed is tried again. While
    /// another mix is due too, the tick is not one of first draws alone.
    #[test]
    fn a_mixes_first_draw_is_not_read_back() {
        let size = FrameSize::new(2, 2).expect("size");
        let feed = |divisor| Feed {
            mix: None,
            size,
            divisor,
            owner: None,
            scene: None,
        };
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(1),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let gpu = jstream_platform::fake::FakeGpuInterop;
        let mut frames = no_frames();
        frames.add(feed(1), cpu_tap(session.input()), drop);

        assert_eq!(frames.schedule(0), 1);
        assert_eq!(frames.prepare(&gpu, None, size), Ok(0));
        assert!(frames.mixes[0].priming && !frames.mixes[0].readback);
        frames.settle(false);
        assert!(!frames.only_primed(), "a failed first draw primes nothing");

        assert_eq!(frames.schedule(1), 1);
        assert_eq!(frames.prepare(&gpu, None, size), Ok(0));
        assert!(frames.mixes[0].priming && !frames.mixes[0].readback);
        frames.settle(true);
        assert!(frames.only_primed());

        // A second mix arrives while the first is running.
        frames.add(feed(2), cpu_tap(session.input()), drop);
        assert_eq!(frames.schedule(2), 2);
        assert_eq!(frames.prepare(&gpu, None, size), Ok(0));
        assert!(!frames.mixes[0].priming && frames.mixes[0].readback);
        assert!(frames.mixes[1].priming && !frames.mixes[1].readback);
        frames.settle(true);
        assert!(!frames.only_primed(), "the first mix was owed this tick");

        assert_eq!(frames.schedule(4), 2);
        assert_eq!(frames.prepare(&gpu, None, size), Ok(0));
        assert!(frames.mixes.iter().all(|mix| !mix.priming && mix.readback));
        frames.settle(true);
        assert!(!frames.only_primed());
    }

    /// A running preview was owed nothing on the tick an output's mix was first drawn:
    /// the next tick is drawn at the clock and none counts as skipped (#1689). A running
    /// output was owed it, so its ticks still count.
    #[test]
    fn a_first_draw_beside_a_preview_alone_counts_no_skip() {
        let canvas = FrameSize::new(2, 2).expect("size");
        let stage = FrameSize::new(4, 4).expect("size");
        let feed = |size| Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: None,
        };
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &feed(canvas),
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        let preview = VideoTap {
            local: true,
            ..cpu_tap(session.input())
        };
        let gpu = jstream_platform::fake::FakeGpuInterop;
        let mut frames = no_frames();
        frames.add(feed(canvas), preview, drop);
        assert_eq!(frames.schedule(0), 1);
        assert_eq!(frames.prepare(&gpu, None, stage), Ok(0));
        frames.settle(true);
        assert!(frames.only_primed(), "the preview's own first draw");

        assert_eq!(frames.schedule(1), 1);
        assert_eq!(frames.prepare(&gpu, None, stage), Ok(0));
        frames.settle(true);
        assert!(
            !frames.only_primed(),
            "nothing was drawn for the first time"
        );

        // An output starts.
        frames.add(feed(stage), cpu_tap(session.input()), drop);
        assert_eq!(frames.schedule(2), 2);
        assert_eq!(frames.prepare(&gpu, None, stage), Ok(0));
        assert!(frames.mixes[0].local && !frames.mixes[1].local);
        assert!(frames.mixes[1].priming);
        frames.settle(true);
        assert!(frames.only_primed(), "only the preview was due besides it");

        // A second output starts while the first runs.
        frames.add(
            Feed {
                divisor: 2,
                ..feed(stage)
            },
            cpu_tap(session.input()),
            drop,
        );
        assert_eq!(frames.schedule(3), 3);
        assert_eq!(frames.prepare(&gpu, None, stage), Ok(0));
        frames.settle(true);
        assert!(
            !frames.only_primed(),
            "the running output was owed this tick"
        );
    }

    /// A lost device shuts the gate even while a session holds a claim.
    #[test]
    fn a_lost_device_shuts_the_gate_whatever_the_claims() {
        let gate = Arc::new(GpuGate::default());
        let claim = gate.claim().expect("open");
        gate.shut();
        assert!(gate.claim().is_none());
        drop(claim);
        assert_eq!(gate.claims.load(Ordering::SeqCst), 0);
    }

    /// The CPU stand-in copies the capture into a frame of its size, and scales one of
    /// another size (review B2).
    #[test]
    fn the_cpu_stand_in_copies_or_scales_the_capture() {
        struct One<'a>(CaptureImage<'a>);
        impl Captures for One<'_> {
            fn frame(&self, _: &crate::snapshot::CaptureKey) -> Option<CaptureFrame<'_>> {
                Some(CaptureFrame {
                    version: 1,
                    image: self.0,
                })
            }
        }
        let mut draw = (super::cpu_draw())(None).expect("cpu draw");
        let shot = Shot::default();
        let size = FrameSize::new(2, 1).expect("size");
        let frame = || MixFrame {
            due: true,
            readback: true,
            ..MixFrame::new(None, size, 1, None)
        };
        let same = [200; 8];
        let other = [100; 16];
        for (own, rgba) in [
            (size, &same[..]),
            (FrameSize::new(2, 2).expect("size"), &other[..]),
        ] {
            let captures = One(CaptureImage::Rgba { size: own, rgba });
            let mut frames = [frame()];
            draw(
                &shot,
                &crate::runtime::SceneShots::new(),
                &LiveParams::default(),
                &captures,
                &mut frames,
                MediaTime::zero(Timebase::NANOS),
                &mut crate::profile::DrawMeter::default(),
                (
                    &crate::runtime::WarmModels::new(),
                    &crate::runtime::WarmStills::new(),
                ),
            )
            .expect("draw");
            assert_eq!(frames[0].out, rgba[..8], "from a {own:?} capture");
        }
    }

    /// #1370: once wgpu has said the device is lost, the next draw says so, even one with
    /// nothing on it that would fail on a lost device. Before, such draws went on
    /// "succeeding" and the frames stopped with no loss counted.
    #[test]
    fn a_draw_after_a_reported_loss_says_the_device_is_lost() {
        struct NoCaptures;
        impl Captures for NoCaptures {
            fn frame(&self, _: &crate::snapshot::CaptureKey) -> Option<CaptureFrame<'_>> {
                None
            }
        }
        let lose = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&lose);
        let hook: super::DrawHook = Arc::new(move |compositor: &jstream_render::Compositor| {
            if flag.swap(false, Ordering::SeqCst) {
                compositor.device().destroy();
                let _ = compositor.device().poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(5)),
                });
            }
        });
        // Without an adapter there is nothing to lose; CI's Linux jobs have lavapipe.
        let Ok(mut draw) = (super::gpu_draw_with(hook))(None) else {
            return;
        };
        let mut call = || {
            draw(
                &Shot::default(),
                &crate::runtime::SceneShots::new(),
                &LiveParams::default(),
                &NoCaptures,
                &mut [],
                MediaTime::zero(Timebase::NANOS),
                &mut crate::profile::DrawMeter::default(),
                (
                    &crate::runtime::WarmModels::new(),
                    &crate::runtime::WarmStills::new(),
                ),
            )
        };
        assert!(call().is_ok(), "a usable device draws");
        lose.store(true, Ordering::SeqCst);
        assert!(
            matches!(call(), Err(super::DrawError::Lost(_))),
            "a lost device is reported"
        );
    }

    /// On the GPU, a picture scaled from the program's frame is read back at its own
    /// size from that frame, and misses a tick the program's frame isn't drawn on
    /// rather than drawing the scene itself.
    #[test]
    fn a_scaled_picture_is_read_back_from_the_frame_it_is_scaled_from() {
        struct NoCaptures;
        impl Captures for NoCaptures {
            fn frame(&self, _: &crate::snapshot::CaptureKey) -> Option<CaptureFrame<'_>> {
                None
            }
        }
        // Without an adapter there is nothing to draw on; CI's Linux jobs have lavapipe.
        let Ok(mut draw) = (super::gpu_draw())(None) else {
            return;
        };
        let (big, small) = (
            FrameSize::new(64, 36).expect("size"),
            FrameSize::new(32, 18).expect("size"),
        );
        let mut frames = [
            MixFrame {
                due: true,
                readback: true,
                ..MixFrame::new(None, big, 1, None)
            },
            MixFrame {
                due: true,
                readback: true,
                local: true,
                scaled_from: Some(0),
                ..MixFrame::new(None, small, 1, None)
            },
        ];
        let mut call = |frames: &mut [MixFrame]| {
            draw(
                &Shot::default(),
                &crate::runtime::SceneShots::new(),
                &LiveParams::default(),
                &NoCaptures,
                frames,
                MediaTime::zero(Timebase::NANOS),
                &mut crate::profile::DrawMeter::default(),
                (
                    &crate::runtime::WarmModels::new(),
                    &crate::runtime::WarmStills::new(),
                ),
            )
            .expect("draw");
        };
        // The readback lands a tick or two after the draw.
        for _ in 0..200 {
            call(&mut frames);
            if frames[1].ready.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            frames[1].ready.is_some(),
            "the scaled picture was read back"
        );
        assert_eq!(frames[1].out.len(), 32 * 18 * 4, "at its own size, RGBA8");
        assert!(
            frames[1].out.chunks_exact(4).all(|px| px == [0, 0, 0, 255]),
            "black, as the program with no scene is"
        );
        let unread = frames[1].unread;
        frames[0].due = false;
        frames[1].ready = None;
        call(&mut frames);
        assert_eq!(frames[1].unread, unread + 1, "missed with its source");
        assert!(frames[1].awaiting);
    }

    /// A virtual camera holds the program at the program stage's size: its frame is drawn on
    /// every tick with no session on it, shared with an output that shows no mix, and
    /// dropped once neither needs it.
    #[test]
    fn a_camera_holds_the_program_frame() {
        let size = FrameSize::new(64, 36).expect("size");
        let mut frames = no_frames();
        frames.hold_program(std::iter::once(None), size);
        frames.hold_program(std::iter::once(None), size);
        frames.prune(|_| panic!("held"));
        assert_eq!(frames.program_frame(size, None), Some(0));
        assert_eq!(frames.mixes.len(), 1);
        assert_eq!(frames.schedule(1), 1, "drawn on every tick");

        let program = Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: None,
        };
        let session = open_video(
            &jstream_platform::fake::FakeCodecs,
            None,
            &program,
            &EncoderProfile::DEFAULT,
            FRAME_DEN,
        )
        .expect("fake session");
        frames.add(program, cpu_tap(session.input()), drop);
        assert_eq!(
            frames.mixes.len(),
            1,
            "the session joins the camera's frame"
        );

        frames.targets[0].clear();
        frames.prune(|_| panic!("still held"));
        frames.hold_program(std::iter::empty(), size);
        let mut freed = 0;
        frames.prune(|_| freed += 1);
        assert_eq!((freed, frames.mixes.len()), (4, 0));
    }

    /// A virtual camera with its own video chain holds a program frame of its own,
    /// drawn through its chain, beside the shared one another camera holds; each is
    /// dropped once its camera goes (ADR-0080 §2).
    #[test]
    fn a_camera_with_a_chain_holds_a_frame_of_its_own() {
        let size = FrameSize::new(64, 36).expect("size");
        let cam = OutputId::new("cam");
        let mut frames = no_frames();
        frames.hold_program([None, Some(&cam)].into_iter(), size);
        frames.prune(|_| panic!("held"));
        assert_eq!(frames.mixes.len(), 2);
        assert_eq!(frames.program_frame(size, None), Some(0));
        assert_eq!(frames.program_frame(size, Some(&cam)), Some(1));
        assert_eq!(frames.mixes[1].owner.as_ref(), Some(&cam));

        frames.hold_program(std::iter::once(Some(&cam)), size);
        let mut freed = 0;
        frames.prune(|_| freed += 1);
        assert_eq!(freed, 4, "the shared frame goes");
        assert_eq!(frames.program_frame(size, Some(&cam)), Some(0));
    }

    fn us(ticks: i64) -> MediaTime {
        MediaTime::new(ticks, Timebase::MICROS)
    }

    /// The render thread sleeps until the tick is due, a few milliseconds at most.
    #[test]
    fn the_render_thread_sleeps_until_the_tick() {
        use super::{MAX_TICK_WAIT, until_due};
        assert_eq!(
            until_due(us(1_000), us(3_500)),
            Duration::from_micros(2_500)
        );
        assert_eq!(until_due(us(0), us(33_333)), MAX_TICK_WAIT);
        assert_eq!(until_due(us(10), us(20)), Duration::from_micros(100));
        assert_eq!(until_due(us(20), us(10)), Duration::from_micros(100));
    }

    /// A frame read back goes out with the time it was drawn for, a frame whose readback
    /// is on its way pushes nothing, anything else repeats at the tick, a broken stage
    /// always repeats, and no push goes back in time.
    #[test]
    fn a_frame_read_back_pushes_at_the_time_it_was_drawn_for() {
        let size = FrameSize::new(4, 4).expect("size");
        let mut frame = MixFrame::new(None, size, 1, None);
        frame.due = true;
        // In flight: no push, and no repeat of the frame before.
        frame.awaiting = true;
        assert_eq!(frame.push_time(us(100), false), None);
        // Landed a tick later, with the next one in flight.
        frame.fresh = Some(us(100));
        frame.awaiting = true;
        assert_eq!(frame.push_time(us(133), false), Some(us(100)));
        assert!(
            frame.push_fresh,
            "a probe of a GPU session takes it (ADR-0145)"
        );
        // Nothing drawn this tick (a failed draw, a fallback opening): a repeat.
        assert_eq!(frame.push_time(us(166), false), Some(us(166)));
        assert!(!frame.push_fresh, "a repeat is no GPU frame's reference");
        // The readback recorded before the repeat lands after it, and is dropped.
        frame.fresh = Some(us(133));
        assert_eq!(frame.push_time(us(200), false), None);
        assert_eq!(frame.fresh, None, "taken");
        assert_eq!(frame.unread, 1, "the dropped readback is counted");
        // A broken stage repeats at the tick whatever is on its way.
        frame.fresh = Some(us(200));
        frame.awaiting = true;
        assert_eq!(frame.push_time(us(233), true), Some(us(233)));
        assert!(!frame.awaiting, "cleared");
        // A frame not due pushes nothing.
        frame.due = false;
        assert_eq!(frame.push_time(us(266), false), None);
    }

    /// Two readbacks that land on one tick both go out, the older first, so a readback
    /// whose latency varies loses no frame; one at or before the last frame pushed is
    /// dropped and counted, and so is every earlier one on a tick that pushes no fresh
    /// frame. Their buffers go back to the ring's landing buffer, then to the collector.
    #[test]
    fn readbacks_that_land_on_one_tick_all_go_out() {
        let size = FrameSize::new(4, 4).expect("size");
        let mut frame = MixFrame::new(None, size, 1, None);
        frame.due = true;
        frame.fresh = Some(us(100));
        assert_eq!(frame.push_time(us(100), false), Some(us(100)));
        // The next tick's readback is late, and lands with the one after it.
        frame.awaiting = true;
        assert_eq!(frame.push_time(us(133), false), None);
        frame.earlier.push((us(133), vec![1; 4], true));
        frame.fresh = Some(us(166));
        assert_eq!(frame.push_time(us(166), false), Some(us(166)));
        let pushed: Vec<_> = frame.earlier_pushed().map(|(at, ..)| *at).collect();
        assert_eq!(
            pushed,
            [us(133)],
            "the late frame goes out before the newest"
        );
        assert_eq!(frame.unread, 0, "nothing dropped");
        let mut freed = 0;
        frame.recycle_earlier(|_| freed += 1);
        assert!(frame.earlier.is_empty());
        assert_eq!(frame.landing.len(), 4, "its buffer lands the next frame");
        assert_eq!(freed, 0);
        // One already passed by a repeat is dropped; the one after it goes.
        assert_eq!(frame.push_time(us(200), false), Some(us(200)), "a repeat");
        frame.earlier.push((us(200), vec![2; 4], true));
        frame.earlier.push((us(233), vec![3; 4], true));
        frame.fresh = Some(us(266));
        assert_eq!(frame.push_time(us(266), false), Some(us(266)));
        let pushed: Vec<_> = frame.earlier_pushed().map(|(at, ..)| *at).collect();
        assert_eq!(pushed, [us(233)]);
        assert_eq!(frame.unread, 1, "the one at the repeat's time is counted");
        frame.recycle_earlier(|_| freed += 1);
        assert_eq!(
            freed, 2,
            "the landing buffer was full: both to the collector"
        );
        // A broken stage pushes none of them.
        frame.earlier.push((us(300), vec![4; 4], true));
        frame.fresh = Some(us(333));
        assert_eq!(frame.push_time(us(333), true), Some(us(333)));
        assert_eq!(frame.earlier_pushed().count(), 0);
        assert_eq!(frame.unread, 2);
    }

    /// A mix read back only for a probe of a GPU session drops no frame when its
    /// readback falls behind, so its misses never reach the published drops; a mix
    /// whose readback feeds a session or a camera counts them (R-RT-004, ADR-0145).
    #[test]
    fn a_readback_only_for_a_probe_counts_no_drops() {
        let size = FrameSize::new(4, 4).expect("size");
        let mut frame = MixFrame::new(None, size, 1, None);
        frame.unread = 2;
        assert_eq!(
            frame.take_unread(),
            (2, 0),
            "a fed readback's misses are drops"
        );
        assert_eq!(frame.unread, 0, "reset");
        frame.probe_only = true;
        frame.unread = 3;
        assert_eq!(
            frame.take_unread(),
            (0, 0),
            "only the probe's reference was missed"
        );
        assert_eq!(frame.unread, 0, "reset");
    }

    /// A picture only preview streams take (a monitored scene, or the program at a size
    /// only they take) that is skipped or not read back is no output's drop: it is
    /// counted apart, for `profile.get`, and never reaches `stats.tick`'s drops (#1690).
    #[test]
    fn a_preview_only_pictures_misses_are_no_drops() {
        let size = FrameSize::new(4, 4).expect("size");
        let mut frame = MixFrame::new(None, size, 1, None);
        frame.local = true;
        frame.unread = 5;
        assert_eq!(frame.take_unread(), (0, 5), "skipped, not dropped");
        assert_eq!(frame.unread, 0, "reset");
    }

    /// Less than a period late keeps the tick. A period or more skips to the latest
    /// tick at or before the clock and counts the ones in between.
    #[test]
    fn a_late_tick_catches_up_to_the_clock() {
        let period = us(33_333);
        let (tick, missed) = catch_up(us(33_333), us(66_665), period).expect("on time");
        assert_eq!((tick.ticks(), missed), (33_333, 0));
        let (tick, missed) = catch_up(us(33_333), us(66_666), period).expect("one late");
        assert_eq!((tick.ticks(), missed), (66_666, 1));
        let (tick, missed) = catch_up(us(33_333), us(333_340), period).expect("nine late");
        assert_eq!((tick.ticks(), missed), (333_330, 9));
        assert!(
            catch_up(us(i64::MIN), us(i64::MAX), period).is_err(),
            "overflow"
        );
    }

    /// Polls `switch` until it is done, or panics after `by`.
    fn finish(switch: &Switch, by: Duration) -> Result<DrawFn, String> {
        let deadline = Instant::now() + by;
        loop {
            if let Some(done) = switch.poll(Instant::now()) {
                return done;
            }
            assert!(Instant::now() < deadline, "the switch never finished");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn failing() -> SwitchWhy {
        SwitchWhy::Failing {
            cause: "x".into(),
            errors: 10,
        }
    }

    /// A fallback takes the context from the live sources and opens the compositor
    /// without it on a thread of its own; a panic there, or an open past the deadline,
    /// comes back as an error instead of unwinding or blocking the render thread (#577).
    #[test]
    fn a_switch_off_the_gpu_path_reports_a_panic_or_a_hang() {
        let long = Duration::from_secs(30);
        let opens: OpenDraw = Arc::new(|context: Option<&GpuContext>| {
            assert!(context.is_none(), "opened on the context");
            let draw: DrawFn = Box::new(|_, _, _, _, _, _, _, _| Ok(None));
            Ok(draw)
        });
        let released = Arc::new(AtomicBool::new(false));
        let sources = GpuSources::new(Box::new({
            let released = Arc::clone(&released);
            move || released.store(true, Ordering::SeqCst)
        }));
        let switch = Switch::start(&opens, Some(sources), long, failing(), true).expect("start");
        assert!(finish(&switch, long).is_ok(), "opened");
        assert!(
            released.load(Ordering::SeqCst),
            "the sources lost the context"
        );

        let panics: OpenDraw = Arc::new(|_: Option<&GpuContext>| panic!("adapter lost"));
        let switch = Switch::start(&panics, None, long, failing(), true).expect("start");
        let Err(err) = finish(&switch, long) else {
            panic!("a panicking open succeeded");
        };
        assert!(err.contains("panicked: adapter lost"), "{err}");

        let (release, hold) = mpsc::channel::<()>();
        let hold = Mutex::new(hold);
        let hangs: OpenDraw = Arc::new(move |_: Option<&GpuContext>| {
            let _ = lock(&hold).recv();
            Err("released".into())
        });
        let timeout = Duration::from_millis(50);
        let switch = Switch::start(&hangs, None, timeout, failing(), true).expect("start");
        assert!(switch.poll(Instant::now()).is_none(), "still opening");
        let Err(err) = finish(&switch, long) else {
            panic!("a hung open succeeded");
        };
        assert!(err.contains("did not open"), "{err}");
        drop(release);
    }

    /// `count_sent` counts what the muxer took as sent while the link is active, and a
    /// video frame taken on any other link as lost for the health (#998 N6).
    #[test]
    fn count_sent_splits_sent_from_link_lost() {
        use super::{LinkState, SentCounters, count_sent};
        let at = MediaTime::zero(Timebase::MICROS);
        let packet =
            jstream_media::Packet::new(Codec::H264, true, at, at, vec![0u8; 7]).expect("packet");
        let links = [
            LinkState::Active,
            LinkState::Reconnecting,
            LinkState::Failed,
        ];
        for link in links {
            for taken in [false, true] {
                for video in [false, true] {
                    let sent = SentCounters::default();
                    count_sent(&sent, &packet, taken, link, video);
                    let want = match (taken, link == LinkState::Active, video) {
                        (false, _, _) => (0, 0, 0),
                        (true, true, false) => (7, 0, 0),
                        (true, true, true) => (7, 1, 0),
                        (true, false, false) => (0, 0, 0),
                        (true, false, true) => (0, 0, 1),
                    };
                    assert_eq!(sent.read(), want, "{link:?} taken={taken} video={video}");
                }
            }
        }
    }

    /// The mixer's due time is in its sample rate, the clock's in its own time base:
    /// the wait is how long is left, not the floor a time-base mismatch gave (#1271 B1).
    #[test]
    fn the_mixer_waits_for_its_block_on_a_clock_of_another_time_base() {
        use std::time::Duration;
        // A Windows-like clock in 100 ns units, at 1 s; the block due 2 ms later at 48 kHz.
        let hundred_ns = Timebase::new(1, 10_000_000).expect("time base");
        let now = MediaTime::new(10_000_000, hundred_ns);
        let due = MediaTime::new(48_000 + 96, Timebase::new(1, 48_000).expect("time base"));
        assert_eq!(until_block(now, due), Duration::from_millis(2));
        // Further off than a wait may last: the cap, so a stop is still seen soon.
        let later = MediaTime::new(48_000 * 2, Timebase::new(1, 48_000).expect("time base"));
        assert_eq!(until_block(now, later), super::MAX_TICK_WAIT);
    }

    /// A monitored scene draws from its own snapshot after the mixes, and one the tick
    /// has no time left for is skipped, its readback counted and nothing pushed; one
    /// whose scene isn't planned draws nothing (ADR-0117 §6).
    #[test]
    fn a_monitored_scene_draws_in_time_or_is_skipped_and_counted() {
        use crate::runtime::{RenderSnapshot, SceneShots};
        use jstream_protocol::SceneId;
        let Ok(mut draw) = (super::gpu_draw())(None) else {
            return;
        };
        let size = FrameSize::new(16, 9).expect("size");
        let scene = |id: &str, deadline| MixFrame {
            due: true,
            readback: true,
            deadline: Some(deadline),
            ..MixFrame {
                scene: Some(SceneId::new(id)),
                ..MixFrame::new(None, size, 1, None)
            }
        };
        let mut scenes = SceneShots::new();
        scenes.insert(
            SceneId::new("planned"),
            RenderSnapshot::following(None, Shot::default()),
        );
        let late = Instant::now() - Duration::from_millis(1);
        let later = Instant::now() + Duration::from_secs(60);
        let mut frames = [
            scene("planned", late),
            scene("planned", later),
            scene("gone", later),
        ];
        let at = MediaTime::zero(Timebase::NANOS);
        let mut meter = crate::profile::DrawMeter::default();
        for _ in 0..2_000 {
            draw(
                &Shot::default(),
                &scenes,
                &LiveParams::default(),
                &crate::snapshot::NoCaptures,
                &mut frames,
                at,
                &mut meter,
                (
                    &crate::runtime::WarmModels::new(),
                    &crate::runtime::WarmStills::new(),
                ),
            )
            .expect("drawn");
            if frames[1].ready.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert!(frames[1].ready.is_some(), "the scene in time is read back");
        assert_eq!(frames[1].out.len(), 16 * 9 * 4);
        assert!(frames[0].unread > 0, "the late scene is counted");
        assert!(frames[0].awaiting, "the late scene pushes nothing");
        assert!(frames[0].ready.is_none() && frames[0].out.is_empty());
        assert!(frames[2].ready.is_none() && frames[2].unread == 0);
    }

    /// A picture queue takes at most its depth of pictures, dropping the frame beyond
    /// that without copying it, and refuses once its reader has gone.
    #[test]
    fn a_picture_queue_drops_beyond_its_depth_and_closes_with_its_reader() {
        let (input, output) = super::picture_queue();
        let size = FrameSize::new(2, 1).expect("size");
        let at = |ms| MediaTime::new(ms, Timebase::MILLIS);
        for ms in 0..4 {
            assert!(input.push(size, at(ms), || Arc::new([ms as u8; 8].to_vec())));
        }
        let first = output.recv(Duration::ZERO).expect("first");
        assert_eq!(first.pts, at(0));
        assert_eq!(*first.rgba, [0; 8]);
        assert_eq!(output.recv(Duration::ZERO).expect("second").pts, at(1));
        assert!(
            output.recv(Duration::ZERO).is_err(),
            "the rest were dropped"
        );
        assert!(input.push(size, at(9), || Arc::new([9; 8].to_vec())));
        assert_eq!(output.recv(Duration::ZERO).expect("room again").pts, at(9));
        drop(output);
        assert!(
            !input.push(size, at(10), || Arc::new([10; 8].to_vec())),
            "the reader has gone"
        );
    }

    /// The mix's shown frame goes to a picture stream as the buffer itself, and a full
    /// stream takes no hold on it.
    #[test]
    fn a_shown_frame_is_shared_with_a_picture_stream_not_copied() {
        let (input, output) = super::picture_queue();
        let tap = super::TapInput::Pictures(input);
        let size = FrameSize::new(2, 1).expect("size");
        let shown = Arc::new(vec![7u8; 8]);
        for ms in 0..4 {
            assert!(tap.push_shared(size, us(ms), &shown, false));
        }
        assert_eq!(
            Arc::strong_count(&shown),
            1 + super::PICTURE_DEPTH,
            "only the queued pictures hold it"
        );
        let picture = output.recv(Duration::ZERO).expect("a picture");
        assert!(Arc::ptr_eq(&picture.rgba, &shown), "the same buffer");
        // An NV12 frame is not a picture.
        assert!(tap.push_shared(size, us(9), &shown, true));
        assert_eq!(Arc::strong_count(&shown), 1 + super::PICTURE_DEPTH);
    }

    /// A session's frame is planes over the shown buffer; one too short for its planes
    /// is refused without a panic and the session stays.
    #[test]
    fn a_shown_frame_is_shared_with_a_session_not_copied() {
        let size = FrameSize::new(4, 2).expect("size");
        let feed = Feed {
            mix: None,
            size,
            divisor: 1,
            owner: None,
            scene: None,
        };
        let config = video_config(&feed, &EncoderProfile::DEFAULT, FRAME_DEN).expect("config");
        // Never started: the frames stay in its queue, holding the buffer.
        let session = super::VideoSession::open(
            &jstream_platform::fake::FakeCodecs,
            config,
            super::SessionOptions::default(),
        )
        .expect("fake session");
        let tap = super::TapInput::Session(session.input());
        let short = Arc::new(vec![0u8; 4]);
        assert!(
            tap.push_shared(size, us(0), &short, true),
            "refused, not closed"
        );
        assert_eq!(
            Arc::strong_count(&short),
            1,
            "nothing holds a refused frame"
        );
        assert_eq!(session.stats().received, 0);
        let nv12 = Arc::new(vec![0u8; 4 * 2 * 3 / 2]);
        assert!(tap.push_shared(size, us(33_333), &nv12, true));
        assert_eq!(session.stats().received, 1, "the NV12 frame was taken");
        session
            .finish()
            .expect("the encoder took every frame it was given");
    }

    /// A buffer that was the shown frame is read into again once no reader holds it,
    /// and the mix keeps at most `RETIRED_BUFFERS` that readers still hold.
    #[test]
    fn a_retired_buffer_comes_back_once_no_reader_holds_it() {
        use crate::runtime::render::Garbage;
        let size = FrameSize::new(2, 1).expect("size");
        let mut frame = MixFrame::new(None, size, 1, None);
        let first = Arc::new(vec![1u8; 8]);
        let reader = Arc::clone(&first);
        assert!(
            frame.retire(first).is_empty(),
            "a reader holds it: the next frame gets a new buffer"
        );
        drop(reader);
        let second = Arc::new(vec![2u8; 8]);
        let reader = Arc::clone(&second);
        assert_eq!(frame.retire(second), [1; 8], "the first is free again");
        // Readers that never let go: the oldest buffers go to the collector.
        let held: Vec<_> = (0..super::RETIRED_BUFFERS + 1)
            .map(|at| {
                let buffer = Arc::new(vec![at as u8; 8]);
                assert!(frame.retire(Arc::clone(&buffer)).is_empty());
                buffer
            })
            .collect();
        let mut freed = Vec::new();
        frame.recycle_earlier(|garbage| freed.push(garbage));
        assert_eq!(freed.len(), 2, "the second frame's and the oldest held");
        assert!(matches!(&freed[0], Garbage::Shared(buffer) if Arc::ptr_eq(buffer, &reader)));
        assert!(matches!(&freed[1], Garbage::Shared(buffer) if Arc::ptr_eq(buffer, &held[0])));
    }

    /// ADR-0117 §7: the warm scenes' captures run beside the program's, and the set is
    /// rebuilt only when the published warm captures change.
    #[test]
    fn the_warm_scenes_captures_are_wanted_with_the_programs() {
        use super::Watched;
        use crate::runtime::render::{RenderSnapshot, SceneShots};
        use crate::snapshot::CaptureKey;
        use jstream_protocol::SourceId;
        use jstream_sources::CaptureSpec;
        use std::collections::BTreeSet;

        let program = RenderSnapshot::following(None, Shot::default());
        let scenes = SceneShots::new();
        let none = Arc::new(BTreeSet::new());
        let mut watched = Watched::default();
        let mut freed = 0;
        let wanted = watched
            .of(&program, &scenes, &none, &[], |_| freed += 1)
            .clone();
        assert_eq!(&wanted, program.shot().captures(), "only the program's");

        let webcam = CaptureKey::for_source(
            CaptureSpec::Device(None, Default::default()),
            SourceId::new("cam"),
        );
        let warm = Arc::new(BTreeSet::from([webcam.clone()]));
        let wanted = watched
            .of(&program, &scenes, &warm, &[], |_| freed += 1)
            .clone();
        assert!(wanted.contains(&webcam), "the warm webcam is wanted");
        assert!(wanted.is_superset(program.shot().captures()));
        watched.of(&program, &scenes, &warm, &[], |_| freed += 1);
        assert_eq!(freed, 1, "built once for the same warm captures");

        let wanted = watched
            .of(&program, &scenes, &none, &[], |_| freed += 1)
            .clone();
        assert_eq!(&wanted, program.shot().captures(), "no longer warm");
    }
}
