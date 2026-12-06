//! Live sources (C1b, C3): the engine builds a `jstream-sources` source for each source
//! in the collection, rebuilds it when its settings change, drops it when the source is
//! deleted, and the program mix shows its frames, advancing animations on the clock, or
//! what the pipeline captures for it.

use super::{add, batch, block_on, connected, create, drain, edits};
use crate::Engine;
use jstream_control::Control;
use jstream_media::{FrameSize, Timebase};
use jstream_platform::fake::{FakeClip, FakeClock, FakeMediaDecoders};
use jstream_protocol::{
    Action, AssetRoot, Batch, Call, Edit, Event, ItemId, PixelSize, Reference, SceneId, Settings,
    SourceId, SourceKind, TimelineCue, TimelineId, TimelineInfo, TimelineLoop,
};
use jstream_sources::{CaptureSpec, DeviceFormatWant};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Pillow's 4x4 animated WebP from `jstream-sources`' tests: red for 100 ms, green for
/// 200 ms, then blue at alpha 128 for 300 ms, twice.
const ANIMATED: &[u8] = include_bytes!("../../../jstream-sources/tests/data/anim.webp");

fn settings(pairs: &[(&str, Value)]) -> Settings {
    Settings(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
    )
}

fn source(id: &str, kind: &str, settings: Settings) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin { kind: kind.into() },
        settings,
        duplicated_from: None,
    }
}

fn color(hex: &str) -> Settings {
    settings(&[
        ("color", json!(hex)),
        ("width", json!(2)),
        ("height", json!(2)),
    ])
}

/// The first pixel the published program mix shows for `id`, once every build is done.
fn shown(engine: &Engine, id: &str) -> Option<[u8; 4]> {
    assert!(engine.settle_sources(), "the sources were built in time");
    engine
        .render_hub()
        .load()
        .shot()
        .frame(&SourceId::new(id))
        .and_then(|frame| frame.first_pixel())
}

#[test]
fn a_colour_source_is_built_rebuilt_and_dropped() {
    let engine = Engine::new();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("fill", "color", color("#ff8000ff")),
            add("a", "i1", "fill"),
        ]),
    )
    .expect("created");
    assert_eq!(shown(&engine, "fill"), Some([0xff, 0x80, 0x00, 0xff]));

    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("fill"),
            patch: settings(&[("color", json!("#10203040"))]),
        }),
    )
    .expect("changed");
    assert_eq!(
        shown(&engine, "fill"),
        Some([0x10, 0x20, 0x30, 0x40]),
        "a settings change rebuilds the source"
    );

    batch(
        &control,
        Batch::single(Edit::ItemRemove {
            item_id: jstream_protocol::ItemId::new("i1"),
        }),
    )
    .expect("removed");
    assert_eq!(
        shown(&engine, "fill"),
        None,
        "a source no item places is not drawn"
    );
    batch(
        &control,
        Batch::single(Edit::SourceDelete {
            source_id: SourceId::new("fill"),
        }),
    )
    .expect("deleted");
    assert_eq!(shown(&engine, "fill"), None);
}

#[test]
fn a_stored_frame_wins_over_the_live_source() {
    let engine = Engine::new();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("fill", "color", color("#ff0000ff")),
            add("a", "i1", "fill"),
        ]),
    )
    .expect("created");
    assert_eq!(shown(&engine, "fill"), Some([0xff, 0, 0, 0xff]));
    engine
        .set_source_frame(&SourceId::new("fill"), 1, 1, &[1, 2, 3, 4])
        .expect("a frame");
    assert_eq!(shown(&engine, "fill"), Some([1, 2, 3, 4]));
}

#[test]
fn a_text_source_is_built_and_rebuilt() {
    let engine = Engine::new();
    let control = connected(&engine);
    let text = |background: &str| {
        settings(&[
            ("text", json!("Hi")),
            ("background", json!(background)),
            ("padding", json!(4)),
        ])
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("caption", "text", text("#00ff00ff")),
            add("a", "i1", "caption"),
        ]),
    )
    .expect("created");
    // The top left corner is padding, so it shows the background.
    assert_eq!(shown(&engine, "caption"), Some([0, 0xff, 0, 0xff]));

    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("caption"),
            patch: settings(&[("background", json!("#0000ffff"))]),
        }),
    )
    .expect("changed");
    assert_eq!(shown(&engine, "caption"), Some([0, 0, 0xff, 0xff]));
}

/// A text item shown enlarged has its source drawn again with more pixels for the same
/// size, so it stays sharp, and drawn at its own size again when it is not enlarged.
/// The density goes up in quarter steps of a doubling.
#[test]
fn an_enlarged_text_item_draws_its_source_at_a_density() {
    use jstream_protocol::{Finite32, ItemGeometry, ItemTransform, Size, Vec2};
    let engine = Engine::new();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("caption", "text", settings(&[("text", json!("Hi"))])),
            add("a", "i1", "caption"),
        ]),
    )
    .expect("created");
    let sizes = || {
        assert!(engine.settle_sources(), "the sources were built in time");
        engine
            .render_hub()
            .load()
            .shot()
            .frame(&SourceId::new("caption"))
            .map(|frame| frame.sizes())
            .expect("the caption is shown")
    };
    let (pixels, extent) = sizes();
    assert_eq!(pixels, extent, "at its own size");
    let scaled = |scale: f32| Edit::ItemSetTransform {
        item_id: ItemId::new("i1"),
        scene_id: None,
        transform: ItemTransform {
            position: Vec2::new(0.0, 0.0).expect("finite"),
            scale: Vec2::new(scale, scale).expect("finite"),
            rotation_deg: Finite32::new(0.0).expect("finite"),
        },
    };

    batch(&control, Batch::single(scaled(2.0))).expect("scaled");
    assert_eq!(
        sizes(),
        ([extent[0] * 2, extent[1] * 2], extent),
        "twice as many pixels each way, placed at the same size"
    );

    // A box three times its size: the next quarter step up is 2^(7/4).
    let [w, h] = extent.map(|side| side as f32 * 3.0);
    batch(
        &control,
        Batch::single(Edit::ItemSetGeometry {
            item_id: ItemId::new("i1"),
            scene_id: None,
            geometry: ItemGeometry {
                size: Size::try_new(w, h).expect("positive"),
                ..ItemGeometry::covering_canvas(1920, 1080).expect("positive")
            },
        }),
    )
    .expect("boxed");
    let step = 2f32.powf(7.0 / 4.0);
    assert_eq!(
        sizes(),
        (
            extent.map(|side| (side as f32 * step).ceil() as u32),
            extent
        )
    );

    batch(&control, Batch::single(scaled(1.0))).expect("back to its size");
    assert_eq!(sizes(), (extent, extent), "at its own size again");
}

/// #1168: a text source shown only through a legacy scale of `1e35` whose size overflows
/// `f32` stays at its own size. The item draws nothing, so it is not rebuilt at
/// `MAX_DENSITY`.
#[test]
fn a_legacy_scale_that_draws_nothing_leaves_the_text_at_its_own_size() {
    use jstream_protocol::{Finite32, ItemTransform, Vec2};
    let engine = Engine::new();
    let control = connected(&engine);
    // Sixteen M's at 200px of letter spacing: wider than `f32::MAX / 1e35`, so the
    // scale's product overflows, and still under half of 8192, so a density of 2 would
    // fit. A wider frame would stay at its own size anyway, and a narrower one would
    // still draw.
    let wide = "M".repeat(16);
    batch(
        &control,
        edits(vec![
            create("a"),
            source(
                "caption",
                "text",
                settings(&[("text", json!(wide)), ("letter_spacing", json!(200.0))]),
            ),
            add("a", "i1", "caption"),
        ]),
    )
    .expect("created");
    let sizes = || {
        assert!(engine.settle_sources(), "the sources were built in time");
        engine
            .render_hub()
            .load()
            .shot()
            .frame(&SourceId::new("caption"))
            .map(|frame| frame.sizes())
            .expect("the caption is shown")
    };
    let (pixels, extent) = sizes();
    assert_eq!(pixels, extent, "at its own size");
    assert!(
        !(extent[0] as f32 * 1e35).is_finite(),
        "the text must be wide enough that a 1e35 scale overflows, got {extent:?}"
    );
    assert!(
        extent[0] <= 4095 && extent[1] <= 4095,
        "a density of 2 must still fit, or the source would stay at its own size anyway: {extent:?}"
    );

    batch(
        &control,
        Batch::single(Edit::ItemSetTransform {
            item_id: ItemId::new("i1"),
            scene_id: None,
            transform: ItemTransform {
                position: Vec2::new(0.0, 0.0).expect("finite"),
                scale: Vec2::new(1e35, 1.0).expect("finite"),
                rotation_deg: Finite32::new(0.0).expect("finite"),
            },
        }),
    )
    .expect("scaled");
    assert_eq!(
        sizes(),
        (extent, extent),
        "an item that draws nothing is not magnified"
    );
}

/// A `timer`'s settings as the graph completes them: its kind's defaults under `patch`.
fn timer_settings(patch: &Settings) -> Settings {
    let registry = jstream_sources::Registry::builtin();
    let mut full = Settings(
        registry
            .descriptor("timer")
            .expect("the timer kind")
            .params
            .iter()
            .map(|p| (p.id.clone(), p.default.clone()))
            .collect(),
    );
    full.0.extend(patch.0.clone());
    full
}

