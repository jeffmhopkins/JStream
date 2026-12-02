//! Preview streams (U1, ADR-0045): `preview.subscribe` sends the program mix to the
//! session that asked, as binary frames on its channel, in H.264 when the platform has
//! an encoder and JPEG otherwise; a reader that falls behind loses frames up to a
//! keyframe, and the streams end with `preview.unsubscribe` or the session. A stream may
//! show one scene instead, planned for it alone, and ends when the scene is deleted.
//! The preview captures the displays, windows and webcams the program and those scenes
//! show itself.

use super::{add, batch, block_on, code, connected, create, edits, live, moved, query, webcam};
use crate::preview::{BINARY_BUFFER, KEYFRAME_EVERY, OpenPreviewDraw, PreviewDraw};
use crate::snapshot::{Captures, LiveParams, Shot};
use crate::{Engine, InProcessControl};
use jstream_control::{BinaryStream, Control, ControlError};
use jstream_platform::fake::{self, FakeClock};
use jstream_protocol::{
    Action, Batch, BinaryFrame, Call, Canvas, Edit, Finite32, ItemId, PreviewCodec, PreviewDraft,
    ProtocolError, Query, QueryResult, Rev, SceneCamera, SceneId, Settings, SourceId, SourceKind,
    Vec3, WireError,
};
use jstream_sources::{CaptureSpec, DeviceFormatWant};
use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;

/// Long enough for the preview thread to draw on a loaded CI machine.
const WAIT: Duration = Duration::from_secs(10);

/// What a binary stream gave within a wait.
#[derive(Debug)]
enum Next {
    Frame(BinaryFrame),
    Ended,
    Nothing,
}

/// The next frame `frames` yields within `within`.
fn next(frames: &mut BinaryStream, within: Duration) -> Next {
    struct Unpark(thread::Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let deadline = Instant::now() + within;
    loop {
        match frames.as_mut().poll_next(&mut Context::from_waker(&waker)) {
            Poll::Ready(Some(frame)) => return Next::Frame(frame),
            Poll::Ready(None) => return Next::Ended,
            Poll::Pending => {
                let now = Instant::now();
                if now >= deadline {
                    return Next::Nothing;
                }
                thread::park_timeout(deadline - now);
            }
        }
    }
}

pub(super) fn frame(frames: &mut BinaryStream) -> BinaryFrame {
    frame_within(frames, WAIT)
}

/// The next frame `frames` yields within `within`: a GPU test's first picture waits for
/// its stage to open on the adapter (WARP is slow to make pipelines), longer than
/// [`WAIT`].
pub(super) fn frame_within(frames: &mut BinaryStream, within: Duration) -> BinaryFrame {
    match next(frames, within) {
        Next::Frame(frame) => frame,
        other => panic!("expected a frame within {within:?}, got {other:?}"),
    }
}

/// The next frame showing `rev` or later.
fn frame_at(frames: &mut BinaryStream, rev: Rev) -> BinaryFrame {
    let deadline = Instant::now() + WAIT;
    loop {
        let frame = frame(frames);
        if frame.header.rev >= rev {
            return frame;
        }
        assert!(Instant::now() < deadline, "no frame at {rev}");
    }
}

pub(super) fn subscribe(channel: u32, fps: Option<u32>, codecs: Vec<PreviewCodec>) -> Call {
    Call::Action {
        action: Action::PreviewSubscribe {
            channel,
            max_width: None,
            max_height: None,
            fps,
            codecs,
            scene_id: None,
            source: None,
            source_id: None,
        },
    }
}

/// [`subscribe`] to the scene `scene` at 30 fps.
fn subscribe_scene(channel: u32, scene: &str) -> Call {
    Call::Action {
        action: Action::PreviewSubscribe {
            channel,
            max_width: None,
            max_height: None,
            fps: Some(30),
            codecs: Vec::new(),
            scene_id: Some(SceneId::new(scene)),
            source: None,
            source_id: None,
        },
    }
}

fn act(control: &dyn Control, call: Call) -> Result<(), ControlError> {
    block_on(control.call(call)).map(drop)
}

/// The engine with the platform fakes (whose codecs include an H.264 encoder) and the
/// CPU stand-ins for both compositors, every stream drawn by the preview thread itself.
fn with_h264() -> Engine {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        .without_preview_stage()
}

fn decode(jpeg: &[u8]) -> (usize, usize) {
    let mut decoder = JpegDecoder::new(ZCursor::new(jpeg));
    decoder.decode().expect("decodes");
    let info = decoder.info().expect("has info");
    (usize::from(info.width), usize::from(info.height))
}

/// A scene placing the `webcam` source, so a frame stored for it changes the mix.
fn placed_webcam(control: &dyn Control) -> Rev {
    let scene = vec![create("scn"), webcam(), add("scn", "itm", "webcam")];
    batch(control, edits(scene)).expect("scene")
}

#[test]
fn a_session_needs_its_binary_channel_to_subscribe() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let refused = act(&control, subscribe(1, None, Vec::new())).expect_err("no channel");
    assert_eq!(code(&refused), Some("action_failed"));
}

#[test]
fn without_an_encoder_the_preview_is_jpeg_and_follows_the_mix() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(7, Some(30), Vec::new())).expect("subscribed");
    let first = frame(&mut frames);
    let header = first.header;
    assert_eq!(header.channel, 7);
    assert_eq!(header.codec, Some(PreviewCodec::Jpeg));
    assert!(header.keyframe && !header.end);
    // The default 1920 × 1080 canvas in the default 640 × 360 box.
    assert_eq!((header.width, header.height), (640, 360));
    assert_eq!(header.rev, Rev(0));
    assert_eq!(decode(&first.payload), (640, 360));

    // A change to what the mix draws is sent, showing its rev.
    let rev = placed_webcam(&control);
    engine
        .set_source_frame(&SourceId::new("webcam"), 2, 2, &[255; 16])
        .expect("frame");
    let changed = frame_at(&mut frames, rev);
    assert!(changed.header.pts_us > header.pts_us);

    // A new canvas size is a new picture size.
    let square = Edit::CanvasSetSize {
        width: 1000,
        height: 1000,
    };
    let rev = batch(&control, Batch::single(square)).expect("canvas");
    let resized = frame_at(&mut frames, rev);
    assert_eq!((resized.header.width, resized.header.height), (360, 360));
    assert_eq!(decode(&resized.payload), (360, 360));
}

/// A client taking a screenshot asks for PNG (ADR-0096): every frame a lossless
/// keyframe, at the size asked for.
#[test]
fn a_client_that_asks_for_png_gets_lossless_pictures() {
    let engine = with_h264();
    let control = connected(&engine);
    let mut frames = control.binary();
    let call = Call::Action {
        action: Action::PreviewSubscribe {
            channel: 3,
            max_width: Some(1920),
            max_height: Some(1080),
            fps: Some(1),
            codecs: vec![PreviewCodec::Png],
            scene_id: None,
            source: None,
            source_id: None,
        },
    };
    act(&control, call).expect("subscribed");
    let first = frame(&mut frames);
    assert_eq!(first.header.codec, Some(PreviewCodec::Png));
    assert!(first.header.keyframe && !first.header.end);
    assert_eq!((first.header.width, first.header.height), (1920, 1080));
    let decoder = png::Decoder::new(std::io::Cursor::new(&first.payload[..]));
    let reader = decoder.read_info().expect("a PNG");
    assert_eq!((reader.info().width, reader.info().height), (1920, 1080));
}

