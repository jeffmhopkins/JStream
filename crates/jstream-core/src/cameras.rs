//! Device cameras: what feeds each `remote_camera` source.
//!
//! A session attaches to a source with `camera.attach` and gets a channel. It then sends
//! the device's pictures (H.264 access units in Annex B form) and sound (16-bit PCM at
//! 48 kHz) as binary frames on that channel, which reach [`Cameras::ingest`] through
//! `Control::send_binary`. One session feeds a source at a time: a later attach takes
//! over, and the earlier session hears `camera.detached`. A session's feeds end when it
//! closes ([`SessionCameras`]'s drop), with `camera.detach`, or when the source is
//! deleted ([`Cameras::forget`]).
//!
//! Each source has one [`Feed`], made the first time anything asks for it and kept
//! while the source exists, so a capture started before a device attaches shows the
//! device's pictures once it does:
//! - **Pictures** go to a `jstream-camera` thread per attached session, through a
//!   bounded queue ([`QUEUE`]). The thread decodes them with the platform's
//!   decoder for received video ([`Codecs::received_video_decoder`]) and puts the newest
//!   picture in the feed's one-slot mailbox. The render thread reads it as a capture
//!   ([`Cameras::capture`], `CaptureSpec::Remote`), so a late reader skips to the newest
//!   picture and the source keeps its last picture once the device stops, as a webcam
//!   does. A queue that is full drops the picture, and every picture after it until a
//!   keyframe, and the engine asks the device for one (`camera.keyframe`). So does a
//!   picture that doesn't decode.
//! - **Sound** goes straight to the source's [`CameraSound`], stamped with the media
//!   clock as it arrives. The engine records it as the source's own audio, so it has a
//!   strip in the Mixer like any source's sound.
//!
//! - **Camera controls**: the device reports what its camera offers
//!   ([`Cameras::report`]), kept while it feeds the source, and follows the source's
//!   `camera_controls` setting: its value as the device attached, then each change
//!   ([`Cameras::sync_controls`], `camera.apply_controls`).
//!
//! Ingesting never takes the collection lock: it runs on the server's connection
//! threads, once per picture and once per 10 ms of sound. The feeds' lock is a leaf,
//! and no event is emitted while it is held.
//!
//! # Device cameras
//!
//! A `remote_camera` source shows a phone's or tablet's camera. `Cameras` (`cameras.rs`,
//! one per engine, on `Shared`) holds a feed for each such source a device has sent to: its
//! newest picture, its sound and which session feeds it.
//!
//! - **Attach.** `camera.attach { source_id, audio_channels }` checks the source is a
//!   `remote_camera` and answers a fresh channel number and the `CameraFormat` its settings
//!   ask for (`jstream_sources::remote_camera_format`); with its `microphone` off, the feed
//!   takes no sound. One session feeds a source at a time: another session's attach takes
//!   it over, and the one it displaced gets `camera.detached` with the reason.
//!   `camera.detach`, the session's end, and the source's deletion (`Cameras::forget`)
//!   detach it.
//! - **Frames.** The session's binary frames (`Control::send_binary`, which the server
//!   calls for each binary WebSocket message) go to `Cameras::ingest`, which refuses any
//!   kind but `camera_video` and `camera_audio`, any picture codec but H.264, and a payload
//!   over `MAX_CAMERA_FRAME_BYTES`, and drops, without an error, a frame on a channel the
//!   session doesn't feed now (one taken over, say). A picture goes to the feed's
//!   `jstream-camera` decoder thread through a queue of 8; before the first keyframe, and
//!   after the queue fills, pictures are dropped until a keyframe, and a full queue emits
//!   `camera.keyframe` so the page sends one.
//! - **Decode.** The thread opens `Codecs::received_video_decoder` on the first keyframe
//!   and decodes each picture to NV12, stamped with the media clock's time when it decoded,
//!   and keeps the newest. A decode error drops the decoder and asks for a keyframe. A
//!   platform with no such decoder (Linux, for now) fails the source's capture with that
//!   problem, which `source.sizes` reports.
//! - **Picture.** The render thread opens the source's `CaptureSpec::Remote` on the capture
//!   path (`runtime/captures.rs`), which reads the feed's newest picture as a capture
//!   stream: nothing until a device first sends, then the last picture, kept when the
//!   device stops.
//! - **Sound.** Each `camera_audio` frame is 10 ms of 48 kHz 16-bit PCM pushed to the
//!   feed's `CameraSound`, stamped on the media clock as it arrives. The engine adds each
//!   `remote_camera` source's sound to the live sources' audio (`State::own_audio`), so it
//!   mixes as the source's own, with a strip in the mixer.
//! - **Camera controls**. `camera.attach`'s answer carries the source's `camera_controls`
//!   setting (`jstream_sources::remote_camera_controls`), which the feed records as given.
//!   The feeding session's `camera.report_controls` (checked: at most 32 controls, each
//!   named once as a setting names one, `min` at most `max`, `step` at least 1) is kept on
//!   the feed and emitted as `camera.controls_changed` when it changed; `camera.controls`
//!   reads it. After every applied batch, undo and redo (`State::changed`),
//!   `Cameras::sync_controls` compares each fed source's setting with what its feed was
//!   last given and returns a `camera.apply_controls` for each that differs, which the
//!   engine emits. A feed that ends, or is taken over, with controls reported emits
//!   `camera.controls_changed` with none.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use jstream_media::{Codec, MediaTime, Packet, PixelFormat, Timebase, VideoFrame};
use jstream_platform::{
    CaptureStats, CaptureStream, Codecs, HardwarePreference, MediaClock, PlatformError,
    VideoDecoder, VideoDecoderConfig, VideoSurface,
};
use jstream_protocol::{
    BinaryFrame, CameraControlInfo, Event, MAX_CAMERA_CONTROL_NAME, MAX_CAMERA_CONTROLS,
    MAX_CAMERA_FRAME_BYTES, PreviewCodec, ProtocolError, SourceId, StreamKind,
};
use jstream_sources::CameraSound;
use serde_json::{Map, Value};

