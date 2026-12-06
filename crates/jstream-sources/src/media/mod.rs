//! The `media` source: a local video file, demuxed and decoded by the platform
//! (OS media APIs: the Media Foundation Source Reader on Windows), played on
//! the media clock.
//!
//! A decode thread reads frames and audio ahead ([`player`]); the source maps its clock
//! time onto the file's timeline, by `speed` and from where it last started, and shows
//! the latest frame the timeline has reached. Its audio goes to the engine's mixer
//! ([`audio`]), on the same timeline. A file with no video shows nothing and plays its
//! audio.
//!
//! `create` opens the file through the asset roots and decodes its first frame, so a
//! file the platform can't play, one with neither video nor audio, or no media backend
//! (`SourceError::NoBackend`) fails there. The decode thread reads up to 8 frames
//! ahead, fewer when they and the frames held elsewhere would pass `max_decoded_bytes`;
//! every frame must have the first one's size, within `max_side`. `speed` runs from
//! 0.25 to 4, and a speed change keeps the position. With `loop` the file plays again
//! after its end, a play lasting as long as its longest stream, so the next play
//! follows straight on even when a stream starts late in the file; without it the last
//! frame stays. With `restart_on_show` the file starts again each time the program
//! shows it; cued on a warm scene, it goes to its start and holds there until shown.
//! When the frame shown falls more than a second behind the timeline, the source seeks
//! rather than decoding every frame between. A decode error, a frame of another size or
//! an audio block of another format stops the source, and `failure` says why. Every
//! setting but `file` is live.

mod audio;
mod player;

pub use audio::MediaAudio;

use crate::color::rgba_frame;
use crate::describe::{asset, kind, param};
use crate::source::{self, changed_non_live, setting};
use crate::{Context, Limits, Painter, Source, SourceError, SourceKind};
use jstream_media::{FrameSize, MediaTime, PixelFormat, Timebase, VideoFrame};
use jstream_platform::{HardwarePreference, MediaDecoder, MediaDecoderConfig, PlatformError};
use jstream_protocol::{KindDescriptor, ParamDescriptor, ParamType, Settings};
use player::{Player, Start, Timing, micros};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The slowest and fastest `speed`.
const MIN_SPEED: f64 = 0.25;
const MAX_SPEED: f64 = 4.0;
/// Frames the decode thread keeps ahead at most, when the memory limit allows.
const QUEUE: usize = 8;
/// How far the frame shown may fall behind the timeline before the source seeks
/// instead of waiting for the decoder: after the source was hidden for a while, or a
/// decoder that can't keep up. In microseconds.
const CATCH_UP_US: i64 = 1_000_000;
/// How soon to look again when the decoder hasn't caught up with the timeline.
const RETRY_US: i64 = 10_000;

/// The `media` kind.
pub(crate) struct MediaKind(KindDescriptor);

impl MediaKind {
    pub(crate) fn new() -> Self {
        let live = |p: ParamDescriptor| ParamDescriptor { live: true, ..p };
        Self(KindDescriptor {
            params: vec![
                ParamDescriptor {
                    description: Some(
                        "A video or audio file the platform can play. Its sound plays while the \
                         program shows it, at speed 1."
                            .into(),
                    ),
                    ..param(
                        "file",
                        "Media file",
                        asset(&[
                            "mp4", "mkv", "mov", "webm", "mp3", "m4a", "wav", "flac", "ogg",
                        ]),
                        Value::Null,
                    )
                },
                live(param("loop", "Loop", ParamType::Bool, json!(true))),
                live(ParamDescriptor {
                    description: Some("1 is normal speed.".into()),
                    ..param(
                        "speed",
                        "Speed",
                        ParamType::Float {
                            min: Some(MIN_SPEED),
                            max: Some(MAX_SPEED),
                            step: Some(0.05),
                            unit: None,
                        },
                        json!(1.0),
                    )
                }),
                live(ParamDescriptor {
                    description: Some(
                        "Plays from the start each time the program shows it again.".into(),
                    ),
                    ..param(
                        "restart_on_show",
                        "Restart when shown",
                        ParamType::Bool,
                        json!(true),
                    )
                }),
            ],
            ..kind("media", "Media file", true, true)
        })
    }
}