#[test]
fn with_an_encoder_the_preview_is_h264_starting_at_a_keyframe() {
    let engine = with_h264();
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    let first = frame(&mut frames);
    assert_eq!(first.header.codec, Some(PreviewCodec::H264));
    assert!(first.header.keyframe);
    assert_eq!((first.header.width, first.header.height), (640, 360));
    assert!(!first.payload.is_empty());

    // A client that asks for JPEG gets it, from the same engine.
    act(&control, subscribe(2, None, vec![PreviewCodec::Jpeg])).expect("subscribed");
    let deadline = Instant::now() + WAIT;
    loop {
        let frame = frame(&mut frames);
        if frame.header.channel == 2 {
            assert_eq!(frame.header.codec, Some(PreviewCodec::Jpeg));
            break;
        }
        assert!(Instant::now() < deadline, "no frame on channel 2");
    }
}

#[test]
fn subscriptions_are_checked() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let _frames = control.binary();
    let field = |error: ControlError| match error {
        ControlError::Protocol(WireError {
            error: ProtocolError::InvalidArgument { field, .. },
            ..
        }) => field,
        other => panic!("expected invalid_argument, got {other:?}"),
    };
    let too_fast = act(&control, subscribe(1, Some(61), Vec::new())).expect_err("fps");
    assert_eq!(field(too_fast), "fps");
    // No H.264 encoder without backends, and the client takes nothing else.
    let h264_only = act(&control, subscribe(1, None, vec![PreviewCodec::H264])).expect_err("codec");
    assert_eq!(code(&h264_only), Some("action_failed"));

    for channel in 0..16 {
        act(&control, subscribe(channel, Some(1), Vec::new())).expect("subscribed");
    }
    let again = act(&control, subscribe(0, None, Vec::new())).expect_err("in use");
    assert_eq!(field(again), "channel");
    let seventeenth = act(&control, subscribe(99, None, Vec::new())).expect_err("too many");
    assert_eq!(field(seventeenth), "channel");

    // Closing one frees its channel and its place; closing one not open succeeds.
    let close = |channel| Call::Action {
        action: Action::PreviewUnsubscribe { channel },
    };
    act(&control, close(0)).expect("unsubscribed");
    act(&control, close(0)).expect("unsubscribed twice");
    act(&control, subscribe(0, Some(1), Vec::new())).expect("subscribed again");
}

#[test]
fn streams_stop_with_unsubscribe_and_end_with_the_session() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(3, Some(30), Vec::new())).expect("subscribed");
    frame(&mut frames);
    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 3 },
        },
    )
    .expect("unsubscribed");
    // At most a frame already being queued, then nothing, even across a change.
    let rev = placed_webcam(&control);
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Next::Frame(frame) = next(&mut frames, Duration::from_millis(100)) {
        assert!(frame.header.rev < rev, "a frame after unsubscribe");
        assert!(Instant::now() < deadline, "frames keep coming");
    }

    // Reopening the binary channel ends the one before.
    let mut reopened = control.binary();
    assert!(matches!(next(&mut frames, WAIT), Next::Ended));
    act(&control, subscribe(3, Some(30), Vec::new())).expect("subscribed");
    frame(&mut reopened);
    drop(control);
    let ended = loop {
        match next(&mut reopened, WAIT) {
            Next::Frame(_) => {}
            other => break other,
        }
    };
    assert!(matches!(ended, Next::Ended), "{ended:?}");
}

/// A reader that stops reading holds at most [`BINARY_BUFFER`] frames: the preview
/// thread draws nothing for it while its queue is full, so what it reads afterwards
/// goes on from where it stopped and still decodes.
#[test]
fn a_slow_reader_holds_a_bounded_queue_and_resumes() {
    let engine = with_h264();
    let control: InProcessControl = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    placed_webcam(&control);
    let webcam = SourceId::new("webcam");
    // Change the mix every frame for a while without reading.
    let until = Instant::now() + Duration::from_millis(1500);
    let mut shade = 0_u8;
    while Instant::now() < until {
        shade = shade.wrapping_add(1);
        engine
            .set_source_frame(&webcam, 2, 2, &[shade; 16])
            .expect("frame");
        thread::sleep(Duration::from_millis(20));
    }
    let mut queued = Vec::new();
    while let Next::Frame(frame) = next(&mut frames, Duration::ZERO) {
        queued.push(frame);
    }
    assert!(
        !queued.is_empty() && queued.len() <= BINARY_BUFFER,
        "{}",
        queued.len()
    );
    assert!(queued[0].header.keyframe);
    // The reader catches up and the stream goes on where it left off.
    engine
        .set_source_frame(&webcam, 2, 2, &[shade.wrapping_add(1); 16])
        .expect("frame");
    queued.push(frame(&mut frames));
    assert!(
        queued
            .windows(2)
            .all(|pair| pair[0].header.pts_us < pair[1].header.pts_us),
        "frames out of order"
    );
}

/// A live value (ADR-0032) is drawn into the preview as it is into the program, with no
/// new rev: a `live.set` makes the stream due at once, not at its next keyframe.
#[test]
fn a_live_value_is_sent_without_waiting_for_a_keyframe() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    let rev = placed_webcam(&control);
    let placed = frame_at(&mut frames, rev);
    act(&control, live("drag", vec![moved("itm", 100.0)])).expect("live.set");
    let dragged = frame(&mut frames);
    assert_eq!(dragged.header.rev, rev);
    let after = Duration::from_micros(
        u64::try_from(dragged.header.pts_us - placed.header.pts_us).expect("later"),
    );
    assert!(
        after < KEYFRAME_EVERY,
        "drawn only for a keyframe: {after:?}"
    );
}

/// A stream of a scene that is not on program shows it, planned for the stream alone:
/// it follows what that scene draws, the engine stops planning it once the stream
/// closes, and a scene the collection doesn't have is refused.
#[test]
fn a_scene_stream_shows_a_scene_off_program() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    let missing = act(&control, subscribe_scene(1, "nowhere")).expect_err("no such scene");
    assert_eq!(code(&missing), Some("not_found"));

    // "main" is on program; "scn" places the webcam and is not.
    batch(&control, edits(vec![create("main")])).expect("program scene");
    let rev = placed_webcam(&control);
    act(&control, subscribe_scene(2, "scn")).expect("subscribed");
    assert_eq!(engine.previewed_scenes(), vec![SceneId::new("scn")]);
    let first = frame_at(&mut frames, rev);
    assert_eq!(first.header.channel, 2);
    assert_eq!((first.header.width, first.header.height), (640, 360));

    // A new frame of a source only that scene shows is a new picture, with no new rev.
    let first_pts = first.header.pts_us;
    engine
        .set_source_frame(&SourceId::new("webcam"), 2, 2, &[255; 16])
        .expect("frame");
    let changed = frame(&mut frames);
    assert!(changed.header.pts_us > first_pts);
    assert!(
        Duration::from_micros(u64::try_from(changed.header.pts_us - first_pts).expect("later"))
            < KEYFRAME_EVERY,
        "drawn only for a keyframe"
    );

    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 2 },
        },
    )
    .expect("unsubscribed");
    assert!(engine.previewed_scenes().is_empty());
}