use crate::lock;

/// How many pictures wait for a feed's decoder: about a quarter of a second at 30 fps.
/// More than that means the decoder can't keep up, and newer pictures matter more.
pub(crate) const QUEUE: usize = 8;

/// How the engine sends an event from outside a call: to every subscriber.
pub(crate) type Emit = Arc<dyn Fn(&Event) + Send + Sync>;

/// Every source's feed, and what decodes them.
pub(crate) struct Cameras {
    feeds: Mutex<BTreeMap<SourceId, Arc<Feed>>>,
    /// The platform's codecs, once the host injects its backends. Without them a feed
    /// takes sound but decodes no pictures.
    codecs: Mutex<Option<Arc<dyn Codecs>>>,
    /// The media clock pictures and sound are stamped with.
    clock: Arc<dyn MediaClock>,
    /// Sends `camera.keyframe` and `camera.detached`; set once, as the engine is made.
    emit: OnceLock<Emit>,
    /// Numbers the channels `camera.attach` hands out, from 1, across every session.
    next_channel: AtomicU32,
    /// Why a received picture can't be decoded on this platform, worked out once.
    problem: OnceLock<Option<String>>,
}

impl Cameras {
    /// No feeds yet, stamping with `clock`.
    pub(crate) fn new(clock: Arc<dyn MediaClock>) -> Self {
        Cameras {
            feeds: Mutex::new(BTreeMap::new()),
            codecs: Mutex::new(None),
            clock,
            emit: OnceLock::new(),
            next_channel: AtomicU32::new(1),
            problem: OnceLock::new(),
        }
    }

    /// Where events go. Only the first call counts.
    pub(crate) fn set_emit(&self, emit: Emit) {
        let _ = self.emit.set(emit);
    }

    /// The codecs feeds decode pictures with, from now on.
    pub(crate) fn set_codecs(&self, codecs: Arc<dyn Codecs>) {
        *lock(&self.codecs) = Some(codecs);
    }

    fn emit(&self, event: &Event) {
        if let Some(emit) = self.emit.get() {
            emit(event);
        }
    }

    /// The feed of `source_id`, made now if it has none.
    fn feed(&self, source_id: &SourceId) -> Arc<Feed> {
        Arc::clone(
            lock(&self.feeds)
                .entry(source_id.clone())
                .or_insert_with(|| Arc::new(Feed::new())),
        )
    }

