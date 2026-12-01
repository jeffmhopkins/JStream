//! Warm scenes (ADR-0117 §7): the captures of the Preview scene and of the scenes most
//! recently on program are published for the render thread to keep running beside the
//! program's, and their other sources never rest, so showing one of them starts nothing.
//! `studio.set_warm` bounds how many there are, and the host's file keeps the number.

use super::{add, batch, block_on, connected, create, edits, webcam};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Action, Call, CallResult, DEFAULT_WARM_SCENES, Edit, MAX_WARM_SCENES, ProtocolError, Query,
    QueryResult, SceneId, SourceId, SourceKind,
};
use jstream_sources::{CaptureSpec, DeviceFormatWant};
use serde_json::json;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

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

fn act(control: &dyn Control, action: Action) {
    block_on(control.call(Call::Action { action })).expect("the action applies");
}

fn switch(control: &dyn Control, scene: &str) {
    act(
        control,
        Action::SceneSwitch {
            scene_id: SceneId::new(scene),
            preset_id: None,
            via: Vec::new(),
        },
    );
}

fn preview(control: &dyn Control, scene: &str) {
    act(
        control,
        Action::StudioSetPreview {
            scene_id: SceneId::new(scene),
        },
    );
}

#[test]
fn the_preview_and_recent_scenes_keep_their_captures_warm() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let scenes = vec![
        create("main"),
        create("b"),
        screen(),
        add("b", "shown", "screen"),
        webcam(),
        add("b", "cam", "webcam"),
        // Not kept open, so it is warm only as its scene is.
        keep_open("webcam", false),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    assert!(engine.settle_sources(), "the capture sources were built");
    let warm = || -> BTreeSet<CaptureSpec> {
        hub.load_warm().iter().map(|key| key.spec.clone()).collect()
    };
    let b: BTreeSet<CaptureSpec> = [
        CaptureSpec::Display(None),
        CaptureSpec::Device(
            None,
            DeviceFormatWant {
                canvas_fps: Some(30),
                ..DeviceFormatWant::default()
            },
        ),
    ]
    .into();
    assert_eq!(warm(), BTreeSet::new(), "b is neither preview nor shown");

    preview(&control, "b");
    assert_eq!(warm(), b, "the Preview scene is warm");

    switch(&control, "b");
    assert_eq!(
        warm(),
        BTreeSet::new(),
        "the program's captures are its own"
    );
    assert_eq!(hub.load().shot().captures().len(), 2);

    preview(&control, "main");
    switch(&control, "main");
    assert_eq!(warm(), b, "the scene shown last stays warm");

    batch(
        &control,
        edits(vec![Edit::SceneDelete {
            scene_id: SceneId::new("b"),
        }]),
    )
    .expect("deleted");
    assert_eq!(warm(), BTreeSet::new(), "a deleted scene is not warm");
}

/// Sets `source`'s `keep_open`.
fn keep_open(source: &str, on: bool) -> Edit {
    Edit::SourceSetSettings {
        source_id: SourceId::new(source),
        patch: jstream_protocol::Settings([("keep_open".to_owned(), json!(on))].into()),
    }
}

/// A `webcam` source `id` showing `device` at `resolution` (empty for the engine's choice).
fn camera(id: &str, device: &str, resolution: &str) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "webcam".into(),
        },
        settings: jstream_protocol::Settings(
            [
                ("device".to_owned(), json!(device)),
                ("resolution".to_owned(), json!(resolution)),
            ]
            .into(),
        ),
        duplicated_from: None,
    }
}