impl SourceKind for MediaKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.0
    }

    /// Opens the file and decodes its first frame, so this blocks on I/O and decoding,
    /// then starts the decode thread.
    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
        let play = Play::from(settings)?;
        let timing = Timing {
            clock: 0,
            timeline: 0,
            speed: play.speed,
        };
        let (current, player, audio, length) = match source::asset(settings, "file")? {
            Some((root, path)) => {
                let media = ctx.media.as_ref().ok_or(SourceError::NoBackend {
                    backend: "media file",
                })?;
                let (hold, host) = ctx.assets.open(root, &path)?;
                let config = MediaDecoderConfig {
                    video_format: PixelFormat::Rgba8,
                    hardware: HardwarePreference::Prefer,
                    audio: true,
                };
                let decoder = media
                    .open(&host, &config)
                    .map_err(|e| platform_error(&path, e))?;
                // The decoder has the file open now.
                drop(hold);
                let sound = decoder.info().audio.map(|a| a.format);
                let length = decoder
                    .info()
                    .duration
                    .and_then(micros)
                    .filter(|us| *us > 0);
                let (current, first, decoder) = match first_frame(decoder, &path, &ctx.limits)? {
                    (Some((frame, at)), decoder) => {
                        let size = frame.info().size;
                        (Arc::new(frame), Some((at, size)), decoder)
                    }
                    // Audio only: nothing to see.
                    (None, decoder) => (blank()?, None, decoder),
                };
                let capacity = match first {
                    Some((_, size)) => queue_capacity(size, &path, &ctx.limits)?,
                    None => 0,
                };
                let player = Player::start(Start {
                    decoder,
                    first,
                    capacity,
                    looping: play.looping,
                    timing,
                })
                .map_err(|e| SourceError::Decode {
                    path: path.clone(),
                    format: FORMAT,
                    reason: format!("the decode thread could not start: {e}"),
                })?;
                let audio = sound.map(|format| {
                    MediaAudio::new(Arc::clone(player.shared()), format, first.is_some())
                });
                (current, Some((player, first.is_some())), audio, length)
            }
            // No file: one transparent pixel, as the image kind shows.
            None => (blank()?, None, None, None),
        };
        let (player, video) = match player {
            Some((player, video)) => (Some(player), video),
            None => (None, false),
        };
        Ok(Box::new(MediaSource {
            descriptor: self.0.clone(),
            settings: settings.clone(),
            blank: !video,
            audio,
            head: Arc::new(Head(Mutex::new(Playhead {
                play,
                player,
                video,
                current,
                current_at: 0,
                timing,
                last: 0,
                held: false,
                fresh: false,
                path: file_path(settings),
                length,
            }))),
        }))
    }
}

/// One transparent pixel: what a source with nothing to see shows.
fn blank() -> Result<Arc<VideoFrame>, SourceError> {
    let size = FrameSize::new(1, 1)?;
    let frame = rgba_frame(size, vec![0; 4], MediaTime::zero(Timebase::MICROS))?;
    Ok(Arc::new(frame))
}

/// What the error names the file as.
const FORMAT: &str = "a media file";

fn platform_error(path: &str, e: PlatformError) -> SourceError {
    match e {
        PlatformError::NotFound { .. } => SourceError::AssetRead {
            path: path.to_owned(),
            kind: std::io::ErrorKind::NotFound,
        },
        e => SourceError::Decode {
            path: path.to_owned(),
            format: FORMAT,
            reason: e.to_string(),
        },
    }
}

/// A file's first frame and its time in microseconds.
type FirstFrame = (VideoFrame, i64);

/// The file's first frame and its time, checked against the limits; no frame for a
/// file with only audio.
fn first_frame(
    mut decoder: Box<dyn MediaDecoder>,
    path: &str,
    limits: &Limits,
) -> Result<(Option<FirstFrame>, Box<dyn MediaDecoder>), SourceError> {
    let nothing = || SourceError::Decode {
        path: path.to_owned(),
        format: FORMAT,
        reason: "it has no video or audio the platform can play".into(),
    };
    let too_large = |size: FrameSize| {
        let (w, h) = (size.width(), size.height());
        (w > limits.max_side || h > limits.max_side).then(|| SourceError::TooLarge {
            path: path.to_owned(),
            what: format!("{w}x{h} is over {} px a side", limits.max_side),
        })
    };
    let Some(video) = decoder.info().video else {
        return match decoder.info().audio {
            Some(_) => Ok((None, decoder)),
            None => Err(nothing()),
        };
    };
    // Checked before decoding anything, and again on the frame itself: every later
    // frame must have its size (`Player`).
    if let Some(err) = too_large(video.size) {
        return Err(err);
    }
    let frame = decoder
        .next_video()
        .map_err(|e| platform_error(path, e))?
        .ok_or_else(nothing)?;
    if let Some(err) = too_large(frame.info().size) {
        return Err(err);
    }
    if frame.info().format != PixelFormat::Rgba8 {
        return Err(SourceError::Decode {
            path: path.to_owned(),
            format: FORMAT,
            reason: format!("the decoder gave {:?} frames", frame.info().format),
        });
    }
    let at = micros(frame.info().pts).unwrap_or(0);
    Ok((Some((frame, at)), decoder))
}