    /// `camera.attach`: makes `session` the one feeding `source_id`, which the caller
    /// has checked is a `remote_camera` source, and returns the channel to send on. A
    /// session already feeding it, this one or another, stops: the other hears
    /// `camera.detached`, and this one's earlier channel is no longer read.
    /// `controls` is the source's `camera_controls` setting, which `camera.attach`'s
    /// answer hands the device: a later change of it is sent ([`Cameras::sync_controls`]).
    pub(crate) fn attach(
        &self,
        session: &SessionCameras,
        source_id: &SourceId,
        audio_channels: u8,
        controls: Map<String, Value>,
    ) -> u32 {
        let channel = self.next_channel.fetch_add(1, Ordering::Relaxed);
        let feed = self.feed(source_id);
        let video = self.start_decoder(source_id, channel, &feed);
        let old = lock(&feed.attached).replace(Attached {
            session: session.id,
            channel,
            audio_channels,
            video,
            waiting_keyframe: true,
            reported: Vec::new(),
            applied: controls,
        });
        lock(&session.channels).insert(channel, source_id.clone());
        if let Some(old) = &old
            && old.session != session.id
        {
            self.emit(&Event::CameraDetached {
                source_id: source_id.clone(),
                channel: old.channel,
                reason: "another device took over this camera".into(),
            });
        }
        // The controls the earlier feed offered go with it; this device reports its own.
        if old.is_some_and(|old| !old.reported.is_empty()) {
            self.emit(&Event::CameraControlsChanged {
                source_id: source_id.clone(),
                controls: Vec::new(),
            });
        }
        tracing::info!(source = %source_id, channel, "a device feeds a camera source");
        channel
    }

    /// Starts the decoder thread for a feed's pictures, unless there are no codecs yet
    /// or the thread won't start (logged); pictures are then dropped.
    fn start_decoder(
        &self,
        source_id: &SourceId,
        channel: u32,
        feed: &Arc<Feed>,
    ) -> Option<SyncSender<Packet>> {
        let codecs = lock(&self.codecs).clone()?;
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let decode = Decode {
            source_id: source_id.clone(),
            channel,
            feed: Arc::downgrade(feed),
            clock: Arc::clone(&self.clock),
            emit: self.emit.get().cloned(),
        };
        match std::thread::Builder::new()
            .name("jstream-camera".into())
            .spawn(move || decode.run(codecs.as_ref(), &rx))
        {
            Ok(_) => Some(tx),
            Err(error) => {
                tracing::warn!(%error, "the camera decoder thread didn't start");
                None
            }
        }
    }

    /// `camera.detach`, and a session's close: ends `session`'s feed of `source_id`, if
    /// it still feeds it. No event: the session knows.
    pub(crate) fn detach(&self, session: &SessionCameras, source_id: &SourceId) {
        lock(&session.channels).retain(|_, id| id != source_id);
        let feed = lock(&self.feeds).get(source_id).cloned();
        let Some(feed) = feed else {
            return;
        };
        let ended = {
            let mut attached = lock(&feed.attached);
            if attached.as_ref().is_some_and(|a| a.session == session.id) {
                tracing::info!(source = %source_id, "a device stopped feeding a camera source");
                attached.take()
            } else {
                None
            }
        };
        if ended.is_some_and(|ended| !ended.reported.is_empty()) {
            self.emit(&Event::CameraControlsChanged {
                source_id: source_id.clone(),
                controls: Vec::new(),
            });
        }
    }

    /// `camera.report_controls`: the controls the device that `session` feeds
    /// `source_id` from offers now. `camera.controls_changed` follows when they changed.
    ///
    /// # Errors
    /// `invalid_argument` on `source_id` when `session` doesn't feed it, and on
    /// `controls` for a list [`check_controls`] refuses.
    pub(crate) fn report(
        &self,
        session: &SessionCameras,
        source_id: &SourceId,
        controls: Vec<CameraControlInfo>,
    ) -> Result<(), ProtocolError> {
        check_controls(&controls).map_err(|e| ProtocolError::invalid_argument("controls", e))?;
        let not_fed = || {
            ProtocolError::invalid_argument("source_id", "this session doesn't feed that camera")
        };
        let feed = lock(&self.feeds)
            .get(source_id)
            .cloned()
            .ok_or_else(not_fed)?;
        let changed = {
            let mut guard = lock(&feed.attached);
            let attached = guard
                .as_mut()
                .filter(|a| a.session == session.id)
                .ok_or_else(not_fed)?;
            (attached.reported != controls).then(|| {
                attached.reported.clone_from(&controls);
                controls
            })
        };
        if let Some(controls) = changed {
            self.emit(&Event::CameraControlsChanged {
                source_id: source_id.clone(),
                controls,
            });
        }
        Ok(())
    }