/// Deleting a scene ends its streams with an end frame that says why.
#[test]
fn deleting_the_scene_ends_its_stream() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    act(&control, subscribe_scene(4, "other")).expect("subscribed");
    frame(&mut frames);
    batch(
        &control,
        Batch::single(Edit::SceneDelete {
            scene_id: SceneId::new("other"),
        }),
    )
    .expect("deleted");
    let deadline = Instant::now() + WAIT;
    let end = loop {
        let frame = frame(&mut frames);
        if frame.header.end {
            break frame;
        }
        assert!(Instant::now() < deadline, "no end frame");
    };
    assert_eq!(end.header.channel, 4);
    assert_eq!(&*end.payload, b"the scene was deleted");
    assert!(engine.previewed_scenes().is_empty());
}

/// A session's end stops planning the scenes its streams showed.
#[test]
fn a_session_end_stops_planning_its_scenes() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    act(&control, subscribe_scene(4, "other")).expect("subscribed");
    frame(&mut frames);
    assert_eq!(engine.previewed_scenes(), vec![SceneId::new("other")]);
    drop(frames);
    drop(control);
    assert!(engine.previewed_scenes().is_empty());
}

/// A scene's stream costs the program stage nothing: a display only that scene shows
/// is not captured there (the preview captures it itself).
#[test]
fn a_scene_stream_captures_nothing() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let _frames = control.binary();
    let display = Edit::SourceCreate {
        source_id: SourceId::new("screen"),
        name: "Screen".into(),
        kind: SourceKind::Builtin {
            kind: "display".into(),
        },
        settings: Default::default(),
        duplicated_from: None,
    };
    let scenes = vec![
        create("main"),
        create("b"),
        display,
        add("b", "shown", "screen"),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    assert!(engine.settle_sources(), "the display source was built");
    act(&control, subscribe_scene(1, "b")).expect("subscribed");
    assert_eq!(engine.previewed_scenes(), vec![SceneId::new("b")]);
    assert!(hub.load().shot().captures().is_empty());
}

/// The engine with the platform fakes, whose video devices `devices` shares, drawing
/// previews with a stand-in that sends, for each picture, the captures it had a frame
/// of.
fn recording_captures(
    devices: &fake::FakeVideoDevices,
) -> (Engine, mpsc::Receiver<Vec<CaptureSpec>>) {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let mut backends = fake::backends(&clock).expect("fake backends");
    backends.video_devices = Arc::new(devices.clone());
    let (seen_tx, seen) = mpsc::channel();
    let draw: OpenPreviewDraw = Arc::new(move || {
        let seen = seen_tx.clone();
        let draw: PreviewDraw = Box::new(
            move |_, shot: &Shot, _: &LiveParams, captures: &dyn Captures, size, _, out, _| {
                let drawn: Vec<CaptureSpec> = shot
                    .captures()
                    .iter()
                    .filter(|key| captures.frame(key).is_some())
                    .map(|key| key.spec.clone())
                    .collect();
                let _ = seen.send(drawn);
                out.clear();
                out.resize(size.width() as usize * size.height() as usize * 4, 0);
                Ok(())
            },
        );
        Ok(draw)
    });
    let engine = Engine::new()
        .with_backends(backends)
        .with_cpu_compositor()
        .without_preview_stage()
        .with_preview_draw(draw);
    (engine, seen)
}

/// A `display` source with its default settings: the primary display.
fn screen() -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new("screen"),
        name: "Screen".into(),
        kind: SourceKind::Builtin {
            kind: "display".into(),
        },
        settings: Default::default(),
        duplicated_from: None,
    }
}

/// Reads `frames` until the pictures drawn so far had a frame of each of `wanted`.
fn until_drawn(
    frames: &mut BinaryStream,
    seen: &mpsc::Receiver<Vec<CaptureSpec>>,
    wanted: &[CaptureSpec],
) {
    let deadline = Instant::now() + WAIT;
    let mut drawn = Vec::new();
    loop {
        drawn.extend(seen.try_iter().flatten());
        if wanted.iter().all(|spec| drawn.contains(spec)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{wanted:?} never all reached the preview: {drawn:?}"
        );
        frame(frames);
    }
}