/// What a `timer` built from `patch` draws `at_ms` after its time zero, at `density`.
fn timer_frame(patch: &Settings, density: f32, at_ms: i64) -> Vec<u8> {
    let at = jstream_media::MediaTime::new(at_ms, Timebase::MILLIS);
    let mut timer = jstream_sources::Registry::builtin()
        .create(
            "timer",
            &timer_settings(patch),
            &jstream_sources::Context::default(),
        )
        .expect("a timer");
    timer.set_density(density);
    timer.painter().expect("a painter").paint(at);
    let video = timer.frame(at).expect("a frame");
    crate::snapshot::Frame::from_video(video, 0)
        .expect("RGBA")
        .pixels()
}

/// What the program mix shows for the timer `t`, once every build is done.
fn timer_shown(engine: &Engine) -> Vec<u8> {
    assert!(engine.settle_sources(), "the sources were built in time");
    engine
        .render_hub()
        .load()
        .shot()
        .frame(&SourceId::new("t"))
        .map(|frame| frame.pixels())
        .expect("the timer is shown")
}

/// Waits for the sources thread to paint the timer `t` as `want`.
fn timer_reaches(engine: &Engine, want: &[u8], what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while timer_shown(engine) != want {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// #1027: the engine builds a source again for every settings change and every new
/// density, and a `timer` built again for its look or for a resized item keeps counting
/// from its time zero, painted for that time before its first plan shows it. A change
/// of its `mode` or `duration` starts it again.
#[test]
fn a_timer_keeps_counting_through_a_style_change_and_a_density() {
    use jstream_protocol::{Finite32, ItemTransform, Vec2};
    let engine = Engine::new();
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let white = settings(&[("mode", json!("stopwatch")), ("color", json!("#ffffffff"))]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("t", "timer", white.clone()),
            add("a", "i1", "t"),
        ]),
    )
    .expect("created");
    assert_eq!(timer_shown(&engine), timer_frame(&white, 1.0, 0), "00:00");

    clock.advance(3_000);
    timer_reaches(&engine, &timer_frame(&white, 1.0, 3_000), "00:03");

    let red = settings(&[("mode", json!("stopwatch")), ("color", json!("#ff0000ff"))]);
    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("t"),
            patch: settings(&[("color", json!("#ff0000ff"))]),
        }),
    )
    .expect("restyled");
    assert_ne!(timer_frame(&red, 1.0, 3_000), timer_frame(&red, 1.0, 0));
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&red, 1.0, 3_000),
        "still 00:03 in red, from its first plan"
    );

    batch(
        &control,
        Batch::single(Edit::ItemSetTransform {
            item_id: ItemId::new("i1"),
            scene_id: None,
            transform: ItemTransform {
                position: Vec2::new(0.0, 0.0).expect("finite"),
                scale: Vec2::new(2.0, 2.0).expect("finite"),
                rotation_deg: Finite32::new(0.0).expect("finite"),
            },
        }),
    )
    .expect("scaled");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&red, 2.0, 3_000),
        "still 00:03, drawn at twice the pixels"
    );

    clock.advance(2_000);
    timer_reaches(&engine, &timer_frame(&red, 2.0, 5_000), "00:05");

    let countdown = settings(&[("mode", json!("countdown")), ("color", json!("#ff0000ff"))]);
    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("t"),
            patch: settings(&[("mode", json!("countdown"))]),
        }),
    )
    .expect("a countdown");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&countdown, 2.0, 0),
        "a new mode starts again: 05:00"
    );
}

/// #1040: changing a `timer`'s `restart` counter starts its count again from the start,
/// at the same mode and duration, in one edit.
#[test]
fn a_timer_restarts_when_its_restart_counter_changes() {
    let engine = Engine::new();
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let countdown = settings(&[("duration", json!(60))]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("t", "timer", countdown.clone()),
            add("a", "i1", "t"),
        ]),
    )
    .expect("created");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&countdown, 1.0, 0),
        "01:00"
    );
    clock.advance(10_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 10_000), "00:50");

    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("t"),
            patch: settings(&[("restart", json!(1))]),
        }),
    )
    .expect("restarted");
    let restarted = settings(&[("duration", json!(60)), ("restart", json!(1))]);
    assert_eq!(
        timer_frame(&restarted, 1.0, 0),
        timer_frame(&countdown, 1.0, 0)
    );
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&restarted, 1.0, 0),
        "01:00 again"
    );
    clock.advance(3_000);
    timer_reaches(&engine, &timer_frame(&restarted, 1.0, 3_000), "00:57");
}

/// A countdown `t` of 60 s on scene `a`, with an empty scene `b`, and `a` on program.
fn a_countdown_on_a() -> (Engine, FakeClock, crate::InProcessControl, Settings) {
    let engine = Engine::new();
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let countdown = settings(&[("duration", json!(60))]);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            source("t", "timer", countdown.clone()),
            add("a", "i1", "t"),
        ]),
    )
    .expect("created");
    block_on(control.call(super::switch_call("a"))).expect("a on program");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&countdown, 1.0, 0),
        "01:00"
    );
    (engine, clock, control, countdown)
}

/// A countdown starts again each time its scene goes on program, and a
/// rebuild for its look after that keeps the new count.
#[test]
fn a_timer_starts_again_when_its_scene_goes_on_program() {
    let (engine, clock, control, countdown) = a_countdown_on_a();
    clock.advance(10_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 10_000), "00:50");

    block_on(control.call(super::switch_call("b"))).expect("b on program");
    clock.advance(20_000);
    block_on(control.call(super::switch_call("a"))).expect("a on program again");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&countdown, 1.0, 0),
        "01:00 again, from its first plan"
    );
    clock.advance(3_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 3_000), "00:57");

    let red = settings(&[("duration", json!(60)), ("color", json!("#ff0000ff"))]);
    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("t"),
            patch: settings(&[("color", json!("#ff0000ff"))]),
        }),
    )
    .expect("restyled");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&red, 1.0, 3_000),
        "still 00:57, in red"
    );
}

/// A countdown the program shows through a switch, on both scenes, keeps
/// counting: only being shown again starts it again.
#[test]
fn a_timer_on_both_scenes_keeps_counting_through_a_switch() {
    let (engine, clock, control, countdown) = a_countdown_on_a();
    batch(&control, edits(vec![add("b", "i2", "t")])).expect("on b too");
    clock.advance(10_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 10_000), "00:50");
    block_on(control.call(super::switch_call("b"))).expect("b on program");
    clock.advance(2_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 12_000), "00:48");
}

/// A timer on the internal show scene: a countdown on it is planned
/// with the program mix, so it keeps counting through a program switch and starts again
/// when its item is shown again.
#[test]
fn a_timer_on_the_show_scene_starts_again_when_its_item_is_shown() {
    let engine = Engine::new();
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let countdown = settings(&[("duration", json!(60))]);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            create("show"),
            source("t", "timer", countdown.clone()),
            add("show", "i1", "t"),
        ]),
    )
    .expect("created");
    assert!(engine.set_show_scene(Some(SceneId::new("show"))));
    block_on(control.call(super::switch_call("a"))).expect("a on program");
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&countdown, 1.0, 0),
        "01:00 over program"
    );
    clock.advance(10_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 10_000), "00:50");

    block_on(control.call(super::switch_call("b"))).expect("b on program");
    clock.advance(2_000);
    timer_reaches(
        &engine,
        &timer_frame(&countdown, 1.0, 12_000),
        "00:48: still shown through the switch",
    );

    visible(&control, false);
    clock.advance(20_000);
    visible(&control, true);
    assert_eq!(
        timer_shown(&engine),
        timer_frame(&countdown, 1.0, 0),
        "01:00 again once shown again"
    );
}

/// `source.restart` starts a countdown on program again, and `source.seek`
/// counts it on from a point.
#[test]
fn source_restart_and_seek_start_a_timer_again() {
    let (engine, clock, control, countdown) = a_countdown_on_a();
    clock.advance(10_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 10_000), "00:50");

    let act = |action: Action| {
        block_on(control.call(Call::Action { action })).expect("the action");
    };
    act(Action::SourceRestart {
        source_id: SourceId::new("t"),
    });
    timer_reaches(
        &engine,
        &timer_frame(&countdown, 1.0, 0),
        "01:00 after a restart",
    );
    clock.advance(2_000);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 2_000), "00:58");

    act(Action::SourceSeek {
        source_id: SourceId::new("t"),
        at_ms: 30_000,
    });
    timer_reaches(
        &engine,
        &timer_frame(&countdown, 1.0, 30_000),
        "00:30 after a seek",
    );
    // Past the frame its change is woken on.
    clock.advance(1_500);
    timer_reaches(&engine, &timer_frame(&countdown, 1.0, 31_500), "00:29");
}