    /// `camera.controls`: the controls the device feeding `source_id` last reported;
    /// empty while none feeds it.
    pub(crate) fn controls(&self, source_id: &SourceId) -> Vec<CameraControlInfo> {
        let feed = lock(&self.feeds).get(source_id).cloned();
        feed.and_then(|feed| lock(&feed.attached).as_ref().map(|a| a.reported.clone()))
            .unwrap_or_default()
    }

    /// After an edit: a `camera.apply_controls` for each fed source whose
    /// `camera_controls` setting, as `setting` reads it from the collection, isn't what
    /// its device was last sent. The caller sends them. A source `setting` doesn't know
    /// (deleted) is left to [`Cameras::forget`].
    pub(crate) fn sync_controls(
        &self,
        setting: impl Fn(&SourceId) -> Option<Map<String, Value>>,
    ) -> Vec<Event> {
        let feeds: Vec<(SourceId, Arc<Feed>)> = lock(&self.feeds)
            .iter()
            .map(|(id, feed)| (id.clone(), Arc::clone(feed)))
            .collect();
        let mut events = Vec::new();
        for (source_id, feed) in feeds {
            let mut guard = lock(&feed.attached);
            let Some(attached) = guard.as_mut() else {
                continue;
            };
            let Some(controls) = setting(&source_id) else {
                continue;
            };
            if attached.applied != controls {
                attached.applied.clone_from(&controls);
                events.push(Event::CameraApplyControls {
                    source_id,
                    channel: attached.channel,
                    controls,
                });
            }
        }
        events
    }

    /// Drops the feed of a deleted source, and the event that tells the session that fed
    /// it, which the caller sends.
    pub(crate) fn forget(&self, source_id: &SourceId) -> Option<Event> {
        let feed = lock(&self.feeds).remove(source_id)?;
        let attached = lock(&feed.attached).take()?;
        Some(Event::CameraDetached {
            source_id: source_id.clone(),
            channel: attached.channel,
            reason: "the camera source was deleted".into(),
        })
    }

    /// One binary frame from `session`: a picture or a block of sound for the feed its
    /// channel names. A frame on a channel the session doesn't feed any more (another
    /// took over, or it detached) is dropped without an error: it was in flight.
    ///
    /// # Errors
    /// `invalid_argument` for a frame of another stream kind, a picture that isn't
    /// H.264, or a payload over [`MAX_CAMERA_FRAME_BYTES`].
    pub(crate) fn ingest(
        &self,
        session: &SessionCameras,
        frame: &BinaryFrame,
    ) -> Result<(), ProtocolError> {
        let header = &frame.header;
        if !matches!(
            header.kind,
            StreamKind::CameraVideo | StreamKind::CameraAudio
        ) {
            return Err(ProtocolError::invalid_argument(
                "kind",
                "a client sends only camera frames",
            ));
        }
        if frame.payload.len() > MAX_CAMERA_FRAME_BYTES {
            return Err(ProtocolError::invalid_argument(
                "payload",
                "a camera frame is at most 2 MiB",
            ));
        }
        let Some(source_id) = lock(&session.channels).get(&header.channel).cloned() else {
            return Ok(());
        };
        let Some(feed) = lock(&self.feeds).get(&source_id).cloned() else {
            return Ok(());
        };
        let mut guard = lock(&feed.attached);
        let Some(attached) = guard
            .as_mut()
            .filter(|a| a.session == session.id && a.channel == header.channel)
        else {
            return Ok(());
        };
        if header.kind == StreamKind::CameraAudio {
            let channels = attached.audio_channels;
            drop(guard);
            if channels > 0 && !header.end {
                feed.sound
                    .push_s16le(&frame.payload, channels, Some(self.clock.now()));
            }
            return Ok(());
        }
        if header.codec != Some(PreviewCodec::H264) {
            return Err(ProtocolError::invalid_argument(
                "codec",
                "a camera picture is H.264",
            ));
        }
        if frame.payload.is_empty() || (attached.waiting_keyframe && !header.keyframe) {
            return Ok(());
        }
        let pts = MediaTime::new(header.pts_us, Timebase::MICROS);
        let Ok(packet) = Packet::new(
            Codec::H264,
            header.keyframe,
            pts,
            pts,
            Arc::clone(&frame.payload),
        ) else {
            return Ok(());
        };
        let Some(video) = &attached.video else {
            return Ok(());
        };
        let ask = match video.try_send(packet) {
            Ok(()) => {
                attached.waiting_keyframe = false;
                false
            }
            Err(TrySendError::Full(_)) => {
                attached.waiting_keyframe = true;
                feed.count_dropped();
                true
            }
            Err(TrySendError::Disconnected(_)) => {
                attached.video = None;
                false
            }
        };
        let channel = attached.channel;
        drop(guard);
        if ask {
            self.emit(&Event::CameraKeyframe { source_id, channel });
        }
        Ok(())
    }