/// A display and a webcam the program shows are drawn into the preview with no output
/// running: the preview thread captures them itself, opening the webcam once.
#[test]
fn the_preview_captures_what_the_program_shows() {
    let devices = fake::FakeVideoDevices::new(FakeClock::new(jstream_media::Timebase::MICROS));
    let (engine, seen) = recording_captures(&devices);
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    let scene = vec![
        create("scn"),
        screen(),
        add("scn", "itm", "screen"),
        webcam(),
        add("scn", "cam", "webcam"),
    ];
    let rev = batch(&control, edits(scene)).expect("scene");
    frame_at(&mut frames, rev);
    until_drawn(
        &mut frames,
        &seen,
        &[
            CaptureSpec::Display(None),
            CaptureSpec::Device(
                None,
                DeviceFormatWant {
                    canvas_fps: Some(30),
                    ..DeviceFormatWant::default()
                },
            ),
        ],
    );
    assert_eq!(devices.open_streams(), 1, "the webcam opens once");

    // Once no stream shows it, the preview closes the webcam.
    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 1 },
        },
    )
    .expect("unsubscribed");
    let deadline = Instant::now() + WAIT;
    while devices.open_streams() > 0 {
        assert!(Instant::now() < deadline, "the webcam stays open");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A scene's stream (a projector of a scene off program) draws the display that scene
/// shows, captured by the preview, while the program stage captures nothing.
#[test]
fn a_scene_stream_draws_its_display() {
    let devices = fake::FakeVideoDevices::new(FakeClock::new(jstream_media::Timebase::MICROS));
    let (engine, seen) = recording_captures(&devices);
    let hub = engine.render_hub();
    let control = connected(&engine);
    let mut frames = control.binary();
    let scenes = vec![
        create("main"),
        create("b"),
        screen(),
        add("b", "shown", "screen"),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    act(&control, subscribe_scene(1, "b")).expect("subscribed");
    until_drawn(&mut frames, &seen, &[CaptureSpec::Display(None)]);
    assert!(hub.load().shot().captures().is_empty());
}

/// [`subscribe`] to a source the collection doesn't hold, of `kind` with `settings`.
fn subscribe_draft(channel: u32, kind: &str, settings: serde_json::Value) -> Call {
    let settings = serde_json::from_value(settings).expect("settings");
    Call::Action {
        action: Action::PreviewSubscribe {
            channel,
            max_width: None,
            max_height: None,
            fps: Some(30),
            codecs: Vec::new(),
            scene_id: None,
            source: Some(PreviewDraft {
                kind: kind.into(),
                settings,
            }),
            source_id: None,
        },
    }
}

/// The Properties dialog's picture: a webcam that is not a source yet is drawn, captured
/// for the stream, and the collection is left as it was. Closing the stream closes it.
#[test]
fn a_draft_stream_shows_a_webcam_before_it_is_a_source() {
    let devices = fake::FakeVideoDevices::new(FakeClock::new(jstream_media::Timebase::MICROS));
    let (engine, seen) = recording_captures(&devices);
    let hub = engine.render_hub();
    let control = connected(&engine);
    let mut frames = control.binary();
    let before = engine.rev();
    act(
        &control,
        subscribe_draft(1, "webcam", serde_json::json!({})),
    )
    .expect("subscribed");
    until_drawn(
        &mut frames,
        &seen,
        &[CaptureSpec::Device(
            None,
            DeviceFormatWant {
                canvas_fps: Some(30),
                ..DeviceFormatWant::default()
            },
        )],
    );
    assert_eq!(devices.open_streams(), 1, "the draft opened the webcam");
    assert!(
        !hub.load()
            .shot()
            .captures()
            .iter()
            .any(|key| matches!(key.spec, CaptureSpec::Device(..))),
        "the program shows no webcam"
    );
    let after = engine.rev();
    assert_eq!(before, after, "a draft never reaches the collection");

    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 1 },
        },
    )
    .expect("unsubscribed");
    let deadline = Instant::now() + WAIT;
    while devices.open_streams() > 0 {
        assert!(Instant::now() < deadline, "the webcam stays open");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A draft of the webcam the program already shows shares its one open, and a draft
/// display is captured beside it.
#[test]
fn a_draft_shares_the_webcam_the_program_shows() {
    let devices = fake::FakeVideoDevices::new(FakeClock::new(jstream_media::Timebase::MICROS));
    let (engine, seen) = recording_captures(&devices);
    let control = connected(&engine);
    let mut frames = control.binary();
    let scene = vec![create("scn"), webcam(), add("scn", "cam", "webcam")];
    batch(&control, edits(scene)).expect("scene");
    act(&control, subscribe(1, Some(30), Vec::new())).expect("program");
    act(
        &control,
        subscribe_draft(2, "webcam", serde_json::json!({})),
    )
    .expect("draft");
    act(
        &control,
        subscribe_draft(3, "display", serde_json::json!({"show_cursor": false})),
    )
    .expect("display draft");
    until_drawn(
        &mut frames,
        &seen,
        &[
            CaptureSpec::Device(
                None,
                DeviceFormatWant {
                    canvas_fps: Some(30),
                    ..DeviceFormatWant::default()
                },
            ),
            CaptureSpec::Display(None),
        ],
    );
    assert_eq!(devices.open_streams(), 1, "the webcam opens once");
}

#[test]
fn drafts_are_checked() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let _frames = control.binary();
    let field = |error: ControlError| match error {
        ControlError::Protocol(WireError {
            error: ProtocolError::InvalidArgument { field, .. },
            ..
        }) => field,
        other => panic!("expected invalid_argument, got {other:?}"),
    };
    let not_capture = act(&control, subscribe_draft(1, "color", serde_json::json!({})))
        .expect_err("a color source captures nothing");
    assert_eq!(field(not_capture), "source.kind");
    let unknown =
        act(&control, subscribe_draft(1, "nope", serde_json::json!({}))).expect_err("no such kind");
    assert_eq!(field(unknown), "source.kind");
    let bad = act(
        &control,
        subscribe_draft(1, "webcam", serde_json::json!({"device": 5})),
    )
    .expect_err("a number for a device");
    assert_eq!(field(bad), "source.settings.device");
    let Call::Action {
        action: Action::PreviewSubscribe { source, .. },
    } = subscribe_draft(1, "webcam", serde_json::json!({}))
    else {
        unreachable!()
    };
    let both = act(
        &control,
        Call::Action {
            action: Action::PreviewSubscribe {
                channel: 1,
                max_width: None,
                max_height: None,
                fps: None,
                codecs: Vec::new(),
                scene_id: Some(SceneId::new("main")),
                source,
                source_id: None,
            },
        },
    )
    .expect_err("a scene and a source");
    assert_eq!(field(both), "source");
    // A refused draft leaves its channel free.
    act(
        &control,
        subscribe_draft(1, "window", serde_json::json!({})),
    )
    .expect("subscribed");
}

/// [`subscribe`] to the collection's source `source` alone, at 30 fps.
fn subscribe_source(channel: u32, source: &str) -> Call {
    Call::Action {
        action: Action::PreviewSubscribe {
            channel,
            max_width: None,
            max_height: None,
            fps: Some(30),
            codecs: Vec::new(),
            scene_id: None,
            source: None,
            source_id: Some(SourceId::new(source)),
        },
    }
}

/// A projector of a source: the stream draws a source no scene places, follows its
/// frames, and stops planning it once unsubscribed.
#[test]
fn a_source_stream_shows_the_source_alone() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    let rev = batch(&control, edits(vec![create("main"), webcam()])).expect("source");
    act(&control, subscribe_source(2, "webcam")).expect("subscribed");
    assert_eq!(engine.previewed_sources(), vec![SourceId::new("webcam")]);
    let first = frame_at(&mut frames, rev);
    assert_eq!(first.header.channel, 2);
    assert_eq!((first.header.width, first.header.height), (640, 360));
    // The program places nothing, so a new picture comes from the source alone.
    let first_pts = first.header.pts_us;
    engine
        .set_source_frame(&SourceId::new("webcam"), 2, 2, &[255; 16])
        .expect("frame");
    let changed = frame(&mut frames);
    assert!(changed.header.pts_us > first_pts);
    assert!(
        Duration::from_micros(u64::try_from(changed.header.pts_us - first_pts).expect("later"))
            < KEYFRAME_EVERY,
        "drawn only for a keyframe"
    );
    // The collection is as it was: no scene or item was added for the stream.
    let Ok(QueryResult::StateGet { scenes, .. }) = query(&control, Query::StateGet) else {
        panic!("state.get");
    };
    assert_eq!(scenes.len(), 1);
    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 2 },
        },
    )
    .expect("unsubscribed");
    assert!(engine.previewed_sources().is_empty());
}

/// Deleting a source ends its streams with an end frame that says why.
#[test]
fn deleting_the_source_ends_its_stream() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), webcam()])).expect("source");
    act(&control, subscribe_source(3, "webcam")).expect("subscribed");
    frame(&mut frames);
    batch(
        &control,
        Batch::single(Edit::SourceDelete {
            source_id: SourceId::new("webcam"),
        }),
    )
    .expect("deleted");
    let deadline = Instant::now() + WAIT;
    let end = loop {
        let frame = frame(&mut frames);
        if frame.header.end {
            break frame;
        }
        assert!(Instant::now() < deadline, "no end frame");
    };
    assert_eq!(end.header.channel, 3);
    assert_eq!(&*end.payload, b"the source was deleted");
    assert!(engine.previewed_sources().is_empty());
}