/// A `display` or `window` source shows what the pipeline captures for its target:
/// the primary display by default, the one its `target` names otherwise. Sources that
/// capture the same thing share one capture, and a window source with no window chosen
/// captures nothing.
#[test]
fn capture_sources_capture_their_targets() {
    let engine = Engine::new();
    let control = connected(&engine);
    let target = |id: &str| settings(&[("target", json!(id))]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("screen", "display", Settings::new()),
            source("again", "display", Settings::new()),
            source("second", "display", target("monitor:2")),
            source("editor", "window", target("hwnd:0x2a")),
            source("unset", "window", Settings::new()),
            source("cam", "webcam", Settings::new()),
            source(
                "card",
                "webcam",
                settings(&[("device", json!("fake-capture-card-0"))]),
            ),
            add("a", "i6", "cam"),
            add("a", "i7", "card"),
            add("a", "i1", "screen"),
            add("a", "i2", "again"),
            add("a", "i3", "second"),
            add("a", "i4", "editor"),
            add("a", "i5", "unset"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the sources were built in time");
    let keys = |engine: &Engine| engine.render_hub().load().shot().captures().clone();
    let captures = |engine: &Engine| {
        keys(engine)
            .into_iter()
            .map(|key| key.spec)
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        captures(&engine),
        BTreeSet::from([
            CaptureSpec::Display(None),
            CaptureSpec::Display(Some("monitor:2".into())),
            CaptureSpec::Window(Some("hwnd:0x2a".into())),
            CaptureSpec::Device(
                None,
                DeviceFormatWant {
                    canvas_fps: Some(30),
                    ..DeviceFormatWant::default()
                }
            ),
            CaptureSpec::Device(
                Some("fake-capture-card-0".into()),
                DeviceFormatWant {
                    canvas_fps: Some(30),
                    ..DeviceFormatWant::default()
                }
            ),
        ])
    );
    // Each source has a capture of its own, so a backend that keeps a grant per source
    // keeps them apart: `screen` and `again` show the same display through two.
    let sources: BTreeSet<_> = keys(&engine)
        .into_iter()
        .filter_map(|key| key.source.map(|id| id.as_str().to_owned()))
        .collect();
    assert_eq!(
        sources,
        BTreeSet::from(["again", "editor", "screen", "second"].map(String::from))
    );
    assert_eq!(shown(&engine, "screen"), None, "no frame of its own");

    batch(
        &control,
        edits(vec![Edit::SourceSetSettings {
            source_id: SourceId::new("editor"),
            patch: target("hwnd:0x2b"),
        }]),
    )
    .expect("retargeted");
    assert!(engine.settle_sources(), "the sources were built in time");
    assert!(
        captures(&engine).contains(&CaptureSpec::Window(Some("hwnd:0x2b".into()))),
        "a new target is a new capture"
    );
}

/// A new, empty directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "jstream-core-sources-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// Which channel of the image's first pixel is lit, and its alpha. The lossless frames
/// come back with a channel a step off (255 as 254), so the test reads the dominant one.
fn colour(engine: &Engine) -> (usize, u8) {
    let pixel = shown(engine, "gif").expect("a frame");
    let lit = (0..3).max_by_key(|&c| pixel[c]).expect("three channels");
    (lit, pixel[3])
}

#[test]
fn an_animated_image_advances_on_the_clock() {
    let dir = temp_dir("animated");
    fs::write(dir.join("anim.webp"), ANIMATED).expect("the image");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "anim.webp".into(),
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("gif", "image", settings(&[("file", file.to_value())])),
            add("a", "i1", "gif"),
        ]),
    )
    .expect("created");
    assert_eq!(colour(&engine), (0, 0xff), "red first");

    clock.advance(99);
    engine.replan();
    assert_eq!(colour(&engine), (0, 0xff), "still red");
    clock.advance(1);
    engine.replan();
    assert_eq!(colour(&engine), (1, 0xff), "green at 100 ms");
    // Past both plays (2 x 600 ms), the last frame stays.
    clock.advance(2_000);
    engine.replan();
    assert_eq!(colour(&engine), (2, 128), "blue at alpha 128");
    let _ = fs::remove_dir_all(dir);
}

/// #224: a re-plan timed on the old clock must not hold an animation back on the new one.
#[test]
fn an_animation_keeps_advancing_after_a_clock_swap() {
    let dir = temp_dir("clock-swap");
    fs::write(dir.join("anim.webp"), ANIMATED).expect("the image");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    // The old clock is far ahead, so its next frame is due long after the new clock's
    // zero.
    let old = FakeClock::new(Timebase::MILLIS);
    old.advance(1_000_000);
    engine.set_source_clock(Arc::new(old));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "anim.webp".into(),
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("gif", "image", settings(&[("file", file.to_value())])),
            add("a", "i1", "gif"),
        ]),
    )
    .expect("created");
    assert_eq!(colour(&engine), (0, 0xff), "red first");

    let new = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(new.clone()));
    new.advance(100);
    // Only the sources' own thread re-plans here; it checks the clock at least once a
    // second.
    let deadline = Instant::now() + Duration::from_secs(10);
    while colour(&engine) != (1, 0xff) {
        assert!(
            Instant::now() < deadline,
            "green at 100 ms on the new clock"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_missing_file_shows_nothing() {
    let dir = temp_dir("missing");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "nowhere.png".into(),
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("pic", "image", settings(&[("file", file.to_value())])),
            add("a", "i1", "pic"),
        ]),
    )
    .expect("an asset that doesn't exist yet is accepted");
    assert_eq!(shown(&engine, "pic"), None);
    let _ = fs::remove_dir_all(dir);
}

/// Waits until the sources thread, on its own, makes the program mix show `want`. The
/// thread re-reads a clock that is not wall time at least once a second, so the deadline
/// leaves room for a loaded machine.
fn shows_by_itself(engine: &Engine, want: (usize, u8)) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while colour(engine) != want {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    true
}

#[test]
fn the_sources_thread_advances_an_animation_by_itself() {
    let dir = temp_dir("by-itself");
    fs::write(dir.join("anim.webp"), ANIMATED).expect("the image");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    // Time moves only when the test moves it, so each frame stays shown until the test
    // has seen it, however slow the machine (#293).
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "anim.webp".into(),
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("gif", "image", settings(&[("file", file.to_value())])),
            add("a", "i1", "gif"),
        ]),
    )
    .expect("created");
    assert_eq!(colour(&engine), (0, 0xff), "red first");
    let plans = engine.plans();
    // The thread steps it when each frame is due, on the frame grid: green is due at
    // 100 ms, a tick falls at 132 ms (33 ms frames), and the thread wakes a quarter
    // frame before (#1138). It hands each frame over through the frame slot, with no
    // plan. No call touches the engine meanwhile.
    clock.advance(124);
    assert!(
        shows_by_itself(&engine, (1, 0xff)),
        "green before the 132 ms tick"
    );
    // Past both plays (2 x 600 ms), the last frame stays.
    clock.advance(2_000);
    assert!(shows_by_itself(&engine, (2, 128)), "blue at alpha 128");
    assert_eq!(engine.plans(), plans, "and never re-planned for it");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_waveform_source_is_painted_by_the_sources_thread() {
    let engine = Engine::new();
    let control = connected(&engine);
    // One column, three rows: silence lights the middle row, full scale the top one.
    batch(
        &control,
        edits(vec![
            create("a"),
            source(
                "wave",
                "waveform",
                settings(&[
                    ("width", json!(1)),
                    ("height", json!(3)),
                    ("color", json!("#ff0000")),
                    ("background", json!("#0000ff")),
                ]),
            ),
            add("a", "i1", "wave"),
        ]),
    )
    .expect("created");
    assert_eq!(shown(&engine, "wave"), Some([0, 0, 0xff, 0xff]), "silence");
    // The program mix's audio arrives: the thread paints it on its own, off the lock.
    let scope = engine.audio_scope();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && shown(&engine, "wave") != Some([0xff, 0, 0, 0xff]) {
        scope.push(48_000, &[1.0; 960]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        shown(&engine, "wave"),
        Some([0xff, 0, 0, 0xff]),
        "full scale"
    );
}

/// A painted source's new frames reach the picture through its frame slot, with no
/// re-plan: the waveform keeps changing while the plans stand.
#[test]
fn a_painted_frame_of_the_same_size_needs_no_plan() {
    let engine = Engine::new();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source(
                "wave",
                "waveform",
                settings(&[
                    ("width", json!(1)),
                    ("height", json!(3)),
                    ("color", json!("#ff0000")),
                    ("background", json!("#0000ff")),
                ]),
            ),
            add("a", "i1", "wave"),
        ]),
    )
    .expect("created");
    assert_eq!(shown(&engine, "wave"), Some([0, 0, 0xff, 0xff]), "silence");
    let plans = engine.plans();
    let painted = engine.paints("wave");
    let scope = engine.audio_scope();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && (shown(&engine, "wave") != Some([0xff, 0, 0, 0xff])
            || engine.paints("wave") < painted + 5)
    {
        scope.push(48_000, &[1.0; 960]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        shown(&engine, "wave"),
        Some([0xff, 0, 0, 0xff]),
        "full scale"
    );
    assert!(engine.paints("wave") >= painted + 5, "painted on its own");
    assert_eq!(engine.plans(), plans, "and never re-planned for it");
}