    /// A capture of `source_id`'s pictures, for the render thread
    /// (`CaptureSpec::Remote`): the newest decoded picture each time one is new.
    ///
    /// # Errors
    /// Why received pictures can't be decoded on this platform: the capture then fails
    /// to start, which the source reports as its error.
    pub(crate) fn capture(&self, source_id: &SourceId) -> Result<Box<dyn CaptureStream>, String> {
        if let Some(problem) = self.problem() {
            return Err(problem);
        }
        Ok(Box::new(RemoteStream {
            feed: self.feed(source_id),
            seen: 0,
        }))
    }

    /// Why received H.264 can't be decoded here, asked of the codecs once: `None` when it
    /// can, and while there are no codecs yet (nothing can be asked then).
    fn problem(&self) -> Option<String> {
        let codecs = lock(&self.codecs).clone()?;
        self.problem
            .get_or_init(|| match codecs.received_video_decoder(&decoder_config()) {
                Ok(_) => None,
                Err(error) => Some(error.to_string()),
            })
            .clone()
    }

    /// `source_id`'s sound, which the engine records as the source's own audio.
    pub(crate) fn sound(&self, source_id: &SourceId) -> Arc<CameraSound> {
        Arc::clone(&self.feed(source_id).sound)
    }
}

/// What a feed's decoder is opened for: H.264 into NV12, which the render thread
/// converts as it converts a webcam's.
fn decoder_config() -> VideoDecoderConfig {
    VideoDecoderConfig {
        codec: Codec::H264,
        output_format: PixelFormat::Nv12,
        hardware: HardwarePreference::Prefer,
    }
}

/// One source's feed.
pub(crate) struct Feed {
    /// The newest decoded picture, numbered so each reader takes it once.
    picture: Mutex<Picture>,
    sound: Arc<CameraSound>,
    /// The session feeding it now, if any.
    attached: Mutex<Option<Attached>>,
    /// Pictures dropped before the decoder: a full queue, or one that didn't decode.
    dropped: AtomicU64,
}

#[derive(Default)]
struct Picture {
    /// How many pictures were decoded; 0 before the first.
    seq: u64,
    frame: Option<VideoFrame>,
}

/// The session feeding a source.
struct Attached {
    session: u64,
    channel: u32,
    audio_channels: u8,
    /// The decoder thread's queue, or `None` when pictures can't be decoded.
    video: Option<SyncSender<Packet>>,
    /// Whether pictures are dropped until a keyframe: at the start, and after one was
    /// dropped (a later picture can't be decoded without it).
    waiting_keyframe: bool,
    /// The controls the device last reported (`camera.report_controls`).
    reported: Vec<CameraControlInfo>,
    /// The `camera_controls` setting the device was last given.
    applied: Map<String, Value>,
}