/// A source's stream draws the display it captures, captured by the preview, while
/// the program stage captures nothing.
#[test]
fn a_source_stream_draws_its_display() {
    let devices = fake::FakeVideoDevices::new(FakeClock::new(jstream_media::Timebase::MICROS));
    let (engine, seen) = recording_captures(&devices);
    let hub = engine.render_hub();
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), screen()])).expect("source");
    act(&control, subscribe_source(1, "screen")).expect("subscribed");
    until_drawn(&mut frames, &seen, &[CaptureSpec::Display(None)]);
    assert!(hub.load().shot().captures().is_empty());
}

#[test]
fn source_streams_are_checked() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let _frames = control.binary();
    batch(&control, edits(vec![create("main"), webcam()])).expect("source");
    let missing = act(&control, subscribe_source(1, "nowhere")).expect_err("no such source");
    assert_eq!(code(&missing), Some("not_found"));
    let both = act(
        &control,
        Call::Action {
            action: Action::PreviewSubscribe {
                channel: 1,
                max_width: None,
                max_height: None,
                fps: None,
                codecs: Vec::new(),
                scene_id: Some(SceneId::new("main")),
                source: None,
                source_id: Some(SourceId::new("webcam")),
            },
        },
    )
    .expect_err("a scene and a source");
    match both {
        ControlError::Protocol(WireError {
            error: ProtocolError::InvalidArgument { field, .. },
            ..
        }) => assert_eq!(field, "source_id"),
        other => panic!("expected invalid_argument, got {other:?}"),
    }
    // With all three, the error still names `source_id`, the later field.
    let all = act(
        &control,
        Call::Action {
            action: Action::PreviewSubscribe {
                channel: 1,
                max_width: None,
                max_height: None,
                fps: None,
                codecs: Vec::new(),
                scene_id: Some(SceneId::new("main")),
                source: Some(PreviewDraft {
                    kind: "color".into(),
                    settings: Settings::new(),
                }),
                source_id: Some(SourceId::new("webcam")),
            },
        },
    )
    .expect_err("all three");
    match all {
        ControlError::Protocol(WireError {
            error: ProtocolError::InvalidArgument { field, .. },
            ..
        }) => assert_eq!(field, "source_id"),
        other => panic!("expected invalid_argument, got {other:?}"),
    }
    // A refused subscription leaves its channel free.
    act(&control, subscribe_source(1, "webcam")).expect("subscribed");
}

/// A collection that already holds the IDs a source's stream plans through still gets
/// its picture: the stream's scene and item take other IDs.
#[test]
fn a_source_stream_avoids_the_collection_s_ids() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(
        &control,
        edits(vec![
            Edit::SceneCreate {
                scene_id: SceneId::new("jstream-source-preview"),
                name: "Taken".into(),
                role: None,
            },
            webcam(),
            Edit::ItemAdd {
                scene_id: SceneId::new("jstream-source-preview"),
                item_id: ItemId::new("jstream-source-preview-item"),
                source_id: SourceId::new("webcam"),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
        ]),
    )
    .expect("taken");
    act(&control, subscribe_source(4, "webcam")).expect("subscribed");
    let first = frame(&mut frames);
    assert_eq!(first.header.channel, 4);
}

/// A program stream in H.264 is drawn by the program stage, not the preview thread
/// (ADR-0117 §6): subscribing opens the stage with no output, its render thread draws
/// the program at the stream's size and feeds the stream's encoder, and the last such
/// stream going stops the stage again.
#[test]
fn the_program_stage_draws_an_h264_program_stream() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        // A preview thread that drew would fail the stream.
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    assert!(!engine.stage_running());
    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    // The stage's render thread ticks on the media clock.
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let mut pictures = Vec::new();
    while pictures.len() < 3 {
        let picture = frame(&mut frames);
        assert!(!picture.header.end, "the stream ended: {picture:?}");
        pictures.push(picture);
    }
    assert!(engine.stage_running(), "the preview holds the stage");
    for picture in &pictures {
        assert_eq!(picture.header.codec, Some(PreviewCodec::H264));
        // The default 1920 × 1080 canvas in the default 640 × 360 box.
        assert_eq!((picture.header.width, picture.header.height), (640, 360));
    }
    assert!(pictures[0].header.keyframe);
    assert!(
        pictures
            .windows(2)
            .all(|pair| pair[0].header.pts_us < pair[1].header.pts_us),
        "frames out of order"
    );

    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 1 },
        },
    )
    .expect("unsubscribed");
    let deadline = Instant::now() + WAIT;
    while engine.stage_running() {
        assert!(Instant::now() < deadline, "the stage outlives the stream");
        thread::sleep(Duration::from_millis(10));
    }
    drop(ticking);
    pump.join().expect("pump");
}

fn report(view: &str, received: u64, placeholders: u64) -> Call {
    Call::Action {
        action: Action::PreviewReport {
            view: view.to_owned(),
            counts: jstream_protocol::ViewCounts {
                received,
                shown: received,
                placeholders,
                ..jstream_protocol::ViewCounts::default()
            },
        },
    }
}

fn views(control: &dyn Control) -> Vec<jstream_protocol::ViewProfile> {
    match query(
        control,
        Query::ProfileGet {
            seconds: Some(60),
            top: None,
        },
    )
    .expect("profile.get")
    {
        QueryResult::ProfileGet { profile } => profile.views,
        other => panic!("not a profile: {other:?}"),
    }
}

/// `preview.report` (0.103, ADR-0132): a session's view reports its running totals, and
/// `profile.get` lists them under the session's client name, an ended session's too
/// while a window reaches back to its last report; bad labels are refused.
#[test]
fn a_views_report_shows_in_the_profile() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    act(&control, report("canvas", 30, 1)).expect("reported");
    act(&control, report("canvas", 60, 1)).expect("reported again");
    for bad in [String::new(), "x".repeat(65), "a\nb".to_owned()] {
        let refused = act(&control, report(&bad, 1, 0)).expect_err("a bad label");
        assert_eq!(code(&refused), Some("invalid_argument"), "{bad:?}");
    }
    drop(control);

    let other = connected(&engine);
    let seen = views(&other);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].client, "test");
    assert_eq!(seen[0].view, "canvas");
    assert_eq!(seen[0].counts.received, 60);
    assert_eq!(seen[0].counts.placeholders, 1);

    // The next window grows from that one: a view with no report since is left out.
    act(&other, report("projector", 5, 1)).expect("another session's view");
    let seen = views(&other);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].view, "projector");
}

/// A stream is never faster than the collection's base rate (ADR-0119): 60 fps asked of
/// a 30 fps collection is 30, and of a 60 fps one is 60.
#[test]
fn a_stream_runs_no_faster_than_the_base_rate() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let _frames = control.binary();
    act(&control, subscribe(1, Some(60), Vec::new())).expect("subscribed");
    assert_eq!(engine.preview_rates(), vec![30]);
    batch(
        &control,
        Batch::single(Edit::CanvasSetFrameRate { fps: 60 }),
    )
    .expect("60 fps");
    act(&control, subscribe(2, Some(60), Vec::new())).expect("subscribed");
    act(&control, subscribe(3, Some(15), Vec::new())).expect("subscribed");
    let mut rates = engine.preview_rates();
    rates.sort_unstable();
    assert_eq!(rates, vec![15, 30, 60]);
}