/// A scope no mix draws is not painted while the program re-plans for another source,
/// and is painted for the current time once a scene that shows it goes on program.
#[test]
fn a_waveform_no_mix_draws_is_not_painted() {
    let engine = Engine::new();
    let control = connected(&engine);
    let wave = |id: &str| {
        source(
            id,
            "waveform",
            settings(&[
                ("width", json!(1)),
                ("height", json!(3)),
                ("color", json!("#ff0000")),
                ("background", json!("#0000ff")),
            ]),
        )
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            wave("on"),
            add("a", "i1", "on"),
            create("b"),
            wave("off"),
            add("b", "i2", "off"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "built");
    // Sound keeps the program's waveform moving, so the thread re-plans every tick.
    let scope = engine.audio_scope();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && engine.paints("on") < 10 {
        scope.push(48_000, &[1.0; 960]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(engine.paints("on") >= 10, "the shown waveform is painted");
    let before = engine.paints("off");
    for _ in 0..20 {
        scope.push(48_000, &[1.0; 960]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        engine.paints("off") <= before + 1,
        "the waveform on scene b is not painted while b isn't drawn"
    );
    super::block_on(control.call(super::switch_call("b"))).expect("switched");
    assert!(
        engine.paints("off") > before,
        "painted once b is on program"
    );
}

/// #1556: a timer beside a source that ticks the thread every frame is painted when
/// its text changes, not on every tick: the waveform's sound wakes the thread every few
/// milliseconds, and the stopwatch's text changes once a second.
#[test]
fn a_timer_is_painted_when_its_text_changes_not_on_every_tick() {
    let engine = Engine::new();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source(
                "wave",
                "waveform",
                settings(&[
                    ("width", json!(1)),
                    ("height", json!(3)),
                    ("color", json!("#ff0000")),
                    ("background", json!("#0000ff")),
                ]),
            ),
            add("a", "i1", "wave"),
            source("t", "timer", settings(&[("mode", json!("stopwatch"))])),
            add("a", "i2", "t"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "built");
    let scope = engine.audio_scope();
    let ticks = |more: u64| {
        let before = engine.paints("wave");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && engine.paints("wave") < before + more {
            scope.push(48_000, &[1.0; 960]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(engine.paints("wave") >= before + more, "the thread ticks");
    };
    ticks(5);
    let timer = engine.paints("t");
    let started = Instant::now();
    ticks(30);
    // The stopwatch's second turns once for each second the ticks took, and once more
    // for the second they started in; a slow machine stretches them, so the bound is
    // counted from the time they took, not assumed (every tick painted it before).
    let seconds = started.elapsed().as_secs() + 2;
    let painted = engine.paints("t") - timer;
    assert!(
        painted <= seconds && painted < 30,
        "painted {painted} times in 30 ticks over less than {seconds} s"
    );
    // Its next second comes: it is painted for it.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && engine.paints("t") == timer + painted {
        ticks(1);
    }
    assert!(
        engine.paints("t") > timer + painted,
        "painted when its text changes"
    );
}

/// Shows or hides item `i1`.
fn visible(control: &crate::InProcessControl, visible: bool) {
    batch(
        control,
        Batch::single(Edit::ItemSetVisible {
            item_id: ItemId::new("i1"),
            scene_id: None,
            visible,
        }),
    )
    .expect("shown or hidden");
}

/// The fake clip frame `video` shows, re-planning until the decode thread has caught up
/// with the clock and the program mix shows `want`.
fn plays(engine: &Engine, want: u32) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        engine.replan();
        if shown(engine, "video") == Some(FakeClip::pixel(want)) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    false
}

#[test]
fn a_media_file_plays_on_the_clock_and_restarts_when_shown_again() {
    let dir = temp_dir("media");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(true)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(true)),
    ]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("video", "media", video),
            add("a", "i1", "video"),
        ]),
    )
    .expect("created");
    assert!(plays(&engine, 0), "the first frame");
    // The sources thread takes each frame as it comes due and hands it over through
    // the frame slot, with no plan.
    let plans = engine.plans();
    clock.advance(250);
    // Real time, for a heavily loaded runner (#1604: a Windows run took 595 s for these
    // tests and missed a 5 s deadline). A pass takes milliseconds.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while shown(&engine, "video") != Some(FakeClip::pixel(2))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // On a failure, say where it stalled: the painter's own frame is the thread's last
    // paint; the shot's is what it handed over through the frame slot.
    assert_eq!(
        shown(&engine, "video"),
        Some(FakeClip::pixel(2)),
        "frame 2 at 250 ms (the painter holds {:?}, resting {:?})",
        engine.painted_pixel("video"),
        engine.resting("video"),
    );
    assert_eq!(engine.plans(), plans, "by itself, with no plan");

    visible(&control, false);
    assert_eq!(shown(&engine, "video"), None, "hidden");
    clock.advance(300);
    visible(&control, true);
    assert!(plays(&engine, 0), "shown again, it plays from the start");
    clock.advance(100);
    assert!(plays(&engine, 1));
    let _ = fs::remove_dir_all(dir);
}

/// A media file whose decoder is behind when the clock moves shows the frame due once
/// the decoder catches up, though the clock doesn't move again: the decode wakes the
/// sources thread for it, where a retry timed on the clock would wait for a clock that
/// is held (as on a loaded runner, where the decode thread got no CPU before the jump).
#[test]
fn a_media_file_decoded_late_shows_its_frame_on_a_held_clock() {
    let dir = temp_dir("media-late");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    // The source decodes its first frame as it is made; the decode thread then waits.
    media.stall_after(1);
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media.clone()));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[("file", file.to_value()), ("loop", json!(true))]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("video", "media", video),
            add("a", "i1", "video"),
        ]),
    )
    .expect("created");
    assert!(plays(&engine, 0), "the first frame");
    let paints = engine.paints("video");
    clock.advance(250);
    // The thread paints for 250 ms with nothing decoded past the first frame.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while engine.paints("video") == paints && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(engine.paints("video") > paints, "painted for 250 ms");
    assert_eq!(
        shown(&engine, "video"),
        Some(FakeClip::pixel(0)),
        "not decoded yet"
    );
    // The decoder catches up; the clock stays at 250 ms.
    media.resume();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while shown(&engine, "video") != Some(FakeClip::pixel(2))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(
        shown(&engine, "video"),
        Some(FakeClip::pixel(2)),
        "frame 2 once decoded, on a clock still at 250 ms (the painter holds {:?})",
        engine.painted_pixel("video"),
    );
    let _ = fs::remove_dir_all(dir);
}

/// A `restart_on_show` file on a warm scene no mix draws is held at its
/// start with its first frame decoded, so the switch to its scene shows that frame in
/// its very first plan, with no wait for a seek, and it plays on from there.
#[test]
fn a_warm_scenes_media_file_is_held_at_its_start() {
    let dir = temp_dir("media-warm");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(false)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(true)),
    ]);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            source("video", "media", video),
            add("b", "i1", "video"),
        ]),
    )
    .expect("created");
    let switch = |scene| {
        super::block_on(control.call(super::switch_call(scene))).expect("switched");
    };
    switch("b");
    // The file starts on the source clock at the first plan that shows it, which the
    // sources thread may build after the switch returns: wait for that frame before
    // the clock moves, or a slow runner starts it at 450 ms and frame 4 never comes.
    assert!(
        plays(&engine, 0),
        "on program, it starts at its first frame"
    );
    clock.advance(450);
    assert!(plays(&engine, 4), "on program, frame 4 at 450 ms");

    // b, shown last, is warm: no mix draws it, so the file goes to its start and
    // holds its first frame there.
    switch("a");
    let painted = |want: u32| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if engine.painted_pixel("video") == Some(FakeClip::pixel(want)) {
                return true;
            }
            // The thread polls on the source clock for the seek's first frame.
            clock.advance(5);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        false
    };
    assert!(painted(0), "warm, it holds its first frame");
    clock.advance(300);
    engine.replan();
    assert!(painted(0), "and stays there while held");

    switch("b");
    assert_eq!(
        shown(&engine, "video"),
        Some(FakeClip::pixel(0)),
        "the switch's own plan shows the first frame"
    );
    clock.advance(100);
    assert!(plays(&engine, 1), "and it plays on from there");
    let _ = fs::remove_dir_all(dir);
}

/// `source.seek` (alpha.13 ST6) holds through the program showing the source: a seek
/// just before a switch to its scene, or just after, plays the file on from the seek
/// rather than from its start, as `restart_on_show` would; and a file held at its start
/// on the upcoming scene a show runs to next plays on from a seek too.
#[test]
fn a_seek_holds_through_the_switch_that_shows_the_file() {
    let dir = temp_dir("media-seek");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(false)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(true)),
    ]);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            source("video", "media", video),
            add("b", "i1", "video"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the file is open");
    engine.replan();
    // Its length, as the container says: 10 frames of 100 ms.
    let sizes = super::query(&control, jstream_protocol::Query::SourceSizes).expect("the sizes");
    let jstream_protocol::QueryResult::SourceSizes { sources } = sizes else {
        panic!("not sizes: {sizes:?}");
    };
    assert_eq!(
        sources
            .iter()
            .find(|s| s.source_id.as_str() == "video")
            .and_then(|s| s.duration_ms),
        Some(1_000),
        "{sources:?}"
    );
    let switch = |scene| {
        block_on(control.call(super::switch_call(scene))).expect("switched");
    };
    let seek = |at_ms| {
        block_on(control.call(Call::Action {
            action: Action::SourceSeek {
                source_id: SourceId::new("video"),
                at_ms,
            },
        }))
        .expect("sought");
    };

    // Before the switch.
    seek(500);
    switch("b");
    assert!(plays(&engine, 5), "shown from the seek, not from its start");
    clock.advance(100);
    assert!(plays(&engine, 6), "and it plays on");

    // Just after the switch.
    switch("a");
    switch("b");
    seek(300);
    assert!(plays(&engine, 3), "the show doesn't undo the seek");
    clock.advance(100);
    assert!(plays(&engine, 4));

    // Held at its start on the upcoming scene, then sought.
    switch("a");
    engine.set_upcoming(Some("b")).expect("b is upcoming");
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.painted_pixel("video") != Some(FakeClip::pixel(0)) && Instant::now() < deadline {
        clock.advance(5);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        engine.painted_pixel("video"),
        Some(FakeClip::pixel(0)),
        "upcoming, it is held at its first frame"
    );
    seek(700);
    switch("b");
    assert!(plays(&engine, 7), "the seek ends the hold");

    // A source the collection doesn't hold.
    let missing = block_on(control.call(Call::Action {
        action: Action::SourceSeek {
            source_id: SourceId::new("ghost"),
            at_ms: 0,
        },
    }))
    .expect_err("no such source");
    assert!(format!("{missing:?}").contains("NotFound"), "{missing:?}");
    let _ = fs::remove_dir_all(dir);
}