/// A webcam or capture card is opened as soon as the collection holds a source that keeps
/// it open (`keep_open`, on by default), shown or not, and closed again when none does.
#[test]
fn a_webcam_kept_open_is_captured_before_it_is_shown() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("main"),
            create("b"),
            webcam(),
            add("b", "cam", "webcam"),
        ]),
    )
    .expect("scenes");
    assert!(engine.settle_sources(), "the webcam was built");
    let device = CaptureSpec::Device(
        None,
        DeviceFormatWant {
            canvas_fps: Some(30),
            ..DeviceFormatWant::default()
        },
    );
    let warm =
        || -> Vec<CaptureSpec> { hub.load_warm().iter().map(|key| key.spec.clone()).collect() };
    assert_eq!(warm(), vec![device.clone()], "held open, though b is cold");

    switch(&control, "b");
    assert_eq!(
        hub.load()
            .shot()
            .captures()
            .iter()
            .map(|key| &key.spec)
            .collect::<Vec<_>>(),
        vec![&device],
        "shown, it is the same capture"
    );
    switch(&control, "main");
    batch(&control, edits(vec![keep_open("webcam", false)])).expect("set");
    // `b` was on program last, so it is warm: a budget of 0 leaves it cold.
    act(
        &control,
        Action::StudioSetWarm {
            scenes: 0,
            gpu_mib: None,
        },
    );
    assert_eq!(warm(), Vec::new(), "not kept open, the device closes");

    batch(&control, edits(vec![keep_open("webcam", true)])).expect("set");
    assert_eq!(warm(), vec![device], "kept open again");
    batch(
        &control,
        edits(vec![Edit::ItemRemove {
            item_id: jstream_protocol::ItemId::new("cam"),
        }]),
    )
    .expect("removed");
    assert_eq!(
        hub.load_warm().len(),
        1,
        "a source in no scene keeps its device open too"
    );
}

/// Sources that share a device share its one held capture; sources that ask it for
/// different formats hold none, so a capture held in one format never switches the
/// shared device away from the format the source shown asked for.
#[test]
fn a_device_is_held_once_and_not_in_two_formats() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("main"),
            camera("wide", "cam-1", ""),
            camera("close", "cam-1", ""),
            camera("card", "card-1", "1280x720"),
        ]),
    )
    .expect("sources");
    assert!(engine.settle_sources(), "the webcams were built");
    let devices = || -> Vec<Option<String>> {
        hub.load_warm()
            .iter()
            .filter_map(|key| match &key.spec {
                CaptureSpec::Device(device, _) => Some(device.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        devices(),
        vec![Some("cam-1".to_owned()), Some("card-1".to_owned())],
        "each device once"
    );

    batch(
        &control,
        edits(vec![Edit::SourceSetSettings {
            source_id: SourceId::new("close"),
            patch: jstream_protocol::Settings([("resolution".to_owned(), json!("640x480"))].into()),
        }]),
    )
    .expect("set");
    assert!(engine.settle_sources(), "rebuilt");
    assert_eq!(
        devices(),
        vec![Some("card-1".to_owned())],
        "a device asked for two formats is not held"
    );
}

/// A waveform on scene `scene`, painted on the live sources' thread.
fn waveform(id: &str) -> Edit {
    let settings = [
        ("width", json!(1)),
        ("height", json!(3)),
        ("color", json!("#ff0000")),
        ("background", json!("#0000ff")),
    ];
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "waveform".into(),
        },
        settings: jstream_protocol::Settings(
            settings
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        ),
        duplicated_from: None,
    }
}