/// How many frames to decode ahead: [`QUEUE`], or fewer when the frames queued, the one
/// shown and the two the decoder and the program mix may hold would pass
/// `max_decoded_bytes`.
fn queue_capacity(size: FrameSize, path: &str, limits: &Limits) -> Result<usize, SourceError> {
    let frame = u64::from(size.width()) * u64::from(size.height()) * 4;
    let fits = limits.max_decoded_bytes / frame.max(1);
    let capacity = usize::try_from(fits.saturating_sub(3))
        .unwrap_or(QUEUE)
        .min(QUEUE);
    if capacity == 0 {
        return Err(SourceError::TooLarge {
            path: path.to_owned(),
            what: format!(
                "decoding {}x{} frames takes over {} bytes",
                size.width(),
                size.height(),
                limits.max_decoded_bytes
            ),
        });
    }
    Ok(capacity)
}

/// The live settings that shape playback.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Play {
    looping: bool,
    speed: f64,
    restart_on_show: bool,
}

impl Play {
    fn from(settings: &Settings) -> Result<Self, SourceError> {
        let flag = |id: &str| {
            setting(settings, id)?
                .as_bool()
                .ok_or_else(|| bad(id, "must be true or false"))
        };
        let speed = setting(settings, "speed")?
            .as_f64()
            .filter(|s| (MIN_SPEED..=MAX_SPEED).contains(s))
            .ok_or_else(|| {
                bad(
                    "speed",
                    &format!("must be a number from {MIN_SPEED} to {MAX_SPEED}"),
                )
            })?;
        Ok(Self {
            looping: flag("loop")?,
            speed,
            restart_on_show: flag("restart_on_show")?,
        })
    }
}

fn bad(param: &str, reason: &str) -> SourceError {
    SourceError::Setting {
        param: param.to_owned(),
        reason: reason.to_owned(),
    }
}

/// A running `media` source.
struct MediaSource {
    descriptor: KindDescriptor,
    settings: Settings,
    /// No file, or a file with only audio: nothing to see ([`Source::blank`]).
    blank: bool,
    /// The file's audio, when it has some.
    audio: Option<MediaAudio>,
    /// Where the picture is, which the host's own thread also moves on, as the
    /// source's [`Painter`].
    head: Arc<Head>,
}

/// A media file's [`Playhead`], shared by the source and its [`Painter`].
struct Head(Mutex<Playhead>);

impl Head {
    fn lock(&self) -> MutexGuard<'_, Playhead> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where a media file's picture is: the frame shown and how the clock maps onto the
/// timeline.
struct Playhead {
    play: Play,
    /// `None` with no file.
    player: Option<Player>,
    /// Whether the file has video.
    video: bool,
    /// The frame shown and its timeline position.
    current: Arc<VideoFrame>,
    current_at: i64,
    /// How the source's clock maps onto the timeline.
    timing: Timing,
    /// The latest clock time asked about, so a speed change keeps the position.
    last: i64,
    /// Whether it is held at the start, cued to be shown ([`Source::cue`]): the
    /// timeline stays there until [`Self::play_from_hold`].
    held: bool,
    /// Whether the first frame after the hold's seek has been taken.
    fresh: bool,
    /// The `file` setting's path, for errors.
    path: String,
    /// The length the container declares, in microseconds.
    length: Option<i64>,
}

/// The clock time a held playhead's timeline starts moving at: never.
const HELD_CLOCK: i64 = i64::MAX;

impl Playhead {
    /// The timeline position at clock time `at`, in microseconds.
    fn position(&self, at: i64) -> i64 {
        self.timing.position(at)
    }