/// #1172: a `source.restart` cue on a late tick starts the file at the cue's time, so
/// 200 ms later the picture is that far in, not back at the first frame.
#[test]
fn a_restart_cue_on_a_late_tick_starts_the_file_at_the_cue() {
    let dir = temp_dir("media-restart-cue");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(true)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(false)),
    ]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("video", "media", video),
            add("a", "i1", "video"),
            Edit::TimelineSet {
                scene_id: SceneId::new("a"),
                timeline: TimelineInfo {
                    folder: None,
                    lanes: Vec::new(),
                    starts: Vec::new(),
                    stops: Vec::new(),
                    labels: Vec::new(),
                    timeline_id: TimelineId::new("t"),
                    name: String::new(),
                    duration_ms: 2_000,
                    looping: TimelineLoop::Once,
                    cues: vec![TimelineCue::new(
                        500,
                        &Action::SourceRestart {
                            source_id: SourceId::new("video"),
                        },
                    )],
                },
            },
            Edit::TimelineSet {
                scene_id: SceneId::new("a"),
                timeline: TimelineInfo {
                    folder: None,
                    lanes: Vec::new(),
                    starts: Vec::new(),
                    stops: Vec::new(),
                    labels: Vec::new(),
                    timeline_id: TimelineId::new("kicker"),
                    name: String::new(),
                    duration_ms: 2_000,
                    looping: TimelineLoop::Once,
                    cues: Vec::new(),
                },
            },
        ]),
    )
    .expect("created");
    assert!(plays(&engine, 0), "the first frame");
    block_on(control.call(Call::Action {
        action: Action::TimelinePlay {
            delay_ms: None,
            timeline_id: TimelineId::new("t"),
        },
    }))
    .expect("play");
    clock.advance(700);
    block_on(control.call(Call::Action {
        action: Action::TimelinePlay {
            delay_ms: None,
            timeline_id: TimelineId::new("kicker"),
        },
    }))
    .expect("the late tick");
    assert!(
        plays(&engine, 2),
        "restarted at the cue (500 ms), so 700 ms is frame 2, not frame 0; showing {:?}",
        shown(&engine, "video")
    );
    let _ = fs::remove_dir_all(dir);
}

/// #1057: a source shown again by `item.show` restarts as on a scene switch,
/// here after a hide that faded the item out with a default `fade` preset: once the
/// fade has ended, no plan reaches the clip, so the show plays it from the start.
#[test]
fn a_media_file_shown_again_by_item_show_restarts() {
    let dir = temp_dir("media-item-show");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(true)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(true)),
    ]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("video", "media", video),
            add("a", "i1", "video"),
            Edit::TransitionCreate {
                preset_id: jstream_protocol::TransitionPresetId::new("fade"),
                name: "Fade".into(),
                kind: "fade".into(),
                duration_ms: 200,
                easing: jstream_protocol::Easing::Linear,
                settings: Settings::default(),
            },
            Edit::TransitionSetDefault {
                preset_id: jstream_protocol::TransitionPresetId::new("fade"),
            },
        ]),
    )
    .expect("created");
    assert!(plays(&engine, 0), "the first frame");
    // The sources thread takes each frame as it comes due and hands it over through
    // the frame slot, with no plan.
    let plans = engine.plans();
    clock.advance(250);
    // Real time, for a heavily loaded runner, as above (#1909: an Ubuntu run of 440 s
    // missed a 5 s deadline). A pass takes milliseconds.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while shown(&engine, "video") != Some(FakeClip::pixel(2))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(
        shown(&engine, "video"),
        Some(FakeClip::pixel(2)),
        "frame 2 at 250 ms"
    );
    assert_eq!(engine.plans(), plans, "by itself, with no plan");
    let item = |action| {
        block_on(control.call(Call::Action { action })).expect("accepted");
    };
    item(Action::ItemHide {
        item_id: ItemId::new("i1"),
        scene_id: None,
    });
    clock.advance(300);
    // The plan that finds the fade over still draws it; the next one doesn't reach it.
    engine.replan();
    engine.replan();
    assert_eq!(shown(&engine, "video"), None, "faded out");
    item(Action::ItemShow {
        item_id: ItemId::new("i1"),
        scene_id: None,
    });
    assert!(plays(&engine, 0), "shown again, it plays from the start");
    let _ = fs::remove_dir_all(dir);
}

/// B2 of #245's review: a source built while no plan reaches it (here, behind an item
/// created hidden) starts from the beginning when the program first shows it, rather
/// than where its clock has run to.
#[test]
fn a_media_file_first_shown_long_after_it_was_built_plays_from_the_start() {
    let dir = temp_dir("media-hidden");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media.clone()));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(false)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(true)),
    ]);
    batch(
        &control,
        edits(vec![
            create("a"),
            source("video", "media", video),
            add("a", "i1", "video"),
            Edit::ItemSetVisible {
                item_id: ItemId::new("i1"),
                scene_id: None,
                visible: false,
            },
        ]),
    )
    .expect("created hidden");
    assert_eq!(shown(&engine, "video"), None, "built, but hidden");
    assert_eq!(media.stats().opened, 1, "the file was opened");
    engine.replan();
    // Past the end of the one-second clip: without the restart it would show its last
    // frame.
    clock.advance(5000);
    engine.replan();
    visible(&control, true);
    assert!(plays(&engine, 0), "first shown, it plays from the start");
    clock.advance(100);
    assert!(plays(&engine, 1));
    let _ = fs::remove_dir_all(dir);
}

/// #422: a `media` source loaded from a collection file, before the host injects the
/// platform's media files, fails for want of them; injecting them builds it again, so
/// it plays without waiting for an edit.
#[test]
fn a_media_file_loaded_before_the_media_backend_plays_once_it_is_injected() {
    let dir = temp_dir("media-loaded");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(true)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(false)),
    ]);
    {
        // The run that creates the source and saves it to the collection file.
        let engine = Engine::new()
            .with_collection_file(dir.join("scenes.json"))
            .expect("collection file");
        let control = connected(&engine);
        batch(
            &control,
            edits(vec![
                create("a"),
                source("video", "media", video),
                add("a", "i1", "video"),
            ]),
        )
        .expect("created");
        engine.save_collection_file().expect("saved");
    }

    // The next run loads it before the media files are injected, as a host does.
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    assert_eq!(shown(&engine, "video"), None, "no media files yet");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    assert!(
        plays(&engine, 0),
        "it plays once the media files are injected"
    );
    clock.advance(150);
    assert!(plays(&engine, 1), "and advances on the clock");
    let _ = fs::remove_dir_all(dir);
}

/// A 2-point `.cube` table that inverts every colour.
const INVERT: &str = "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n";

/// The version of the asset the first filter of `id`'s video chain reads in the
/// published program mix, once every build and load is done.
fn chain_asset(engine: &Engine, id: &str) -> Option<u64> {
    assert!(engine.settle_sources(), "the assets were loaded in time");
    let snapshot = engine.render_hub().load();
    let chain = snapshot.shot().chain(&SourceId::new(id))?;
    chain.filters[0]
        .reference
        .as_ref()
        .map(|asset| asset.version)
}