/// Checks a device's reported controls: at most [`MAX_CAMERA_CONTROLS`], each named as a
/// `camera_controls` setting names one and only once, with `min` at most `max` and a
/// `step` of at least 1.
fn check_controls(controls: &[CameraControlInfo]) -> Result<(), String> {
    if controls.len() > MAX_CAMERA_CONTROLS {
        return Err(format!("lists more than {MAX_CAMERA_CONTROLS} controls"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for control in controls {
        let name = &control.name;
        let named = !name.is_empty()
            && name.len() <= MAX_CAMERA_CONTROL_NAME
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !named {
            return Err(format!(
                "has a control name that isn't 1 to {MAX_CAMERA_CONTROL_NAME} lowercase letters, digits or `_`"
            ));
        }
        if !seen.insert(name.as_str()) {
            return Err(format!("lists control `{name}` twice"));
        }
        if control.min > control.max {
            return Err(format!("gives control `{name}` a `min` over its `max`"));
        }
        if control.step < 1 {
            return Err(format!("gives control `{name}` a `step` under 1"));
        }
    }
    Ok(())
}

impl Feed {
    fn new() -> Self {
        Feed {
            picture: Mutex::new(Picture::default()),
            sound: CameraSound::new(),
            attached: Mutex::new(None),
            dropped: AtomicU64::new(0),
        }
    }

    fn count_dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    fn show(&self, frame: VideoFrame) {
        let mut picture = lock(&self.picture);
        picture.seq += 1;
        picture.frame = Some(frame);
    }
}

/// A feed's decoder thread: decodes what the queue holds, until the session detaches.
struct Decode {
    source_id: SourceId,
    channel: u32,
    feed: Weak<Feed>,
    clock: Arc<dyn MediaClock>,
    emit: Option<Emit>,
}

impl Decode {
    fn run(self, codecs: &dyn Codecs, queue: &Receiver<Packet>) {
        let mut decoder: Option<Box<dyn VideoDecoder>> = None;
        let mut out = Vec::new();
        let mut refused = false;
        self.ask_keyframe();
        while let Ok(packet) = queue.recv() {
            let Some(feed) = self.feed.upgrade() else {
                return;
            };
            if decoder.is_none() {
                if !packet.is_keyframe() {
                    continue;
                }
                match codecs.received_video_decoder(&decoder_config()) {
                    Ok(opened) => decoder = Some(opened),
                    Err(error) => {
                        if !refused {
                            tracing::warn!(source = %self.source_id, %error, "a camera's pictures can't be decoded");
                            refused = true;
                        }
                        continue;
                    }
                }
            }
            let Some(open) = decoder.as_mut() else {
                continue;
            };
            let decoded = open.decode(&packet).and_then(|()| open.poll(&mut out));
            if let Err(error) = decoded {
                tracing::debug!(source = %self.source_id, %error, "a camera picture didn't decode");
                feed.count_dropped();
                decoder = None;
                out.clear();
                self.ask_keyframe();
                continue;
            }
            for surface in out.drain(..) {
                if let VideoSurface::Cpu(mut frame) = surface {
                    frame.set_pts(self.clock.now());
                    feed.show(frame);
                }
            }
        }
    }

    fn ask_keyframe(&self) {
        if let Some(emit) = &self.emit {
            emit(&Event::CameraKeyframe {
                source_id: self.source_id.clone(),
                channel: self.channel,
            });
        }
    }
}

/// The render thread's capture of one feed.
struct RemoteStream {
    feed: Arc<Feed>,
    /// The number of the picture it returned last.
    seen: u64,
}

impl CaptureStream for RemoteStream {
    fn latest(&mut self) -> Result<Option<VideoSurface>, PlatformError> {
        let picture = lock(&self.feed.picture);
        if picture.seq == self.seen {
            return Ok(None);
        }
        self.seen = picture.seq;
        Ok(picture.frame.clone().map(VideoSurface::Cpu))
    }

    fn stats(&self) -> CaptureStats {
        CaptureStats {
            frames_captured: lock(&self.feed.picture).seq,
            frames_skipped: 0,
            frames_undecodable: self.feed.dropped.load(Ordering::Relaxed),
        }
    }
}

/// The camera feeds one session sends, by channel. Dropping it (the session closed)
/// ends them, through [`Cameras::detach`], which the session calls first.
pub(crate) struct SessionCameras {
    id: u64,
    channels: Mutex<BTreeMap<u32, SourceId>>,
}

impl Default for SessionCameras {
    fn default() -> Self {
        Self::new()
    }
}

/// Numbers sessions for their feeds, from 1.
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

impl SessionCameras {
    /// A session that feeds nothing yet.
    pub(crate) fn new() -> Self {
        SessionCameras {
            id: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            channels: Mutex::new(BTreeMap::new()),
        }
    }

    /// The sources this session feeds.
    pub(crate) fn sources(&self) -> Vec<SourceId> {
        lock(&self.channels).values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_platform::fake::{FakeClock, FakeCodecs};
    use jstream_protocol::{BinaryHeader, Rev};
    use std::time::{Duration, Instant};

    /// A hub with the fake codecs, and the events it sent.
    fn hub() -> (Cameras, Arc<Mutex<Vec<Event>>>) {
        let cameras = Cameras::new(Arc::new(FakeClock::new(Timebase::MICROS)));
        cameras.set_codecs(Arc::new(FakeCodecs));
        let events = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&events);
        cameras.set_emit(Arc::new(move |event: &Event| {
            lock(&heard).push(event.clone())
        }));
        (cameras, events)
    }

    fn frame(kind: StreamKind, channel: u32, keyframe: bool, payload: &[u8]) -> BinaryFrame {
        BinaryFrame {
            header: BinaryHeader {
                kind,
                channel,
                codec: (kind == StreamKind::CameraVideo).then_some(PreviewCodec::H264),
                keyframe,
                end: false,
                width: if kind == StreamKind::CameraAudio {
                    1
                } else {
                    64
                },
                height: 36,
                pts_us: 0,
                rev: Rev(0),
            },
            payload: Arc::from(payload),
        }
    }

    /// The capture's next picture, waiting up to a second for the decoder thread.
    fn next_picture(stream: &mut dyn CaptureStream) -> Option<VideoSurface> {
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            if let Some(surface) = stream.latest().expect("a remote capture never fails") {
                return Some(surface);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn a_fed_picture_reaches_the_sources_capture() {
        let (cameras, events) = hub();
        let source = SourceId::new("src_phone");
        let mut capture = cameras
            .capture(&source)
            .expect("the fake codecs decode H.264");
        let session = SessionCameras::new();
        let channel = cameras.attach(&session, &source, 1, Map::new());
        // A picture before the first keyframe can't be decoded, and is dropped.
        cameras
            .ingest(
                &session,
                &frame(StreamKind::CameraVideo, channel, false, &[0, 0, 1, 0x41]),
            )
            .unwrap();
        assert!(next_picture(capture.as_mut()).is_none());
        cameras
            .ingest(
                &session,
                &frame(StreamKind::CameraVideo, channel, true, &[0, 0, 1, 0x65]),
            )
            .unwrap();
        let surface = next_picture(capture.as_mut()).expect("the keyframe is shown");
        assert_eq!(surface.info().format, PixelFormat::Nv12);
        assert!(
            capture.latest().unwrap().is_none(),
            "each picture is read once"
        );
        assert!(
            lock(&events)
                .iter()
                .any(|e| matches!(e, Event::CameraKeyframe { channel: c, .. } if *c == channel)),
            "the device is asked for a keyframe first"
        );
    }

    #[test]
    fn a_later_attach_takes_the_source_over() {
        let (cameras, events) = hub();
        let source = SourceId::new("src_phone");
        let (first, second) = (SessionCameras::new(), SessionCameras::new());
        let old = cameras.attach(&first, &source, 0, Map::new());
        let new = cameras.attach(&second, &source, 0, Map::new());
        assert_ne!(old, new);
        assert!(lock(&events).iter().any(|e| matches!(
            e,
            Event::CameraDetached { channel, .. } if *channel == old
        )));
        // The first session's frames are in flight: dropped, not refused.
        cameras
            .ingest(
                &first,
                &frame(StreamKind::CameraVideo, old, true, &[0, 0, 1, 0x65]),
            )
            .unwrap();
        // Its detach after the takeover leaves the second feeding.
        cameras.detach(&first, &source);
        assert!(
            lock(&cameras.feed(&source).attached)
                .as_ref()
                .is_some_and(|a| a.channel == new)
        );
        cameras.detach(&second, &source);
        assert!(lock(&cameras.feed(&source).attached).is_none());
    }

    #[test]
    fn sound_goes_to_the_sources_own_audio() {
        struct Heard(Arc<Mutex<usize>>);
        impl jstream_platform::AudioInputHandler for Heard {
            fn on_packet(&mut self, packet: &jstream_platform::AudioPacket<'_>) {
                *lock(&self.0) += packet.samples.len();
            }
            fn on_error(&mut self, _: &PlatformError) {}
        }
        let (cameras, _) = hub();
        let source = SourceId::new("src_phone");
        let heard = Arc::new(Mutex::new(0));
        let sound = cameras.sound(&source);
        let _stream =
            jstream_sources::SourceAudio::open(sound.as_ref(), Box::new(Heard(Arc::clone(&heard))));
        let session = SessionCameras::new();
        let channel = cameras.attach(&session, &source, 1, Map::new());
        // 480 mono frames, 10 ms: 960 stereo samples.
        cameras
            .ingest(
                &session,
                &frame(StreamKind::CameraAudio, channel, false, &[0; 960]),
            )
            .unwrap();
        assert_eq!(*lock(&heard), 960);
        // A feed attached without sound drops it.
        let quiet = cameras.attach(&session, &source, 0, Map::new());
        cameras
            .ingest(
                &session,
                &frame(StreamKind::CameraAudio, quiet, false, &[0; 960]),
            )
            .unwrap();
        assert_eq!(*lock(&heard), 960);
    }

    #[test]
    fn frames_the_engine_never_takes_are_refused() {
        let (cameras, _) = hub();
        let session = SessionCameras::new();
        let channel = cameras.attach(&session, &SourceId::new("src_phone"), 0, Map::new());
        let preview = frame(StreamKind::Preview, channel, true, &[1]);
        let refused = cameras.ingest(&session, &preview).unwrap_err();
        assert_eq!(refused.code(), "invalid_argument");
        let mut jpeg = frame(StreamKind::CameraVideo, channel, true, &[1]);
        jpeg.header.codec = Some(PreviewCodec::Jpeg);
        assert!(cameras.ingest(&session, &jpeg).is_err());
        let huge = frame(
            StreamKind::CameraVideo,
            channel,
            true,
            &vec![0; MAX_CAMERA_FRAME_BYTES + 1],
        );
        assert!(cameras.ingest(&session, &huge).is_err());
        // A channel the session never had is no error: nothing feeds it.
        cameras
            .ingest(&session, &frame(StreamKind::CameraVideo, 999, true, &[1]))
            .unwrap();
    }

    #[test]
    fn a_deleted_source_tells_its_device() {
        let (cameras, _) = hub();
        let source = SourceId::new("src_phone");
        assert_eq!(cameras.forget(&source), None);
        let session = SessionCameras::new();
        let channel = cameras.attach(&session, &source, 0, Map::new());
        assert!(matches!(
            cameras.forget(&source),
            Some(Event::CameraDetached { channel: c, .. }) if c == channel
        ));
    }

    #[test]
    fn a_platform_that_cant_decode_fails_the_capture() {
        struct NoReceived;
        impl Codecs for NoReceived {
            fn list(&self) -> Result<Vec<jstream_platform::CodecInfo>, PlatformError> {
                Ok(Vec::new())
            }
            fn video_encoder(
                &self,
                _: &jstream_platform::VideoEncoderConfig,
            ) -> Result<Box<dyn jstream_platform::VideoEncoder>, PlatformError> {
                Err(PlatformError::Unsupported { what: "x".into() })
            }
            fn audio_encoder(
                &self,
                _: &jstream_platform::AudioEncoderConfig,
            ) -> Result<Box<dyn jstream_platform::AudioEncoder>, PlatformError> {
                Err(PlatformError::Unsupported { what: "x".into() })
            }
            fn video_decoder(
                &self,
                _: &VideoDecoderConfig,
            ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
                Err(PlatformError::Unsupported {
                    what: "received H.264 here".into(),
                })
            }
        }
        let cameras = Cameras::new(Arc::new(FakeClock::new(Timebase::MICROS)));
        cameras.set_codecs(Arc::new(NoReceived));
        let refused = cameras.capture(&SourceId::new("src_phone")).err().unwrap();
        assert!(refused.contains("received H.264 here"), "{refused}");
    }
}