    /// Maps the clock onto the timeline from now on, for the frames and the audio.
    fn set_timing(&mut self, timing: Timing) {
        self.timing = timing;
        if let Some(player) = &self.player {
            player.set_timing(timing);
        }
    }

    /// Goes to the start and holds there, the first frame decoded and shown, with the
    /// audio from the start kept for when it is heard. Already held, it stays.
    fn hold(&mut self) {
        if self.held {
            return;
        }
        self.held = true;
        self.fresh = false;
        self.restart_at(HELD_CLOCK, 0);
    }

    /// Plays on from the hold's start at clock time `at`, with no seek: the frames and
    /// audio from the start are decoded already.
    fn play_from_hold(&mut self, at: i64) {
        self.held = false;
        self.set_timing(Timing {
            clock: at,
            timeline: 0,
            speed: self.play.speed,
        });
    }

    /// Starts the timeline again from `timeline` at clock time `at`.
    fn restart_at(&mut self, at: i64, timeline: i64) {
        self.set_timing(Timing {
            clock: at,
            timeline,
            speed: self.play.speed,
        });
        self.current_at = timeline;
        if let Some(player) = &self.player {
            player.seek(timeline);
        }
    }

    /// Takes the decoded frames due by `at` and gives the one to show then. Never
    /// decodes: the player's thread does, ahead.
    fn frame(&mut self, at: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        let at = micros(at).unwrap_or(0).max(0);
        self.last = at;
        let position = self.position(at);
        let Some(player) = &self.player else {
            return Ok(Arc::clone(&self.current));
        };
        let mut state = player.state();
        if let Some(reason) = &state.failure {
            return Err(SourceError::Decode {
                path: self.path.clone(),
                format: FORMAT,
                reason: reason.clone(),
            });
        }
        let mut taken = false;
        // Held, the first frame after the seek shows whatever its time.
        if self.held
            && !self.fresh
            && let Some(first) = state.queue.pop_front()
        {
            self.current_at = first.at;
            self.current = first.frame;
            self.fresh = true;
            taken = true;
        }
        while let Some(next) = state.queue.front().filter(|d| d.at <= position) {
            self.current_at = next.at;
            if let Some(next) = state.queue.pop_front() {
                self.current = next.frame;
            }
            taken = true;
        }
        // Nothing left to show yet: the decode thread wakes the host with the next
        // frame, so it shows even if the clock doesn't move again.
        state.wanted = self.video && state.queue.is_empty() && !state.ended;
        // With no video, the audio feeder catches the timeline up instead.
        let behind = self.video
            && state.queue.is_empty()
            && !state.ended
            && !state.seeking
            && !state.video_over
            && position - self.current_at > CATCH_UP_US;
        drop(state);
        if taken {
            player.taken();
        }
        if behind {
            player.seek(position);
        }
        Ok(Arc::clone(&self.current))
    }

    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        let player = self.player.as_ref().filter(|_| self.video)?;
        let at = micros(at).unwrap_or(0).max(0);
        if self.held {
            // Nothing changes while held, once the first frame shows.
            return (!self.fresh).then(|| MediaTime::new(at + RETRY_US, Timebase::MICROS));
        }
        let state = player.state();
        let next = match state.queue.front() {
            Some(next) => self.timing.clock_at(next.at).max(at + 1),
            None if state.ended || (state.video_over && !self.play.looping) => return None,
            // The picture is over but the audio plays on: a looping file's next frame
            // comes once the queued audio has played out.
            None => match state.audio.back().filter(|_| state.video_over) {
                Some(last) => self.timing.clock_at(last.end()).max(at + RETRY_US),
                None => at + RETRY_US,
            },
        };
        Some(MediaTime::new(next, Timebase::MICROS))
    }
}

impl Painter for Head {
    /// Takes the frames due by `at`, as [`Source::frame`] does; a failed decode shows
    /// there.
    fn paint(&self, at: MediaTime) {
        let _ = self.lock().frame(at);
    }

    fn frame(&self) -> Arc<VideoFrame> {
        Arc::clone(&self.lock().current)
    }

    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        self.lock().next_change(at)
    }

    /// The decode thread calls it when it queues a frame the playhead found missing.
    fn set_waker(&self, waker: crate::PaintWaker) {
        if let Some(player) = &self.lock().player {
            player.state().waker = Some(waker);
        }
    }
}