/// V0: the sources thread loads the file a video filter reads and the plan hands it to
/// the source's chain; a file that can't be read leaves the filter without one (it
/// passes its input through), and pointing it at another file loads that.
#[test]
fn a_video_filters_asset_is_loaded_for_its_chain() {
    let dir = temp_dir("filter-asset");
    fs::write(dir.join("invert.cube"), INVERT).expect("the table");
    fs::write(dir.join("again.cube"), INVERT).expect("the table");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let lut = |path: &str| {
        Reference::Asset {
            root: AssetRoot::Collection,
            path: path.into(),
        }
        .to_value()
    };
    let owner = jstream_protocol::FilterOwner::Source {
        source_id: SourceId::new("pic"),
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("pic", "color", color("#ffffff")),
            add("a", "i1", "pic"),
            Edit::FilterAdd {
                owner: owner.clone(),
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("grade"),
                kind: "apply_lut".into(),
                settings: settings(&[("lut", lut("invert.cube"))]),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("created");
    let first = chain_asset(&engine, "pic").expect("the table is loaded");
    // Installing an asset keeps what else plans read, the MIDI clock among it, so a
    // border in beats doesn't stop at beat 0 (#1453 review B1).
    assert!(
        engine.render_hub().load().shot().follows_tempo(),
        "the plan still follows the tempo"
    );

    let point = |path: &str| {
        batch(
            &control,
            edits(vec![Edit::FilterSetSettings {
                owner: owner.clone(),
                filter_id: jstream_protocol::FilterId::new("grade"),
                patch: settings(&[("lut", lut(path))]),
            }]),
        )
        .expect("set");
    };
    point("nowhere.cube");
    assert_eq!(
        chain_asset(&engine, "pic"),
        None,
        "a missing file loads nothing"
    );
    point("again.cube");
    let again = chain_asset(&engine, "pic").expect("the other table is loaded");
    assert_ne!(again, first, "another file is another load");
    let _ = fs::remove_dir_all(dir);
}

/// A file a video filter can't read is never only a log line: `filter.assets` and
/// `filter.assets_changed` say which file failed and why, and what a LUT filter reads
/// (protocol 0.205); pointing the filter at a good file clears it.
#[test]
fn a_filter_file_that_fails_to_load_reports_why() {
    use jstream_protocol::{AssetLoad, FilterAsset, Query, QueryResult};
    let dir = temp_dir("filter-asset-failed");
    fs::write(dir.join("grade.cube"), "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").expect("written");
    fs::write(dir.join("invert.cube"), INVERT).expect("the table");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let mut events = control.events();
    let lut = |path: &str| {
        Reference::Asset {
            root: AssetRoot::Collection,
            path: path.into(),
        }
        .to_value()
    };
    let owner = jstream_protocol::FilterOwner::Source {
        source_id: SourceId::new("pic"),
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("pic", "color", color("#ffffff")),
            add("a", "i1", "pic"),
            Edit::FilterAdd {
                owner: owner.clone(),
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("grade"),
                kind: "apply_lut".into(),
                settings: settings(&[("lut", lut("grade.cube"))]),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "loaded in time");
    let assets = |control: &dyn Control| match super::query(control, Query::FilterAssets) {
        Ok(QueryResult::FilterAssets { assets }) => assets,
        other => panic!("not filter.assets: {other:?}"),
    };
    let listed = assets(&control);
    let [
        FilterAsset {
            path,
            state: AssetLoad::Failed,
            error: Some(error),
            ..
        },
    ] = listed.as_slice()
    else {
        panic!("one failed file: {listed:?}");
    };
    assert_eq!(path, "grade.cube");
    assert!(error.contains("`grade.cube`"), "names the file: {error}");
    assert!(
        error.contains("1D LUTs are not supported"),
        "says why: {error}"
    );
    assert!(error.contains("3D `.cube`"), "says what it reads: {error}");
    let announced: Vec<Event> = drain(&mut events)
        .into_iter()
        .filter(|event| matches!(event, Event::FilterAssetsChanged { .. }))
        .collect();
    assert_eq!(
        announced.last(),
        Some(&Event::FilterAssetsChanged {
            assets: listed.clone()
        }),
        "the failure is announced"
    );

    batch(
        &control,
        edits(vec![Edit::FilterSetSettings {
            owner,
            filter_id: jstream_protocol::FilterId::new("grade"),
            patch: settings(&[("lut", lut("invert.cube"))]),
        }]),
    )
    .expect("set");
    assert!(engine.settle_sources(), "loaded in time");
    let fixed = assets(&control);
    assert_eq!(fixed.len(), 1, "the old file is no longer read: {fixed:?}");
    assert_eq!(fixed[0].path, "invert.cube");
    assert_eq!(fixed[0].state, AssetLoad::Loaded);
    assert_eq!(fixed[0].error, None);
    let _ = fs::remove_dir_all(dir);
}

/// A scene's video filter and an item's effect get the file they read too,
/// as a source's filter does.
#[test]
fn a_scene_filters_asset_is_loaded_for_its_chain() {
    let dir = temp_dir("scene-filter-asset");
    fs::write(dir.join("invert.cube"), INVERT).expect("the table");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let lut = Reference::Asset {
        root: AssetRoot::Collection,
        path: "invert.cube".into(),
    }
    .to_value();
    batch(
        &control,
        edits(vec![
            create("a"),
            source("pic", "color", color("#ffffff")),
            add("a", "i1", "pic"),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("a"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("grade"),
                kind: "apply_lut".into(),
                settings: settings(&[("lut", lut.clone())]),
                enabled: None,
                index: None,
            },
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Item {
                    item_id: ItemId::new("i1"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "apply_lut".into(),
                settings: settings(&[("lut", lut)]),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the assets were loaded in time");
    let snapshot = engine.render_hub().load();
    let chain = snapshot
        .shot()
        .scene_chain(&SceneId::new("a"))
        .expect("the scene's chain");
    assert!(
        chain.filters[0].reference.is_some(),
        "the scene's LUT is loaded"
    );
    let effects = snapshot
        .shot()
        .item_chain(&SceneId::new("a"), &ItemId::new("i1"))
        .expect("the item's effects");
    assert!(
        effects.filters[0].reference.is_some(),
        "the item's LUT is loaded"
    );
    let _ = fs::remove_dir_all(dir);
}

/// The master stage's video filter and an output's get the file they read
/// too, so a LUT grades the program or one output.
#[test]
fn a_master_or_output_filters_asset_is_loaded_for_its_chain() {
    use crate::chain::ChainOwner;
    use jstream_protocol::{FilterOwner, OutputId, OutputKind, RecordContainer};

    let dir = temp_dir("stage-filter-asset");
    fs::write(dir.join("invert.cube"), INVERT).expect("the table");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let lut = Reference::Asset {
        root: AssetRoot::Collection,
        path: "invert.cube".into(),
    }
    .to_value();
    let grade = |owner: FilterOwner| Edit::FilterAdd {
        owner,
        chain: jstream_protocol::FilterChain::Video,
        filter_id: jstream_protocol::FilterId::new("grade"),
        kind: "apply_lut".into(),
        settings: settings(&[("lut", lut.clone())]),
        enabled: None,
        index: None,
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            source("pic", "color", color("#ffffff")),
            add("a", "i1", "pic"),
            Edit::OutputCreate {
                output_id: OutputId::new("rec"),
                kind: OutputKind::Record {
                    path: dir.join("show.mp4").display().to_string(),
                    container: RecordContainer::Mp4,
                    folder: false,
                },
            },
            grade(FilterOwner::Master),
            grade(FilterOwner::Output {
                output_id: OutputId::new("rec"),
            }),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the assets were loaded in time");
    let snapshot = engine.render_hub().load();
    for owner in [
        ChainOwner::Master(None),
        ChainOwner::Output(OutputId::new("rec")),
    ] {
        let chain = snapshot
            .shot()
            .stage_chain(&owner)
            .unwrap_or_else(|| panic!("{owner}'s chain"));
        assert!(
            chain.filters[0].reference.is_some(),
            "{owner}'s LUT is loaded"
        );
    }
    let _ = fs::remove_dir_all(dir);
}

/// B12: a filter asset's install re-plans, and that plan can take a source's new frame,
/// so it announces the sizes that changed at once, as every other re-plan does.
#[test]
fn an_asset_install_announces_the_sizes_its_plan_changed() {
    let dir = temp_dir("asset-sizes");
    fs::write(dir.join("invert.cube"), INVERT).expect("the table");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        edits(vec![
            create("a"),
            source("pic", "color", color("#ffffff")),
            add("a", "i1", "pic"),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Source {
                    source_id: SourceId::new("pic"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("grade"),
                kind: "apply_lut".into(),
                settings: settings(&[(
                    "lut",
                    Reference::Asset {
                        root: AssetRoot::Collection,
                        path: "invert.cube".into(),
                    }
                    .to_value(),
                )]),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("created");
    assert!(chain_asset(&engine, "pic").is_some(), "the table is loaded");
    drain(&mut events);

    // Plans took frames the size table hasn't caught up with; the install's plan does.
    engine.forget_sizes();
    assert!(engine.reinstall_asset(), "there is an asset to install");
    let sized = SourceId::new("pic");
    assert_eq!(
        drain(&mut events),
        vec![Event::SourceSizeChanged {
            source_id: sized,
            size: Some(PixelSize {
                width: 2,
                height: 2,
            }),
            depth: None,
            duration_ms: None,
            objects: Vec::new(),
            textures: Vec::new(),
            error: None,
            warning: None,
        }]
    );
    let _ = fs::remove_dir_all(dir);
}

/// A capture backend that records what it was asked, around the fake capture.
struct Recording {
    inner: jstream_platform::fake::FakeCapture,
    started: std::sync::Mutex<Vec<(Option<String>, jstream_platform::CursorCapture)>>,
    forgot: std::sync::Mutex<Vec<String>>,
}

impl jstream_platform::Capture for Recording {
    fn targets(
        &self,
    ) -> Result<Vec<jstream_platform::CaptureTargetInfo>, jstream_platform::PlatformError> {
        self.inner.targets()
    }

    fn start(
        &self,
        target: &jstream_platform::CaptureTarget,
    ) -> Result<Box<dyn jstream_platform::CaptureStream>, jstream_platform::PlatformError> {
        self.start_with(target, &jstream_platform::CaptureOptions::default())
    }

    fn start_with(
        &self,
        target: &jstream_platform::CaptureTarget,
        options: &jstream_platform::CaptureOptions,
    ) -> Result<Box<dyn jstream_platform::CaptureStream>, jstream_platform::PlatformError> {
        crate::lock(&self.started).push((options.source.clone(), options.cursor));
        self.inner.start(target)
    }

    fn forget_source(&self, source: &str) {
        crate::lock(&self.forgot).push(source.to_owned());
    }
}

fn recording() -> Arc<Recording> {
    Arc::new(Recording {
        inner: jstream_platform::fake::FakeCapture::new(
            FakeClock::new(Timebase::MICROS),
            FrameSize::new(64, 36).expect("size"),
        ),
        started: std::sync::Mutex::new(Vec::new()),
        forgot: std::sync::Mutex::new(Vec::new()),
    })
}

#[test]
fn a_sources_capture_is_started_for_that_source() {
    let capture = recording();
    let clock = FakeClock::new(Timebase::MICROS);
    let backends = crate::runtime::CaptureBackends {
        cpu: Arc::clone(&capture) as Arc<dyn jstream_platform::Capture>,
        gpu: None,
        devices: Arc::new(jstream_platform::fake::FakeVideoDevices::new(clock.clone())),
        gpu_devices: None,
        codecs: Arc::new(jstream_platform::fake::FakeCodecs),
        cameras: Arc::new(crate::cameras::Cameras::new(Arc::new(clock))),
    };
    let key = crate::snapshot::CaptureKey::for_source(
        CaptureSpec::Display(None),
        SourceId::new("screen"),
    );
    crate::runtime::start_capture(&backends, &key).expect("the capture starts");
    crate::runtime::start_capture(&backends, &crate::snapshot::CaptureKey::primary())
        .expect("the primary display starts");
    crate::runtime::start_capture(&backends, &key.clone().with_cursor(false))
        .expect("the capture without the pointer starts");
    use jstream_platform::CursorCapture::{Drawn, Hidden};
    assert_eq!(
        *crate::lock(&capture.started),
        vec![
            (Some("screen".to_owned()), Drawn),
            (None, Drawn),
            (Some("screen".to_owned()), Hidden)
        ],
        "a source's capture names it, the primary display without a scene names none, \
         and a capture without the pointer asks for it to be left out"
    );
}

#[test]
fn deleting_a_source_forgets_its_capture_grant() {
    use jstream_media::ChannelLayout;
    use jstream_platform::Backends;
    use jstream_platform::fake::{
        FakeAudioIo, FakeCodecs, FakeGpuInterop, FakeMediaDecoders, FakeVideoDevices,
    };

    let capture = recording();
    let clock = FakeClock::new(Timebase::MICROS);
    let backends = Backends {
        clock: Arc::new(clock.clone()),
        video_devices: Arc::new(FakeVideoDevices::new(clock.clone())),
        capture: Arc::clone(&capture) as Arc<dyn jstream_platform::Capture>,
        audio: Arc::new(FakeAudioIo::new(clock, 48_000, ChannelLayout::Stereo).expect("audio")),
        codecs: Arc::new(FakeCodecs),
        gpu: Arc::new(FakeGpuInterop),
        media: Arc::new(FakeMediaDecoders::new()),
        vcam: None,
    };
    let engine = Engine::new().with_backends(backends);
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            source("screen", "display", Settings::new()),
            source("other", "display", Settings::new()),
        ]),
    )
    .expect("created");
    batch(
        &control,
        edits(vec![Edit::SourceDelete {
            source_id: SourceId::new("screen"),
        }]),
    )
    .expect("deleted");
    let deadline = Instant::now() + Duration::from_secs(5);
    while crate::lock(&capture.forgot).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*crate::lock(&capture.forgot), vec!["screen".to_owned()]);
}

/// The centre pixel of the program mix, or `None` without an adapter outside CI.
fn centre(control: &dyn Control) -> Option<[u8; 4]> {
    use crate::snapshot::{decode_base64, decode_png, is_no_adapter};
    use jstream_protocol::{Query, QueryResult};
    use std::io::Write;
    let result = match super::query(control, Query::VideoSnapshot) {
        Ok(result) => result,
        Err(error) if error.protocol().is_some_and(is_no_adapter) => {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI has no wgpu adapter: {error}"
            );
            let _ = writeln!(
                std::io::stderr(),
                "jstream-core: skipping scene source GPU test, no adapter: {error}"
            );
            return None;
        }
        Err(error) => panic!("video.snapshot failed: {error}"),
    };
    let QueryResult::VideoSnapshot { png, .. } = result else {
        panic!("not a snapshot: {result:?}");
    };
    let (width, height, rgba) = decode_png(&decode_base64(&png).expect("base64")).expect("png");
    let i = ((height / 2) as usize * width as usize + (width / 2) as usize) * 4;
    Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
}

/// #1018: a `scene` source's own video chain runs where it places its scene, and the
/// result is placed like any source's frame, as an `image` source's
/// does; with a chain on the scene too, the source's runs over the scene's output.
#[test]
fn a_scene_sources_chain_is_drawn_where_it_places_its_scene() {
    use crate::chain::ChainOwner;
    use crate::snapshot::GpuKey;
    use jstream_protocol::{FilterChain, FilterId, FilterOwner};
    let _gpu = super::one_gpu_test_at_a_time();
    let engine = Engine::new();
    let control = connected(&engine);
    let filter = |owner: FilterOwner, id: &str, setting: (&str, Value)| Edit::FilterAdd {
        owner,
        chain: FilterChain::Video,
        filter_id: FilterId::new(id),
        kind: "color_correction".into(),
        settings: settings(&[setting]),
        enabled: None,
        index: None,
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            source(
                "white",
                "color",
                settings(&[
                    ("color", json!("#ffffffff")),
                    ("width", json!(1920)),
                    ("height", json!(1080)),
                ]),
            ),
            Edit::SourceCreate {
                source_id: SourceId::new("nest"),
                name: "nest".into(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new("b"),
                },
                settings: Settings::default(),
                duplicated_from: None,
            },
            add("b", "b1", "white"),
            add("a", "a1", "nest"),
        ]),
    )
    .expect("a nests b");
    assert!(engine.settle_sources(), "the sources were built in time");
    let (nest, b) = (SourceId::new("nest"), SceneId::new("b"));
    let shot = || engine.render_hub().load();
    assert!(shot().shot().placed_chain(&nest, &b).is_none());
    let before = centre(&control);

    // Greyscale on the source.
    batch(
        &control,
        edits(vec![filter(
            FilterOwner::Source {
                source_id: nest.clone(),
            },
            "grey",
            ("saturation", json!(-1.0)),
        )]),
    )
    .expect("the scene source filtered");
    let chain = shot()
        .shot()
        .placed_chain(&nest, &b)
        .cloned()
        .expect("the scene source's chain is planned");
    assert_eq!(chain.input, GpuKey::Layer(b.clone(), 1));
    assert_eq!(
        shot().shot().chain_passes(),
        [("b".to_owned(), 1)],
        "the nested scene is drawn for the chain first"
    );

    // Red on the scene: the source's greyscale runs over the scene's output.
    batch(
        &control,
        edits(vec![filter(
            FilterOwner::Scene {
                scene_id: b.clone(),
            },
            "red",
            ("multiply", json!("#ff0000")),
        )]),
    )
    .expect("the scene filtered");
    let chain = shot()
        .shot()
        .placed_chain(&nest, &b)
        .cloned()
        .expect("the scene source's chain");
    assert_eq!(chain.input, GpuKey::Filtered(ChainOwner::Scene(b.clone())));

    let Some(before) = before else {
        return;
    };
    assert_eq!(before, [0xff, 0xff, 0xff, 0xff], "b's white, unfiltered");
    // White, made red by the scene's chain, then grey by the source's. The other order
    // would leave it red.
    let [red, green, blue, alpha] = centre(&control).expect("an adapter");
    assert!(
        red == green && green == blue && (16..224).contains(&red) && alpha == 0xff,
        "red's grey: {red} {green} {blue} {alpha}"
    );
    batch(
        &control,
        edits(vec![Edit::FilterRemove {
            owner: FilterOwner::Source { source_id: nest },
            filter_id: FilterId::new("grey"),
        }]),
    )
    .expect("the source's filter removed");
    assert_eq!(
        centre(&control),
        Some([0xff, 0, 0, 0xff]),
        "the scene's red alone"
    );
}

/// #1071: a browser page no mix draws is hidden, so it stops painting, and shown again
/// as soon as one does. A page the program draws stays shown across re-plans.
#[test]
fn a_browser_page_rests_while_nothing_draws_it() {
    use jstream_browser::fake::FakeBrowser;

    let browser = FakeBrowser::new();
    let engine = Engine::new().with_browser(browser.clone());
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source(
                "page",
                "browser",
                settings(&[("url", json!("https://example.com/"))]),
            ),
            add("a", "i1", "page"),
        ]),
    )
    .expect("created");
    let deadline = Instant::now() + Duration::from_secs(5);
    while browser.pages().is_empty() && Instant::now() < deadline {
        engine.replan();
        std::thread::sleep(Duration::from_millis(2));
    }
    let page = browser.pages().first().cloned().expect("the page opened");
    // The page opens while the source is still being built: it is installed, and so
    // looked at and rested, only once the build is done.
    assert!(engine.settle_sources(), "the source was built");
    for _ in 0..3 {
        engine.replan();
    }
    assert!(!page.hidden(), "the program draws it");

    visible(&control, false);
    engine.replan();
    assert!(page.hidden(), "nothing draws it");
    visible(&control, true);
    assert!(!page.hidden(), "drawn again");
    assert_eq!(browser.pages().len(), 1, "the same page throughout");
}

/// #1185: a `restart_on_show` page loads again each time the program shows it again,
/// with a default fade: once the fade away from it has ended, no plan reaches it, though
/// nothing else asks for one (the other scene is still), so the switch back shows it
/// again. As on the Windows run: the fade's last plan used to look at the page and leave
/// it marked reached, and the switch back was the very next plan.
#[test]
fn a_restart_on_show_page_reloads_each_time_the_program_shows_it_again() {
    use jstream_browser::fake::FakeBrowser;

    let browser = FakeBrowser::new();
    let engine = Engine::new().with_browser(browser.clone());
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            source(
                "page",
                "browser",
                settings(&[
                    ("html", json!("<p>a</p>")),
                    ("restart_on_show", json!(true)),
                ]),
            ),
            add("a", "i1", "page"),
            Edit::TransitionCreate {
                preset_id: jstream_protocol::TransitionPresetId::new("fade"),
                name: "Fade".into(),
                kind: "fade".into(),
                duration_ms: 300,
                easing: jstream_protocol::Easing::EaseInOut,
                settings: Settings::default(),
            },
            Edit::TransitionSetDefault {
                preset_id: jstream_protocol::TransitionPresetId::new("fade"),
            },
        ]),
    )
    .expect("created");
    let deadline = Instant::now() + Duration::from_secs(5);
    while browser.pages().is_empty() && Instant::now() < deadline {
        engine.replan();
        std::thread::sleep(Duration::from_millis(2));
    }
    let page = browser.pages().first().cloned().expect("the page opened");
    assert!(engine.settle_sources(), "the source was built");
    engine.replan();
    let switch = |scene| {
        block_on(control.call(crate::tests::switch_call(scene))).expect("switched");
    };
    let before = page.reloads();
    for n in 1..=3 {
        switch("b");
        // The fade's plan when it is due to end, as the engine wakes for it.
        clock.advance(400);
        engine.replan();
        // Off program, though a, the scene shown last, is warm: the page keeps
        // painting, but no plan of the program reaches it.
        assert!(!page.hidden(), "warm after the fade, switch {n}");
        clock.advance(600);
        switch("a");
        assert_eq!(page.reloads(), before + n, "switch {n} shows it again");
        clock.advance(400);
        engine.replan();
    }
    // `item.hide` fades the item out with the default preset too.
    let item = |action| {
        block_on(control.call(Call::Action { action })).expect("accepted");
    };
    let before = page.reloads();
    item(Action::ItemHide {
        item_id: ItemId::new("i1"),
        scene_id: None,
    });
    clock.advance(400);
    engine.replan();
    assert!(page.hidden(), "faded out");
    clock.advance(600);
    item(Action::ItemShow {
        item_id: ItemId::new("i1"),
        scene_id: None,
    });
    assert_eq!(page.reloads(), before + 1, "item shown again");
}