/// A scene stream in H.264 is drawn by the program stage too (ADR-0117 §6): the stage
/// opens for it with no output and draws the scene's own snapshot as an extra mix at
/// the stream's size, off program, and stops once the stream goes.
#[test]
fn the_program_stage_draws_an_h264_scene_stream() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        // A preview thread that drew would fail the stream.
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    assert!(!engine.stage_running());
    act(&control, subscribe_scene(2, "other")).expect("subscribed");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let mut pictures = Vec::new();
    while pictures.len() < 3 {
        let picture = frame(&mut frames);
        assert!(!picture.header.end, "the stream ended: {picture:?}");
        pictures.push(picture);
    }
    assert!(engine.stage_running(), "the scene stream holds the stage");
    for picture in &pictures {
        assert_eq!(picture.header.channel, 2);
        assert_eq!(picture.header.codec, Some(PreviewCodec::H264));
        assert_eq!((picture.header.width, picture.header.height), (640, 360));
    }
    assert!(pictures[0].header.keyframe);
    assert!(
        pictures
            .windows(2)
            .all(|pair| pair[0].header.pts_us < pair[1].header.pts_us),
        "frames out of order"
    );

    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 2 },
        },
    )
    .expect("unsubscribed");
    let deadline = Instant::now() + WAIT;
    while engine.stage_running() {
        assert!(Instant::now() < deadline, "the stage outlives the stream");
        thread::sleep(Duration::from_millis(10));
    }
    drop(ticking);
    pump.join().expect("pump");
}

/// Streams that show the same picture, the same scene or the program at one size and
/// rate, share one encoder session: three views of the program and one of a scene are
/// two encodes, not four. Each stream starts on a keyframe of its own asking, keeps its
/// own times, and goes on when the stream that opened the session leaves.
#[test]
fn streams_of_the_same_picture_share_one_encoder_session() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        // A preview thread that drew would fail the stream.
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    // Reads until each of `channels` has sent `each` more pictures, checking that
    // none ended and that each channel's times go forward.
    let mut last_pts: BTreeMap<u32, i64> = BTreeMap::new();
    let mut read = |frames: &mut BinaryStream, channels: &[u32], each: usize| {
        let mut got: BTreeMap<u32, Vec<BinaryFrame>> = BTreeMap::new();
        let deadline = Instant::now() + WAIT;
        while channels
            .iter()
            .any(|channel| got.get(channel).map_or(0, Vec::len) < each)
        {
            assert!(Instant::now() < deadline, "pictures missing: {got:?}");
            let picture = frame(frames);
            assert!(!picture.header.end, "a stream ended: {picture:?}");
            let channel = picture.header.channel;
            if let Some(before) = last_pts.insert(channel, picture.header.pts_us) {
                assert!(
                    before < picture.header.pts_us,
                    "channel {channel} went back"
                );
            }
            got.entry(channel).or_default().push(picture);
        }
        got
    };

    act(&control, subscribe(1, Some(30), Vec::new())).expect("the first view");
    let got = read(&mut frames, &[1], 2);
    assert!(got[&1][0].header.keyframe);
    assert_eq!(engine.preview_encodes_open(), 1);

    // Two more views of the program and one of a scene, while the first is mid-stream.
    act(&control, subscribe(2, Some(30), Vec::new())).expect("a second view");
    act(&control, subscribe(3, Some(30), Vec::new())).expect("a third view");
    act(&control, subscribe_scene(4, "other")).expect("a scene's view");
    let got = read(&mut frames, &[1, 2, 3, 4], 3);
    for channel in [2, 3, 4] {
        let first = &got[&channel][0].header;
        assert!(first.keyframe, "channel {channel} starts on a keyframe");
        assert_eq!(first.codec, Some(PreviewCodec::H264));
        assert_eq!((first.width, first.height), (640, 360));
    }
    assert_eq!(
        engine.preview_encodes_open(),
        2,
        "one session for the program's three views, one for the scene's"
    );

    // The stream that opened the program's session leaves: the others keep it.
    act(
        &control,
        Call::Action {
            action: Action::PreviewUnsubscribe { channel: 1 },
        },
    )
    .expect("unsubscribed");
    // Whatever channel 1 had queued is read past.
    read(&mut frames, &[2, 3], 6);
    assert_eq!(engine.preview_encodes_open(), 2);

    // A view at another rate is another picture, so another session.
    act(&control, subscribe(5, Some(15), Vec::new())).expect("a slower view");
    let got = read(&mut frames, &[5], 2);
    assert!(got[&5][0].header.keyframe);
    assert_eq!(engine.preview_encodes_open(), 3);

    for channel in [2, 3, 4, 5] {
        act(
            &control,
            Call::Action {
                action: Action::PreviewUnsubscribe { channel },
            },
        )
        .expect("unsubscribed");
    }
    let deadline = Instant::now() + WAIT;
    while engine.stage_running() {
        assert!(Instant::now() < deadline, "the stage outlives the streams");
        thread::sleep(Duration::from_millis(10));
    }
    drop(ticking);
    pump.join().expect("pump");
}

/// JPEG and PNG streams of the program and of a scene are drawn by the program stage
/// too (ADR-0117 §6): the stage reads each back, and the stream's own thread encodes
/// it, so the preview thread draws nothing.
#[test]
fn the_program_stage_draws_jpeg_and_png_streams() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        // A preview thread that drew would fail the stream.
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    let jpeg_scene = Call::Action {
        action: Action::PreviewSubscribe {
            channel: 5,
            max_width: None,
            max_height: None,
            fps: Some(30),
            codecs: vec![PreviewCodec::Jpeg],
            scene_id: Some(SceneId::new("other")),
            source: None,
            source_id: None,
        },
    };
    act(&control, jpeg_scene).expect("subscribed");
    act(&control, subscribe(6, Some(30), vec![PreviewCodec::Png])).expect("subscribed");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let (mut jpeg, mut png) = (None, None);
    while jpeg.is_none() || png.is_none() {
        let picture = frame(&mut frames);
        assert!(!picture.header.end, "a stream ended: {picture:?}");
        match picture.header.channel {
            5 => jpeg = Some(picture),
            _ => png = Some(picture),
        }
    }
    assert!(engine.stage_running(), "the streams hold the stage");
    let jpeg = jpeg.expect("a JPEG picture");
    assert_eq!(jpeg.header.codec, Some(PreviewCodec::Jpeg));
    assert!(jpeg.header.keyframe);
    assert_eq!((jpeg.header.width, jpeg.header.height), (640, 360));
    assert_eq!(decode(&jpeg.payload), (640, 360));
    let png = png.expect("a PNG picture");
    assert_eq!(png.header.codec, Some(PreviewCodec::Png));
    let decoder = png::Decoder::new(std::io::Cursor::new(&png.payload[..]));
    let reader = decoder.read_info().expect("a PNG");
    assert_eq!(
        (reader.info().width, reader.info().height),
        (u32::from(png.header.width), u32::from(png.header.height))
    );

    for channel in [5, 6] {
        act(
            &control,
            Call::Action {
                action: Action::PreviewUnsubscribe { channel },
            },
        )
        .expect("unsubscribed");
    }
    let deadline = Instant::now() + WAIT;
    while engine.stage_running() {
        assert!(Instant::now() < deadline, "the stage outlives the streams");
        thread::sleep(Duration::from_millis(10));
    }
    drop(ticking);
    pump.join().expect("pump");
}