impl Source for MediaSource {
    fn frame(&mut self, at: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        self.head.lock().frame(at)
    }

    fn blank(&self) -> bool {
        self.blank
    }

    /// Why the file stopped playing: its decode thread failed partway (a corrupt or cut
    /// short file), and the source shows nothing more until it is restarted.
    fn failure(&self) -> Option<String> {
        let head = self.head.lock();
        let reason = head.player.as_ref()?.state().failure.clone()?;
        Some(
            SourceError::Decode {
                path: head.path.clone(),
                format: FORMAT,
                reason: format!("it stopped playing: {reason}"),
            }
            .to_string(),
        )
    }

    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        self.head.lock().next_change(at)
    }

    /// A file with video's: the host takes its frames as they come due on its own
    /// thread, without a plan. One with no file or no video has none.
    fn painter(&self) -> Option<Arc<dyn Painter>> {
        let head = self.head.lock();
        let moving = head.player.is_some() && head.video;
        drop(head);
        let painter: Arc<dyn Painter> = self.head.clone();
        moving.then_some(painter)
    }

    fn sound(&self) -> Option<MediaAudio> {
        self.audio.clone()
    }

    fn show(&mut self, at: MediaTime) {
        let mut head = self.head.lock();
        let at = micros(at).unwrap_or(0).max(0);
        if head.held {
            // Cued: it is at the start already.
            head.play_from_hold(at);
        } else if head.play.restart_on_show && head.player.is_some() {
            head.restart_at(at, 0);
        }
    }

    /// With `restart_on_show`, goes to the start and holds its first frame there, so
    /// [`show`](Source::show) plays at once.
    fn cue(&mut self) {
        let mut head = self.head.lock();
        if head.play.restart_on_show && head.player.is_some() {
            head.hold();
        }
    }

    fn uncue(&mut self, at: MediaTime) {
        let mut head = self.head.lock();
        if head.held {
            head.play_from_hold(micros(at).unwrap_or(0).max(0));
        }
    }

    /// Plays the file from its start (`source.restart`).
    fn restart(&mut self, at: MediaTime) {
        let mut head = self.head.lock();
        head.held = false;
        if head.player.is_some() {
            head.restart_at(micros(at).unwrap_or(0).max(0), 0);
        }
    }

    /// The container's length, else one play's once a play has reached its end; `None`
    /// with no file.
    fn duration(&self) -> Option<MediaTime> {
        let head = self.head.lock();
        let player = head.player.as_ref()?;
        let learned = player.state().length;
        head.length
            .or(learned)
            .map(|us| MediaTime::new(us, Timebase::MICROS))
    }

    /// Plays the file on from `to` (`source.seek`). The player lands a point past the
    /// end where that many plays reach on a looping file, else on the last frame.
    fn seek(&mut self, at: MediaTime, to: MediaTime) {
        let mut head = self.head.lock();
        head.held = false;
        if head.player.is_some() {
            let to = micros(to).unwrap_or(0).max(0);
            head.restart_at(micros(at).unwrap_or(0).max(0), to);
        }
    }

    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        if let Some(param) = changed_non_live(&self.descriptor, &self.settings, settings) {
            return Err(SourceError::NotLive {
                param: param.to_owned(),
            });
        }
        let play = Play::from(settings)?;
        let mut head = self.head.lock();
        if head.held {
            // Held, the timeline stays at the start whatever the speed.
            let timing = Timing {
                speed: play.speed,
                ..head.timing
            };
            head.set_timing(timing);
        } else if play.speed != head.play.speed {
            // Keep the position: the new speed applies from the latest time asked about.
            let (clock, timeline) = (head.last, head.position(head.last));
            head.set_timing(Timing {
                clock,
                timeline,
                speed: play.speed,
            });
        }
        if let Some(player) = &head.player {
            player.set_looping(play.looping, head.position(head.last));
        }
        head.play = play;
        drop(head);
        self.settings = settings.clone();
        Ok(())
    }
}

/// The `file` setting's path, for errors.
fn file_path(settings: &Settings) -> String {
    source::asset(settings, "file")
        .ok()
        .flatten()
        .map(|(_, path)| path)
        .unwrap_or_default()
}