/// A page that paints on the CPU (CEF on Linux) hands each paint to the picture through
/// its frame slot, with no re-plan.
#[test]
fn a_page_painted_on_the_cpu_needs_no_plan() {
    use jstream_browser::fake::FakeBrowser;
    use jstream_media::{ColorInfo, MediaTime, PixelFormat, Plane, VideoFrame, VideoFrameInfo};

    let browser = FakeBrowser::new();
    browser.paint_on_cpu(true);
    let engine = Engine::new().with_browser(browser.clone());
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            source(
                "page",
                "browser",
                settings(&[
                    ("url", json!("https://example.com/")),
                    ("width", json!(2)),
                    ("height", json!(1)),
                    ("fps", json!(30)),
                ]),
            ),
            add("a", "i1", "page"),
        ]),
    )
    .expect("created");
    assert_eq!(
        shown(&engine, "page"),
        Some([0, 0, 0, 0]),
        "transparent first"
    );
    let plans = engine.plans();
    let paint = |rgba: [u8; 4]| {
        let frame = VideoFrame::new(
            VideoFrameInfo {
                size: FrameSize::new(2, 1).expect("a size"),
                format: PixelFormat::Rgba8,
                color: ColorInfo::default(),
                pts: MediaTime::zero(Timebase::MILLIS),
            },
            vec![Plane::new([rgba, rgba].concat(), 8)],
        )
        .expect("a frame");
        browser.pages()[0].paint(Arc::new(frame));
    };
    for rgba in [[255, 0, 0, 255], [0, 255, 0, 255]] {
        paint(rgba);
        let deadline = Instant::now() + Duration::from_secs(5);
        while shown(&engine, "page") != Some(rgba) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(shown(&engine, "page"), Some(rgba), "the new paint");
    }
    assert_eq!(engine.plans(), plans, "and never re-planned for it");
}