/// Whether `engine` paints `source` at least `more` more times within 5 s, with sound
/// keeping the waveforms moving.
fn painted(engine: &Engine, source: &str, more: u64) -> bool {
    let scope = engine.audio_scope();
    let before = engine.paints(source);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if engine.paints(source) >= before + more {
            return true;
        }
        scope.push(48_000, &[1.0; 960]);
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// A warm scene's source keeps being painted though no mix draws it, and rests once
/// its scene is no longer warm.
#[test]
fn a_warm_scenes_sources_never_rest() {
    let engine = Engine::new();
    let control = connected(&engine);
    let scenes = vec![
        create("a"),
        waveform("on"),
        add("a", "i1", "on"),
        create("b"),
        waveform("off"),
        add("b", "i2", "off"),
    ];
    batch(&control, edits(scenes)).expect("created");
    assert!(engine.settle_sources(), "built");
    assert!(
        painted(&engine, "on", 10),
        "the program's waveform is painted"
    );
    assert_eq!(
        engine.resting("off"),
        Some(true),
        "b is neither drawn nor warm"
    );

    preview(&control, "b");
    assert_eq!(
        engine.resting("off"),
        Some(false),
        "the Preview scene is warm"
    );
    assert!(painted(&engine, "off", 5), "and its waveform is painted");

    preview(&control, "a");
    assert_eq!(engine.resting("off"), Some(true), "b is no longer warm");

    switch(&control, "b");
    switch(&control, "a");
    assert_eq!(
        engine.resting("off"),
        Some(false),
        "the scene shown last stays warm"
    );
}

fn warm_scenes(control: &dyn Control) -> Option<u32> {
    let response = block_on(control.call(Call::Query {
        query: Query::StudioGet,
    }))
    .expect("studio.get answers");
    match response.result {
        CallResult::Query {
            result: QueryResult::StudioGet { warm_scenes, .. },
        } => warm_scenes,
        other => panic!("studio.get answered {other:?}"),
    }
}

#[test]
fn the_warm_budget_drops_the_recent_scenes_and_is_kept_in_its_file() {
    let dir = std::env::temp_dir().join(format!("jstream-warm-budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("warm-scenes.json");
    let _ = std::fs::remove_file(&file);

    let engine = Engine::new().with_cpu_compositor().with_warm_file(&file);
    let hub = engine.render_hub();
    let control = connected(&engine);
    assert_eq!(warm_scenes(&control), Some(DEFAULT_WARM_SCENES));
    let scenes = vec![
        create("main"),
        create("b"),
        screen(),
        add("b", "shown", "screen"),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    assert!(engine.settle_sources(), "the capture sources were built");
    let warm = || hub.load_warm().len();

    switch(&control, "b");
    switch(&control, "main");
    assert_eq!(warm(), 1, "b was shown last, so it is warm");

    act(
        &control,
        Action::StudioSetWarm {
            scenes: 0,
            gpu_mib: None,
        },
    );
    assert_eq!(warm_scenes(&control), Some(0));
    assert_eq!(warm(), 0, "no recent scene is warm at 0");

    preview(&control, "b");
    assert_eq!(warm(), 1, "the Preview scene is warm even at 0");

    let refused = block_on(control.call(Call::Action {
        action: Action::StudioSetWarm {
            scenes: MAX_WARM_SCENES + 1,
            gpu_mib: None,
        },
    }))
    .expect_err("past the most");
    assert!(
        matches!(
            refused.protocol(),
            Some(ProtocolError::InvalidArgument { field, .. }) if field == "scenes"
        ),
        "{refused:?}"
    );
    assert_eq!(
        warm_scenes(&control),
        Some(0),
        "a refused budget changes nothing"
    );

    act(
        &control,
        Action::StudioSetWarm {
            scenes: 5,
            gpu_mib: None,
        },
    );
    drop(control);
    drop(engine);
    let again = Engine::new().with_warm_file(&file);
    assert_eq!(
        warm_scenes(&connected(&again)),
        Some(5),
        "the next engine reads the budget back"
    );
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

#[test]
fn a_kept_warm_scene_is_warm_before_it_is_shown() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let scenes = vec![
        create("main"),
        create("b"),
        screen(),
        add("b", "shown", "screen"),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    assert!(engine.settle_sources(), "the capture sources were built");
    assert_eq!(hub.load_warm().len(), 0, "b is neither preview nor shown");

    let keep_warm = |on: bool| Edit::SceneSetOptions {
        scene_id: SceneId::new("b"),
        options: jstream_protocol::SceneOptions {
            keep_warm: on,
            ..jstream_protocol::SceneOptions::default()
        },
    };
    batch(&control, edits(vec![keep_warm(true)])).expect("kept warm");
    assert_eq!(hub.load_warm().len(), 1, "b is kept warm");
    // A display capture has no frame size yet, so it counts at the canvas's 1920x1080,
    // about 8 MiB (ADR-0150).
    act(
        &control,
        Action::StudioSetWarm {
            scenes: 3,
            gpu_mib: Some(4),
        },
    );
    assert_eq!(hub.load_warm().len(), 0, "the GPU limit leaves b cold");
    act(
        &control,
        Action::StudioSetWarm {
            scenes: 3,
            gpu_mib: Some(0),
        },
    );
    assert_eq!(hub.load_warm().len(), 1, "and no limit brings it back");

    act(
        &control,
        Action::StudioSetWarm {
            scenes: 0,
            gpu_mib: None,
        },
    );
    assert_eq!(hub.load_warm().len(), 0, "a budget of 0 keeps only Preview");
    act(
        &control,
        Action::StudioSetWarm {
            scenes: 3,
            gpu_mib: None,
        },
    );
    batch(&control, edits(vec![keep_warm(false)])).expect("no longer");
    assert_eq!(hub.load_warm().len(), 0, "b is warm no more");
}

/// A `color` source on `scene` showing a stored `width` x `height` frame.
fn sized(engine: &Engine, control: &dyn Control, scene: &str, source: &str, size: [u32; 2]) {
    batch(
        control,
        edits(vec![
            Edit::SourceCreate {
                source_id: SourceId::new(source),
                name: source.into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
            add(scene, &format!("{scene}_{source}"), source),
        ]),
    )
    .expect("a sized source");
    let pixels = vec![0; (size[0] * size[1] * 4) as usize];
    engine
        .set_source_frame(&SourceId::new(source), size[0], size[1], &pixels)
        .expect("a frame");
}

/// `profile.get`'s `warm`: each scene's estimated bytes, and whether it is cold.
fn warm_profile(control: &dyn Control) -> Vec<(String, u64, bool)> {
    let response = block_on(control.call(Call::Query {
        query: Query::ProfileGet {
            seconds: None,
            top: None,
        },
    }))
    .expect("profile.get answers");
    match response.result {
        CallResult::Query {
            result: QueryResult::ProfileGet { profile },
        } => profile
            .warm
            .into_iter()
            .map(|scene| (scene.scene_id.to_string(), scene.gpu_bytes, scene.cold))
            .collect(),
        other => panic!("profile.get answered {other:?}"),
    }
}

/// The GPU-byte limit (ADR-0150) leaves cold the first scene past it and every one
/// after, never the Preview scene, and a source an earlier warm scene holds counts once.
#[test]
fn the_gpu_limit_evicts_from_the_bottom_but_keeps_preview() {
    const MIB: u64 = 1 << 20;
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![create("main"), create("a"), create("b"), create("c")]),
    )
    .expect("scenes");
    sized(&engine, &control, "a", "big", [1024, 1024]);
    sized(&engine, &control, "b", "half", [1024, 512]);
    sized(&engine, &control, "c", "small", [64, 64]);
    // c also draws b's source, which b holds when it is warm.
    batch(&control, edits(vec![add("c", "c_half", "half")])).expect("shared");
    let keep_warm = |scene: &str| Edit::SceneSetOptions {
        scene_id: SceneId::new(scene),
        options: jstream_protocol::SceneOptions {
            keep_warm: true,
            ..jstream_protocol::SceneOptions::default()
        },
    };
    batch(&control, edits(vec![keep_warm("b"), keep_warm("c")])).expect("kept warm");
    preview(&control, "a");
    let small = 64 * 64 * 4;
    let set = |gpu_mib| {
        act(
            &control,
            Action::StudioSetWarm {
                scenes: 3,
                gpu_mib: Some(gpu_mib),
            },
        );
    };

    assert_eq!(
        warm_profile(&control),
        [
            ("a".into(), 4 * MIB, false),
            ("b".into(), 2 * MIB, false),
            ("c".into(), small, false),
        ],
        "no limit by default; c adds only its own source"
    );

    set(7);
    assert_eq!(
        warm_profile(&control),
        [
            ("a".into(), 4 * MIB, false),
            ("b".into(), 2 * MIB, false),
            ("c".into(), small, false),
        ],
        "all fit in 7 MiB"
    );

    set(5);
    assert_eq!(
        warm_profile(&control),
        [
            ("a".into(), 4 * MIB, false),
            ("b".into(), 2 * MIB, true),
            ("c".into(), 2 * MIB + small, true),
        ],
        "b is past 5 MiB, so b and everything after it is cold, and c would hold b's source"
    );

    set(1);
    assert_eq!(
        warm_profile(&control).first(),
        Some(&("a".into(), 4 * MIB, false)),
        "the Preview scene stays warm past the limit"
    );
    let response = block_on(control.call(Call::Query {
        query: Query::StudioGet,
    }))
    .expect("studio.get answers");
    assert!(
        matches!(
            response.result,
            CallResult::Query {
                result: QueryResult::StudioGet {
                    warm_gpu_mib: Some(1),
                    ..
                }
            }
        ),
        "studio.get reports the limit"
    );

    act(
        &control,
        Action::StudioSetWarm {
            scenes: 3,
            gpu_mib: None,
        },
    );
    assert!(
        warm_profile(&control)[1].2,
        "a call without gpu_mib keeps the limit"
    );
    let refused = block_on(control.call(Call::Action {
        action: Action::StudioSetWarm {
            scenes: 3,
            gpu_mib: Some(jstream_protocol::MAX_WARM_GPU_MIB + 1),
        },
    }))
    .expect_err("past the largest limit");
    assert!(
        matches!(refused.protocol(), Some(ProtocolError::InvalidArgument { field, .. }) if field == "gpu_mib"),
        "{refused:?}"
    );
}

/// A reflection probe (ADR-0170 decision 3) counts its capture toward the warm scenes'
/// GPU memory, its panorama and six faces at the face size it is set to, in a scene
/// whose surfaces reflect, and only there.
#[test]
fn a_reflection_probe_counts_its_capture() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    batch(&control, edits(vec![create("main"), create("a")])).expect("scenes");
    batch(
        &control,
        edits(vec![
            Edit::SourceCreate {
                source_id: SourceId::new("probe"),
                name: "probe".into(),
                kind: SourceKind::Builtin {
                    kind: "reflection_probe".into(),
                },
                settings: [("resolution".to_owned(), serde_json::json!("128"))]
                    .into_iter()
                    .collect(),
                duplicated_from: None,
            },
            add("a", "a_probe", "probe"),
        ]),
    )
    .expect("a probe");
    preview(&control, "a");
    let capture = 128 * 128 * 14 * 8;
    let bytes_of_a = |control: &dyn Control| {
        warm_profile(control)
            .into_iter()
            .find(|(scene, ..)| scene == "a")
            .map(|(_, bytes, _)| bytes)
    };
    // Before the probe's first frame its size is read as the canvas's, so wait until
    // it reports its own.
    let sized = super::audio::eventually(|| {
        matches!(
            super::query(&control, Query::SourceSizes),
            Ok(QueryResult::SourceSizes { sources })
                if sources
                    .iter()
                    .any(|size| size.source_id == SourceId::new("probe") && size.size.is_some())
        )
    });
    assert!(sized, "the probe reports its size");
    // A scene whose surfaces don't reflect captures nothing, so turning its
    // reflections on adds the capture to what its sources hold.
    let plain = bytes_of_a(&control).expect("a is warm");
    batch(
        &control,
        edits(vec![Edit::SceneSetOptions {
            scene_id: SceneId::new("a"),
            options: jstream_protocol::SceneOptions {
                reflections: true,
                ..jstream_protocol::SceneOptions::default()
            },
        }]),
    )
    .expect("reflections");
    let reflective = bytes_of_a(&control).expect("a is warm");
    assert!(reflective >= plain + capture, "{reflective} after {plain}");
}

/// ADR-0177 decision 5: the 3D model a warm scene's source shows is published for the
/// program stage to keep uploaded, and no longer once its scene isn't warm.
#[test]
fn a_warm_scenes_model_is_published_for_the_program_stage() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let cube = Edit::SourceCreate {
        source_id: SourceId::new("cube"),
        name: "Cube".into(),
        kind: SourceKind::Builtin {
            kind: "model".into(),
        },
        settings: jstream_protocol::Settings(
            [("shape".to_owned(), json!("cube"))].into_iter().collect(),
        ),
        duplicated_from: None,
    };
    batch(
        &control,
        edits(vec![
            create("main"),
            create("a"),
            create("b"),
            cube,
            add("a", "a_cube", "cube"),
        ]),
    )
    .expect("scenes");
    assert!(hub.load_warm_models().is_empty(), "no scene is warm yet");

    assert!(engine.settle_sources(), "the sources were built in time");
    preview(&control, "a");
    let models = hub.load_warm_models();
    let model = models
        .get(&SourceId::new("cube"))
        .expect("the Preview scene's model is published");
    assert!(!model.primitives().is_empty());
    preview(&control, "a");
    assert!(
        std::sync::Arc::ptr_eq(&models, &hub.load_warm_models()),
        "published again only when a model changed"
    );

    preview(&control, "b");
    assert!(hub.load_warm_models().is_empty(), "a is no longer warm");
}

/// The upcoming scene a show runs to next (alpha.13 ST6) stays warm past a budget of 0
/// and past the GPU limit, as Preview does, until it is cleared or deleted.
#[test]
fn the_upcoming_scene_is_warm_past_the_budget_and_the_gpu_limit() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let scenes = vec![
        create("main"),
        create("b"),
        screen(),
        add("b", "shown", "screen"),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    assert!(engine.settle_sources(), "the capture sources were built");
    // A display capture counts at the canvas's 1920x1080, about 8 MiB (ADR-0150).
    act(
        &control,
        Action::StudioSetWarm {
            scenes: 0,
            gpu_mib: Some(4),
        },
    );
    assert_eq!(hub.load_warm().len(), 0, "b is neither preview nor shown");

    engine.set_upcoming(Some("b")).expect("b is upcoming");
    assert_eq!(hub.load_warm().len(), 1, "upcoming, b is warm past both");
    engine.set_upcoming(None).expect("cleared");
    assert_eq!(hub.load_warm().len(), 0, "cleared, it is cold again");

    assert!(matches!(
        engine.set_upcoming(Some("ghost")),
        Err(ProtocolError::NotFound { .. })
    ));
    engine.set_upcoming(Some("b")).expect("b is upcoming");
    batch(
        &control,
        edits(vec![Edit::SceneDelete {
            scene_id: SceneId::new("b"),
        }]),
    )
    .expect("deleted");
    assert_eq!(
        hub.load_warm().len(),
        0,
        "a deleted scene is upcoming no more"
    );
}

/// The warm scenes `studio.get` reports (ADR-0288), as (scene, why, ready).
fn warm_report(control: &dyn Control) -> Vec<(String, jstream_protocol::WarmBy, bool)> {
    match super::query(control, Query::StudioGet) {
        Ok(QueryResult::StudioGet { warm, .. }) => warm
            .into_iter()
            .map(|scene| (scene.scene_id.as_str().to_owned(), scene.by, scene.ready))
            .collect(),
        other => panic!("studio.get answered {other:?}"),
    }
}

/// `scene.warm` (ADR-0288) keeps a scene warm past the count and the GPU limit until it
/// goes on program or `scene.cool` lets it go, reports it with why and once it is ready,
/// and sends `studio.warm_changed` for each change. Without a GPU context to share
/// there is nothing to draw ahead, so a scene is ready once its sources have settled.
#[test]
fn a_warmed_scene_is_warm_past_both_limits_until_it_goes_on_program() {
    use jstream_protocol::{Event, WarmBy};
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let scenes = vec![
        create("main"),
        create("b"),
        create("c"),
        screen(),
        add("b", "shown", "screen"),
    ];
    batch(&control, edits(scenes)).expect("scenes");
    assert!(engine.settle_sources(), "the capture sources were built");
    act(
        &control,
        Action::StudioSetWarm {
            scenes: 0,
            gpu_mib: Some(4),
        },
    );
    assert_eq!(hub.load_warm().len(), 0, "b is neither preview nor shown");
    assert!(
        warm_report(&control).is_empty(),
        "main is preview and program"
    );

    let mut events = control.events();
    act(
        &control,
        Action::SceneWarm {
            scene_id: SceneId::new("b"),
        },
    );
    assert_eq!(hub.load_warm().len(), 1, "warmed, b is warm past both");
    assert_eq!(
        warm_report(&control),
        [("b".to_owned(), WarmBy::Request, true)]
    );
    let changes: Vec<_> = super::drain(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            Event::StudioWarmChanged { warm } => Some(warm),
            _ => None,
        })
        .collect();
    assert_eq!(changes.len(), 1, "one change: b warm and ready");
    assert!(changes[0][0].ready);

    // Warming it again, or the program scene, changes nothing.
    act(
        &control,
        Action::SceneWarm {
            scene_id: SceneId::new("b"),
        },
    );
    act(
        &control,
        Action::SceneWarm {
            scene_id: SceneId::new("main"),
        },
    );
    assert_eq!(warm_report(&control).len(), 1);
    assert!(
        !super::drain(&mut events)
            .iter()
            .any(|event| matches!(event, Event::StudioWarmChanged { .. })),
        "nothing changed"
    );

    // On program, its request ends; leaving it, it is recent, which the count of 0
    // leaves cold.
    switch(&control, "b");
    assert_eq!(
        warm_report(&control),
        [("main".to_owned(), WarmBy::Preview, true)],
        "b is the program, and main is Preview"
    );
    switch(&control, "main");
    assert!(warm_report(&control).is_empty(), "b's request ended");

    act(
        &control,
        Action::SceneWarm {
            scene_id: SceneId::new("c"),
        },
    );
    assert_eq!(warm_report(&control).len(), 1);
    act(
        &control,
        Action::SceneCool {
            scene_id: SceneId::new("c"),
        },
    );
    assert!(warm_report(&control).is_empty(), "cooled");
    // Cooling a scene not warmed changes nothing.
    act(
        &control,
        Action::SceneCool {
            scene_id: SceneId::new("c"),
        },
    );

    for action in [
        Action::SceneWarm {
            scene_id: SceneId::new("ghost"),
        },
        Action::SceneCool {
            scene_id: SceneId::new("ghost"),
        },
    ] {
        let refused = block_on(control.call(Call::Action { action })).expect_err("no ghost");
        assert!(
            matches!(refused.protocol(), Some(ProtocolError::NotFound { .. })),
            "{refused:?}"
        );
    }

    // A deleted scene's request goes with it.
    act(
        &control,
        Action::SceneWarm {
            scene_id: SceneId::new("c"),
        },
    );
    batch(
        &control,
        edits(vec![Edit::SceneDelete {
            scene_id: SceneId::new("c"),
        }]),
    )
    .expect("deleted");
    assert!(warm_report(&control).is_empty());
}

/// A keyframe scene is warmed through its parent, so `scene.warm` refuses it; warming
/// one more than the most lets go of the one warmed longest ago.
#[test]
fn warming_refuses_a_keyframe_and_keeps_the_most_recent_requests() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut scenes = vec![create("main")];
    let names: Vec<String> = (0..=MAX_WARM_SCENES).map(|n| format!("s{n}")).collect();
    scenes.extend(names.iter().map(|name| create(name)));
    scenes.push(Edit::SceneCreateVariant {
        scene_id: SceneId::new("s0_wide"),
        variant_of: SceneId::new("s0"),
        name: "Wide".into(),
    });
    batch(&control, edits(scenes)).expect("scenes");

    let refused = block_on(control.call(Call::Action {
        action: Action::SceneWarm {
            scene_id: SceneId::new("s0_wide"),
        },
    }))
    .expect_err("a keyframe scene");
    assert!(
        matches!(
            refused.protocol(),
            Some(ProtocolError::InvalidArgument { field, .. }) if field == "scene_id"
        ),
        "{refused:?}"
    );

    for name in &names {
        act(
            &control,
            Action::SceneWarm {
                scene_id: SceneId::new(name),
            },
        );
    }
    let warm: Vec<String> = warm_report(&control)
        .into_iter()
        .map(|(id, _, _)| id)
        .collect();
    assert_eq!(warm.len(), MAX_WARM_SCENES as usize);
    assert_eq!(
        warm.first().map(String::as_str),
        Some("s1"),
        "s0 was let go"
    );
    assert_eq!(warm.last(), names.last());
}