/// A keyframe asked of a JPEG stream on the program stage brings a fresh picture of an
/// unchanged program at once, not at the next 2 s keyframe: the request is the stream's
/// sender's to take, not the hub's.
#[test]
fn a_staged_picture_stream_answers_a_keyframe_request_at_once() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(7, Some(30), vec![PreviewCodec::Jpeg])).expect("subscribed");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            // A frame every 150 ms, so the preview thread passes (every 33 ms) between
            // two: a pass that took the request would leave the next picture waiting
            // for the 2 s keyframe.
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(150));
            }
        })
    };
    let mut first = frame(&mut frames);
    assert_eq!(first.header.codec, Some(PreviewCodec::Jpeg));
    // Until the picture holds still: nothing new for a while.
    while let Next::Frame(later) = next(&mut frames, Duration::from_millis(500)) {
        first = later;
    }
    let asked = Instant::now();
    engine.ask_preview_keyframes();
    let again = match next(&mut frames, Duration::from_millis(1_000)) {
        Next::Frame(again) => again,
        other => panic!("no picture for the keyframe request: {other:?}"),
    };
    assert!(asked.elapsed() < KEYFRAME_EVERY / 2);
    assert!(again.header.keyframe && !again.header.end);
    assert!(again.header.pts_us > first.header.pts_us);
    drop(ticking);
    pump.join().expect("pump");
}

fn show(channel: u32, scene: Option<&str>) -> Call {
    Call::Action {
        action: Action::PreviewShow {
            channel,
            scene_id: scene.map(SceneId::new),
        },
    }
}

/// Waits until the stage's preview sessions are `want`, as (session, scene) with the
/// sessions numbered in the order `ids` first saw them, reading `frames` meanwhile so the
/// streams never stall. It keeps the frames it reads in `kept`, in order: on a slow
/// runner the keyframe a switch asks for can come before the sessions show it.
fn until_encodes(
    engine: &Engine,
    frames: &mut BinaryStream,
    want: &[Option<&str>],
    kept: &mut std::collections::VecDeque<BinaryFrame>,
) -> Vec<u64> {
    let deadline = Instant::now() + WAIT;
    loop {
        let shown = engine.preview_encodes_shown();
        let mut scenes: Vec<Option<String>> = shown
            .iter()
            .map(|(_, scene)| scene.as_ref().map(|s| s.as_str().to_owned()))
            .collect();
        scenes.sort();
        let mut wanted: Vec<Option<String>> = want.iter().map(|s| s.map(str::to_owned)).collect();
        wanted.sort();
        if scenes == wanted {
            return shown.into_iter().map(|(id, _)| id).collect();
        }
        assert!(
            Instant::now() < deadline,
            "the sessions show {scenes:?}, not {wanted:?}"
        );
        if let Next::Frame(frame) = next(frames, Duration::from_millis(20)) {
            kept.push_back(frame);
        }
    }
}

/// `preview.show` moves an open stream to another scene and back to the program on the
/// same channel: a stream that has its encoder session alone keeps it (no new session
/// opens, which is what makes a view's scene switch seamless), its next picture is a
/// keyframe, its times go on forward and it never ends. A stream whose new picture
/// another stream already encodes joins that session instead.
#[test]
fn preview_show_moves_a_stream_to_another_scene_on_its_encoder() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        // A preview thread that drew would fail the stream.
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let mut last_pts = i64::MIN;
    // The frames read while waiting for the sessions, which the next keyframe may be
    // among.
    let mut kept = std::collections::VecDeque::new();
    // The next keyframe on `channel` within the wait, checking that nothing ended and
    // the times go forward.
    let mut keyframe = |frames: &mut BinaryStream,
                        kept: &mut std::collections::VecDeque<BinaryFrame>,
                        channel: u32| {
        let deadline = Instant::now() + KEYFRAME_EVERY / 2;
        loop {
            assert!(
                Instant::now() < deadline,
                "no keyframe on channel {channel}"
            );
            let picture = kept.pop_front().unwrap_or_else(|| frame(frames));
            assert!(!picture.header.end, "a stream ended: {picture:?}");
            if picture.header.channel != channel {
                continue;
            }
            assert!(picture.header.pts_us > last_pts, "the times went back");
            last_pts = picture.header.pts_us;
            if picture.header.keyframe {
                return picture;
            }
        }
    };

    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    keyframe(&mut frames, &mut kept, 1);
    let program = until_encodes(&engine, &mut frames, &[None], &mut kept);

    // To a scene: the same session, now showing it, though something reading the open
    // sessions holds them meanwhile (#1807).
    let held = engine.hold_preview_encodes();
    act(&control, show(1, Some("other"))).expect("shown");
    let moved = until_encodes(&engine, &mut frames, &[Some("other")], &mut kept);
    drop(held);
    assert_eq!(moved, program, "the stream kept its encoder session");
    let first = keyframe(&mut frames, &mut kept, 1);
    assert_eq!(first.header.codec, Some(PreviewCodec::H264));
    // Showing what it shows changes nothing.
    act(&control, show(1, Some("other"))).expect("shown again");

    // Back to the program, still on the same session.
    act(&control, show(1, None)).expect("program");
    let back = until_encodes(&engine, &mut frames, &[None], &mut kept);
    assert_eq!(back, program, "the stream kept its encoder session");
    keyframe(&mut frames, &mut kept, 1);

    // A second view of the scene has its own session; the first view moving to that
    // scene joins it, and the program's session closes.
    act(&control, subscribe_scene(2, "other")).expect("a scene's view");
    until_encodes(&engine, &mut frames, &[None, Some("other")], &mut kept);
    act(&control, show(1, Some("other"))).expect("joins");
    until_encodes(&engine, &mut frames, &[Some("other")], &mut kept);
    keyframe(&mut frames, &mut kept, 1);

    for channel in [1, 2] {
        act(
            &control,
            Call::Action {
                action: Action::PreviewUnsubscribe { channel },
            },
        )
        .expect("unsubscribed");
    }
    let deadline = Instant::now() + WAIT;
    while engine.stage_running() {
        assert!(Instant::now() < deadline, "the stage outlives the streams");
        thread::sleep(Duration::from_millis(10));
    }
    drop(ticking);
    pump.join().expect("pump");
}

/// On the preview thread's own streams (an engine without a program stage), a
/// stream shown another scene goes on, its next picture a keyframe.
#[test]
fn preview_show_moves_a_hub_stream_to_another_scene() {
    let engine = with_h264();
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(vec![create("main"), create("other")])).expect("scenes");
    act(&control, subscribe(1, Some(30), Vec::new())).expect("subscribed");
    let first = frame(&mut frames);
    assert!(first.header.keyframe);
    // Until the picture holds still.
    while let Next::Frame(later) = next(&mut frames, Duration::from_millis(300)) {
        assert!(!later.header.end);
    }
    act(&control, show(1, Some("other"))).expect("shown");
    let asked = Instant::now();
    let again = frame(&mut frames);
    assert!(asked.elapsed() < KEYFRAME_EVERY / 2);
    assert_eq!(again.header.channel, 1);
    assert!(again.header.keyframe && !again.header.end);
    assert!(again.header.pts_us > first.header.pts_us);
}