/// A page with an `fps` of 0 paints at the program's frame rate, and opens again at a
/// new one; a page with its own `fps` keeps it (#1405).
#[test]
fn a_page_at_fps_0_follows_the_programs_frame_rate() {
    use jstream_browser::fake::FakeBrowser;

    let browser = FakeBrowser::new();
    let engine = Engine::new().with_browser(browser.clone());
    let control = connected(&engine);
    let page = |id: &str, fps: u32| {
        source(
            id,
            "browser",
            settings(&[
                ("url", json!(format!("https://example.com/{id}"))),
                ("width", json!(2)),
                ("height", json!(1)),
                ("fps", json!(fps)),
            ]),
        )
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            page("follows", 0),
            page("own", 24),
            add("a", "i1", "follows"),
            add("a", "i2", "own"),
        ]),
    )
    .expect("created");
    // The fps of the newest open page at each URL.
    let open_fps = |id: &str| -> Option<u32> {
        let url = format!("https://example.com/{id}");
        browser
            .pages()
            .iter()
            .rev()
            .find(|p| !p.is_closed() && format!("{:?}", p.spec().location).contains(&url))
            .map(|p| p.spec().fps)
    };
    let wait_for = |id: &str, fps: u32| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while open_fps(id) != Some(fps) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(open_fps(id), Some(fps), "{id}");
    };
    wait_for("follows", 30);
    wait_for("own", 24);
    let opened = browser.pages().len();
    batch(&control, edits(vec![Edit::CanvasSetFrameRate { fps: 60 }])).expect("frame rate");
    wait_for("follows", 60);
    wait_for("own", 24);
    assert_eq!(
        browser.pages().len(),
        opened + 1,
        "only the following page opened again"
    );
}

/// A warm scene's still image is published for the program stage to
/// keep uploaded, before any plan shows it, as the same frame the program draws once
/// the scene is switched to, so the upload the stage made is the one it draws.
#[test]
fn a_warm_scenes_still_is_published_as_the_frame_the_program_draws() {
    let dir = temp_dir("warm-still");
    let rgba = [0u8, 0xff, 0, 0xff].repeat(4 * 4);
    let png = crate::snapshot::encode_png(4, 4, &rgba).expect("a PNG");
    fs::write(dir.join("pic.png"), png).expect("the image");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let hub = engine.render_hub();
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "pic.png".into(),
    };
    batch(
        &control,
        edits(vec![
            create("main"),
            create("b"),
            source("pic", "image", settings(&[("file", file.to_value())])),
            add("b", "i1", "pic"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the image was built");
    let key = crate::snapshot::GpuKey::Frame(SourceId::new("pic"));
    let warm = || {
        hub.load_warm_stills()
            .iter()
            .find(|(at, _)| *at == key)
            .map(|(_, frame)| frame.version())
    };
    assert_eq!(warm(), None, "b is neither preview nor shown");

    let act = |action| {
        block_on(control.call(Call::Action { action })).expect("the action applies");
    };
    act(Action::StudioSetPreview {
        scene_id: SceneId::new("b"),
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while warm().is_none() && Instant::now() < deadline {
        engine.replan();
        std::thread::sleep(Duration::from_millis(5));
    }
    let published = warm().expect("the Preview scene's still is published");

    act(Action::SceneSwitch {
        scene_id: SceneId::new("b"),
        preset_id: None,
        via: Vec::new(),
    });
    assert_eq!(
        hub.load()
            .shot()
            .frame(&SourceId::new("pic"))
            .map(crate::snapshot::Frame::version),
        Some(published),
        "the program draws the frame that was kept uploaded"
    );
    let _ = fs::remove_dir_all(dir);
}

/// A show's jump into a timed program clip (one whose scene draws a `media` file) seeks
/// the file to that spot, and a jump within the clip seeks it again;
/// the next clip's file is held at its first frame until the cut.
#[test]
fn a_show_jump_into_a_timed_clip_seeks_its_file() {
    let dir = temp_dir("show-media-seek");
    fs::write(dir.join("clip.mp4"), b"fake").expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        dir.join("clip.mp4").canonicalize().expect("the file"),
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 10).expect("a time base"),
            frames: 10,
            key_every: 1,
            audio: None,
        },
    );
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let clock = FakeClock::new(Timebase::MILLIS);
    engine.set_source_clock(Arc::new(clock.clone()));
    engine.set_source_media(Arc::new(media));
    let control = connected(&engine);
    let file = Reference::Asset {
        root: AssetRoot::Collection,
        path: "clip.mp4".into(),
    };
    let video = settings(&[
        ("file", file.to_value()),
        ("loop", json!(false)),
        ("speed", json!(1.0)),
        ("restart_on_show", json!(true)),
    ]);
    let mut show = jstream_protocol::ShowInfo::new("s");
    show.program = ["a", "b"]
        .into_iter()
        .map(|scene| jstream_protocol::ProgramClip {
            clip_id: format!("c{scene}"),
            scene_id: SceneId::new(scene),
            length_ms: 1_000,
            preset_id: None,
        })
        .collect();
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            source("video", "media", video),
            add("b", "i1", "video"),
            Edit::ShowSet { show },
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the file is open");
    engine.replan();
    let act = |action| {
        block_on(control.call(Call::Action { action })).expect("done");
    };
    act(Action::ShowPlay {
        show_id: jstream_protocol::ShowId::new("s"),
        bookmark_id: None,
        rehearse: false,
    });
    assert_eq!(engine.upcoming().as_deref(), Some("b"));
    act(Action::ShowSeek { at_ms: 1_500 });
    assert!(plays(&engine, 5), "the jump lands 500 ms into the file");
    act(Action::ShowSeek { at_ms: 1_200 });
    assert!(plays(&engine, 2), "a jump within the clip seeks it again");
    let _ = fs::remove_dir_all(dir);
}