/// `preview.request_keyframe` gets a still stream a keyframe at once, rather than at its next
/// regular one, and succeeds for a channel not open.
#[test]
fn preview_keyframe_asks_for_a_keyframe_at_once() {
    let engine = with_h264();
    let control = connected(&engine);
    let mut frames = control.binary();
    act(&control, subscribe(3, Some(30), Vec::new())).expect("subscribed");
    let first = frame(&mut frames);
    while let Next::Frame(later) = next(&mut frames, Duration::from_millis(300)) {
        assert!(!later.header.end);
    }
    let keyframe = |channel| Call::Action {
        action: Action::PreviewRequestKeyframe { channel },
    };
    act(&control, keyframe(3)).expect("asked");
    let asked = Instant::now();
    let again = frame(&mut frames);
    assert!(asked.elapsed() < KEYFRAME_EVERY / 2);
    assert!(again.header.keyframe && !again.header.end);
    assert!(again.header.pts_us > first.header.pts_us);
    act(&control, keyframe(9)).expect("not open succeeds");
}

/// `preview.show` names what it can't do: a channel not open, a scene the collection
/// doesn't have, and a stream of a source.
#[test]
fn preview_show_is_checked() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let _frames = control.binary();
    batch(&control, edits(vec![create("main"), webcam()])).expect("scene");
    let field = |error: ControlError| match error {
        ControlError::Protocol(WireError {
            error: ProtocolError::InvalidArgument { field, .. },
            ..
        }) => field,
        other => panic!("expected invalid_argument, got {other:?}"),
    };
    let closed = act(&control, show(1, None)).expect_err("not open");
    assert_eq!(field(closed), "channel");
    act(&control, subscribe(1, Some(1), Vec::new())).expect("subscribed");
    let missing = act(&control, show(1, Some("nope"))).expect_err("no such scene");
    assert_eq!(code(&missing), Some("not_found"));
    act(&control, subscribe_source(2, "webcam")).expect("a source's stream");
    let source = act(&control, show(2, Some("main"))).expect_err("a source's stream");
    assert_eq!(field(source), "channel");
}

fn set_view(channel: u32, view: Option<SceneCamera>) -> Call {
    Call::Action {
        action: Action::PreviewSetView { channel, view },
    }
}

/// A 3D scene `main` and a scene `other`.
fn cameras() -> Vec<Edit> {
    vec![
        create("main"),
        create("other"),
        Edit::SceneSetCamera {
            scene_id: SceneId::new("main"),
            camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
        },
    ]
}

/// An editor's view (`preview.set_view`, ADR-0267): a scene stream the program stage
/// draws moves to the preview thread, which draws the scene with the view; the view
/// goes with `preview.show`, and a stream with none goes back to the stage.
#[test]
fn an_editors_view_is_drawn_by_the_preview_thread() {
    let clock = FakeClock::new(jstream_media::Timebase::MICROS);
    let (seen_tx, seen) = mpsc::channel();
    let draw: OpenPreviewDraw = Arc::new(move || {
        let seen = seen_tx.clone();
        let draw: PreviewDraw = Box::new(
            move |_, _: &Shot, live: &LiveParams, _: &dyn Captures, size, _, out, _| {
                let _ = seen.send(live.view().cloned());
                out.clear();
                out.resize(size.width() as usize * size.height() as usize * 4, 0);
                Ok(())
            },
        );
        Ok(draw)
    });
    let engine = Engine::new()
        .with_backends(fake::backends(&clock).expect("fake backends"))
        .with_cpu_compositor()
        .with_preview_draw(draw);
    let control = connected(&engine);
    let mut frames = control.binary();
    batch(&control, edits(cameras())).expect("scenes");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    act(&control, subscribe_scene(2, "main")).expect("subscribed");
    for _ in 0..3 {
        assert!(!frame(&mut frames).header.end);
    }
    assert!(engine.stage_running(), "the stage draws the scene");
    assert!(seen.try_recv().is_err(), "the preview thread drew it");

    let view = SceneCamera {
        position: Vec3::new(-400.0, 100.0, 900.0).expect("finite"),
        ..SceneCamera::framing(Canvas::DEFAULT)
    };
    act(&control, set_view(2, Some(view))).expect("a view");
    let deadline = Instant::now() + WAIT;
    loop {
        let drawn = seen
            .recv_timeout(WAIT)
            .expect("the preview thread draws it");
        if drawn == Some((SceneId::new("main"), view)) {
            break;
        }
        assert!(Instant::now() < deadline, "never drawn with the view");
    }
    act(&control, set_view(2, Some(view))).expect("the same view again");

    // Another scene is seen through its own camera: the view went with the move.
    act(&control, show(2, Some("other"))).expect("shown");
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        match seen.recv_timeout(Duration::from_millis(300)) {
            Ok(Some(_)) => {}
            Ok(None) => panic!("the preview thread drew a stream without a view"),
            Err(_) => break,
        }
    }
    while seen.try_recv().is_ok() {}
    for _ in 0..3 {
        assert!(!frame(&mut frames).header.end);
    }
    assert!(seen.try_recv().is_err(), "the stage draws it again");
    drop(ticking);
    pump.join().expect("pump");
}

/// `preview.set_view` names what it can't do: a channel not open, a stream of the
/// program or of a source, and a camera `scene.set_camera` would refuse. Omitted, it
/// goes back to the scene's camera.
#[test]
fn preview_set_view_is_checked() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let _frames = control.binary();
    let mut scenes = cameras();
    scenes.push(webcam());
    batch(&control, edits(scenes)).expect("scenes");
    let field = |error: ControlError| match error {
        ControlError::Protocol(WireError {
            error: ProtocolError::InvalidArgument { field, .. },
            ..
        }) => field,
        other => panic!("expected invalid_argument, got {other:?}"),
    };
    let view = SceneCamera::framing(Canvas::DEFAULT);
    let closed = act(&control, set_view(1, Some(view))).expect_err("not open");
    assert_eq!(field(closed), "channel");
    act(&control, subscribe(1, Some(1), Vec::new())).expect("the program's stream");
    let program = act(&control, set_view(1, Some(view))).expect_err("the program");
    assert_eq!(field(program), "channel");
    act(&control, subscribe_source(2, "webcam")).expect("a source's stream");
    let source = act(&control, set_view(2, Some(view))).expect_err("a source");
    assert_eq!(field(source), "channel");
    act(&control, subscribe_scene(3, "main")).expect("a scene's stream");
    let wide = SceneCamera {
        fov_deg: Finite32::new(200.0).expect("finite"),
        ..view
    };
    let refused = act(&control, set_view(3, Some(wide))).expect_err("too wide");
    assert_eq!(field(refused), "view");
    act(&control, set_view(3, Some(view))).expect("a view");
    act(&control, set_view(3, None)).expect("the scene's own camera");
}
