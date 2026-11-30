//! Studio mode and transitions (T1, ADR-0029): a switch resolves its preset, the program
//! mix draws the transition until it ends on the media clock, a switch mid-way starts
//! from what is on screen, and preview is set without touching program.

use super::{add, batch, block_on, connected, create, drain, edits, query};
use crate::Engine;
use jstream_control::{Control, ControlError};
use jstream_media::Timebase;
use jstream_platform::fake::FakeClock;
use jstream_protocol::{
    Action, Batch, Call, Easing, Edit, Event, Query, QueryResult, SceneId, Settings, SourceId,
    SourceKind, TransitionPresetId, TransitionStarted,
};
use serde_json::json;
use std::sync::Arc;

fn colour(id: &str) -> Edit {
    let settings = [
        ("color", json!("#ff0000ff")),
        ("width", json!(2)),
        ("height", json!(2)),
    ];
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: Settings(
            settings
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        ),
        duplicated_from: None,
    }
}

fn preset(id: &str, kind: &str, duration_ms: u32) -> Edit {
    Edit::TransitionCreate {
        preset_id: TransitionPresetId::new(id),
        name: id.into(),
        kind: kind.into(),
        duration_ms,
        easing: Easing::Linear,
        settings: Settings::default(),
    }
}

fn switch(control: &dyn Control, scene: &str, preset: Option<&str>) -> Result<(), ControlError> {
    let action = Action::SceneSwitch {
        scene_id: SceneId::new(scene),
        preset_id: preset.map(TransitionPresetId::new),
        via: Vec::new(),
    };
    block_on(control.call(Call::Action { action })).map(|_| ())
}

/// The preset and length each `studio.changed` in `events` reports.
fn started(events: Vec<Event>) -> Vec<Option<(String, u32)>> {
    events
        .into_iter()
        .filter_map(|event| match event {
            Event::StudioChanged { transition, .. } => Some(transition.map(
                |TransitionStarted {
                     preset_id,
                     duration_ms,
                 }| (preset_id.as_str().to_owned(), duration_ms),
            )),
            _ => None,
        })
        .collect()
}

/// Three scenes, each placing one colour source of its own, built and shown, on an
/// engine whose media clock the test moves.
fn studio() -> (Engine, FakeClock) {
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            create("c"),
            colour("red"),
            colour("green"),
            colour("blue"),
            add("a", "a1", "red"),
            add("b", "b1", "green"),
            add("c", "c1", "blue"),
            preset("fade", "fade", 400),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    (engine, clock)
}

#[test]
fn a_fade_draws_on_program_until_it_ends_on_the_clock() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let mut events = control.events();
    let hub = engine.render_hub();

    switch(&control, "b", Some("fade")).expect("switch");
    assert_eq!(started(drain(&mut events)), [Some(("fade".into(), 400))]);
    let shot = hub.load();
    assert_eq!(shot.shot().program(), Some(&SceneId::new("b")));
    assert_eq!(
        shot.shot().transition_tracks(),
        Some(2),
        "a1 leaves, b1 arrives"
    );

    clock.advance(399_000);
    engine.replan();
    assert_eq!(
        hub.load().shot().transition_tracks(),
        Some(2),
        "still running"
    );
    clock.advance(1_000);
    engine.replan();
    assert_eq!(hub.load().shot().transition_tracks(), None, "ended");
    assert_eq!(hub.load().shot().program(), Some(&SceneId::new("b")));

    // The default preset is the initial `cut`: no transition at all, and the new
    // scene is on program on this frame, not after a blend (#1209).
    switch(&control, "a", None).expect("cut back");
    assert_eq!(started(drain(&mut events)), [Some(("cut".into(), 0))]);
    let shot = hub.load();
    assert_eq!(shot.shot().transition_tracks(), None);
    assert_eq!(shot.shot().program(), Some(&SceneId::new("a")));
    clock.advance(frame_us());
    engine.replan();
    let shot = hub.load();
    assert_eq!(
        shot.shot().transition_tracks(),
        None,
        "the next frame is still a cut"
    );
    assert_eq!(shot.shot().program(), Some(&SceneId::new("a")));
}

/// #1209: a fresh collection's Cut lasts no time, and a `cut` saved with a duration
/// still reports 0 and shows the new scene at once.
#[test]
fn a_cut_is_instant_even_when_its_preset_stores_a_duration() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let mut events = control.events();
    match query(&control, Query::StateGet) {
        Ok(QueryResult::StateGet { transitions, .. }) => {
            let preset = transitions
                .presets
                .iter()
                .find(|preset| preset.preset_id.as_str() == "cut")
                .expect("the initial cut");
            assert_eq!(preset.duration_ms, 0, "a fresh Cut stores no duration");
            assert_eq!(transitions.default.as_str(), "cut");
        }
        other => panic!("not state.get: {other:?}"),
    }
    batch(&control, edits(vec![preset("held", "cut", 300)]))
        .expect("a cut that still stores 300 ms");
    drain(&mut events);
    switch(&control, "b", Some("held")).expect("switch");
    assert_eq!(started(drain(&mut events)), [Some(("held".into(), 0))]);
    let hub = engine.render_hub();
    assert_eq!(hub.load().shot().program(), Some(&SceneId::new("b")));
    assert_eq!(hub.load().shot().transition_tracks(), None);
    clock.advance(frame_us());
    engine.replan();
    assert_eq!(hub.load().shot().transition_tracks(), None);
    assert_eq!(hub.load().shot().program(), Some(&SceneId::new("b")));
}

/// One base frame, in microseconds: long enough that a 300 ms blend would still be running.
fn frame_us() -> u64 {
    1_000_000 / 30
}

#[test]
fn a_switch_takes_the_named_preset_then_transition_in_then_transition_out() {
    let (engine, _clock) = studio();
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        edits(vec![
            preset("in", "fade", 100),
            preset("out", "fade", 200),
            Edit::SceneSetTransitions {
                scene_id: SceneId::new("b"),
                transition_in: Some(TransitionPresetId::new("in")),
                transition_out: None,
            },
            Edit::SceneSetTransitions {
                scene_id: SceneId::new("a"),
                transition_in: None,
                transition_out: Some(TransitionPresetId::new("out")),
            },
        ]),
    )
    .expect("overrides");
    drain(&mut events);

    switch(&control, "b", None).expect("b's transition_in wins over a's transition_out");
    switch(&control, "a", Some("fade")).expect("a named preset wins");
    switch(&control, "c", None).expect("a's transition_out");
    switch(&control, "a", None).expect("the default");
    assert_eq!(
        started(drain(&mut events)),
        [
            Some(("in".into(), 100)),
            Some(("fade".into(), 400)),
            Some(("out".into(), 200)),
            Some(("cut".into(), 0)),
        ]
    );

    let error = switch(&control, "b", Some("ghost")).expect_err("no such preset");
    assert_eq!(error.protocol().map(|e| e.code()), Some("not_found"));
    assert_eq!(drain(&mut events), []);
    // Switching to the scene already on program does nothing, whatever the preset.
    switch(&control, "a", Some("fade")).expect("same scene");
    assert_eq!(drain(&mut events), []);
}

#[test]
fn a_switch_mid_transition_starts_from_what_is_on_screen() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let hub = engine.render_hub();

    switch(&control, "b", Some("fade")).expect("to b");
    clock.advance(100_000);
    switch(&control, "c", Some("fade")).expect("retarget to c");
    // a1 and b1 are both partly on screen at 100 ms; both leave, and c1 arrives.
    assert_eq!(hub.load().shot().transition_tracks(), Some(3));
    assert_eq!(hub.load().shot().program(), Some(&SceneId::new("c")));

    clock.advance(400_000);
    engine.replan();
    assert_eq!(hub.load().shot().transition_tracks(), None);
}

#[test]
fn preview_is_set_apart_from_program() {
    let (engine, _clock) = studio();
    let control = connected(&engine);
    let mut events = control.events();
    let studio = |control: &dyn Control| match query(control, Query::StudioGet) {
        Ok(QueryResult::StudioGet {
            program_scene,
            preview_scene,
            ..
        }) => (program_scene, preview_scene),
        other => panic!("not a studio result: {other:?}"),
    };
    let scene = |id: &str| Some(SceneId::new(id));
    assert_eq!(studio(&control), (scene("a"), scene("a")));

    let action = Action::StudioSetPreview {
        scene_id: SceneId::new("c"),
    };
    block_on(control.call(Call::Action { action })).expect("preview c");
    assert_eq!(studio(&control), (scene("a"), scene("c")));
    assert!(matches!(
        drain(&mut events).as_slice(),
        [
            Event::StudioChanged {
                preview_scene: Some(_),
                transition: None,
                ..
            },
            Event::StudioWarmChanged { .. }
        ]
    ));
    assert_eq!(
        engine.render_hub().load().shot().program(),
        scene("a").as_ref()
    );

    // Deleting the preview scene puts the first scene on preview.
    batch(
        &control,
        Batch::single(Edit::SceneDelete {
            scene_id: SceneId::new("c"),
        }),
    )
    .expect("delete c");
    assert_eq!(studio(&control), (scene("a"), scene("a")));
}

/// A `color` source `id` of `hex` covering a 1920x1080 canvas.
pub(super) fn fill(id: &str, hex: &str) -> Edit {
    let settings = [
        ("color", json!(hex)),
        ("width", json!(1920)),
        ("height", json!(1080)),
    ];
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: Settings(
            settings
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        ),
        duplicated_from: None,
    }
}

/// The centre pixel of the program mix, or `None` without an adapter.
pub(super) fn centre(control: &dyn Control) -> Option<[u8; 4]> {
    let result = match query(control, Query::VideoSnapshot) {
        Ok(result) => result,
        Err(error) if error.protocol().is_some_and(crate::snapshot::is_no_adapter) => {
            if std::env::var_os("CI").is_some() {
                panic!("CI has no wgpu adapter: {error}");
            }
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!("jstream-core: skipping transition GPU test, no adapter: {error}\n"),
            );
            return None;
        }
        Err(error) => panic!("video.snapshot failed: {error}"),
    };
    let QueryResult::VideoSnapshot { png, .. } = result else {
        panic!("not a snapshot: {result:?}");
    };
    let bytes = crate::snapshot::decode_base64(&png).expect("png is base64");
    let (width, height, rgba) = crate::snapshot::decode_png(&bytes).expect("png decodes");
    let i = ((height / 2) as usize * width as usize + (width / 2) as usize) * 4;
    Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
}

/// `video.snapshot` mid-fade shows both scenes mixed, and once the fade ends only the
/// new one. A missing software adapter skips the test, and fails it when `CI` is set.
#[test]
fn a_snapshot_mid_fade_mixes_both_scenes() {
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            fill("red", "#ff0000ff"),
            fill("green", "#00ff00ff"),
            add("a", "a1", "red"),
            add("b", "b1", "green"),
            preset("fade", "fade", 400),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let Some(before) = centre(&control) else {
        return;
    };
    assert_eq!(before, [0xff, 0, 0, 0xff]);

    switch(&control, "b", Some("fade")).expect("switch");
    clock.advance(200_000);
    let [red, green, blue, _] = centre(&control).expect("an adapter");
    assert!(
        (32..224).contains(&red) && (32..224).contains(&green) && blue == 0,
        "half-way, red and green are mixed: {red} {green} {blue}"
    );

    clock.advance(200_000);
    assert_eq!(centre(&control), Some([0, 0xff, 0, 0xff]), "the fade ended");
}

/// `video.snapshot` mid-Move between two keyframes whose item effect differs only in
/// its settings draws the settings blended (ADR-0127): a `color_correction` multiplying
/// red by white on one side and by black on the other is about half red halfway.
#[test]
fn a_snapshot_mid_move_draws_blended_effect_settings() {
    use jstream_protocol::{FilterChain, FilterId, FilterInfo, FilterOwner, ItemId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    let multiply = |hex: &str| -> Settings { [("multiply", json!(hex))].into_iter().collect() };
    batch(
        &control,
        edits(vec![
            create("a"),
            fill("red", "#ff0000ff"),
            add("a", "a1", "red"),
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("a"),
                name: "K".into(),
            },
            preset("move", "move", 400),
            Edit::FilterAdd {
                owner: FilterOwner::Item {
                    item_id: ItemId::new("a1"),
                },
                chain: FilterChain::Video,
                filter_id: FilterId::new("grade"),
                kind: "color_correction".into(),
                settings: multiply("#ffffff"),
                enabled: None,
                index: None,
            },
            Edit::ItemSetEffects {
                scene_id: SceneId::new("k"),
                item_id: ItemId::new("a1"),
                effects: vec![FilterInfo {
                    filter_id: FilterId::new("grade"),
                    kind: "color_correction".into(),
                    enabled: true,
                    settings: multiply("#000000"),
                }],
            },
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    switch(&control, "a", None).expect("switch");
    let Some(before) = centre(&control) else {
        return;
    };
    assert_eq!(before[0], 0xff, "{before:?}");
    switch(&control, "k", Some("move")).expect("switch");
    clock.advance(200_000);
    let [red, green, blue, alpha] = centre(&control).expect("an adapter");
    assert!(
        (32..224).contains(&red) && green == 0 && blue == 0 && alpha == 0xff,
        "halfway, the multiply is about grey: {red} {green} {blue} {alpha}"
    );
    clock.advance(200_000);
    let [red, ..] = centre(&control).expect("an adapter");
    assert!(red < 8, "the Move ended on black: {red}");
}

/// A scene with a scene filter (ADR-0065 §6) is one picture in a transition: it arrives
/// and leaves as one track however many items it has, and pairs with nothing.
#[test]
fn a_scene_with_a_filter_transitions_as_one_picture() {
    use jstream_protocol::{FilterChain, FilterId, FilterOwner};
    let (engine, clock) = studio();
    let control = connected(&engine);
    let hub = engine.render_hub();
    batch(
        &control,
        edits(vec![
            add("b", "b2", "blue"),
            add("b", "b3", "red"),
            Edit::FilterAdd {
                owner: FilterOwner::Scene {
                    scene_id: SceneId::new("b"),
                },
                chain: FilterChain::Video,
                filter_id: FilterId::new("grade"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("b filtered");

    switch(&control, "b", Some("fade")).expect("to b");
    assert_eq!(
        hub.load().shot().transition_tracks(),
        Some(2),
        "a1 leaves, and b arrives whole"
    );
    clock.advance(400_000);
    engine.replan();
    assert_eq!(hub.load().shot().transition_tracks(), None);
    switch(&control, "a", Some("fade")).expect("back to a");
    assert_eq!(
        hub.load().shot().transition_tracks(),
        Some(2),
        "b leaves whole, and a1 arrives"
    );
}

/// A Move pairs two placements of a source only when their effects match (ADR-0065
/// §6): `a1` and `b1` both place `red`, and pair until `b1` gets an effect.
#[test]
fn a_move_pairs_items_only_when_their_effects_match() {
    use jstream_protocol::{FilterChain, FilterId, FilterOwner, ItemId};
    let (engine, clock) = studio();
    let control = connected(&engine);
    let hub = engine.render_hub();
    batch(
        &control,
        edits(vec![
            preset("move", "move", 400),
            Edit::ItemSetSource {
                item_id: ItemId::new("b1"),
                source_id: SourceId::new("red"),
            },
        ]),
    )
    .expect("b1 places red");
    switch(&control, "b", Some("move")).expect("to b");
    assert_eq!(
        hub.load().shot().transition_tracks(),
        Some(1),
        "a1 glides to b1"
    );
    clock.advance(400_000);
    engine.replan();

    batch(
        &control,
        edits(vec![Edit::FilterAdd {
            owner: FilterOwner::Item {
                item_id: ItemId::new("a1"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("sharp"),
            kind: "sharpen".into(),
            settings: Settings::default(),
            enabled: None,
            index: None,
        }]),
    )
    .expect("a1 sharpened");
    switch(&control, "a", Some("move")).expect("back to a");
    assert_eq!(
        hub.load().shot().transition_tracks(),
        Some(2),
        "b1 leaves and a1 arrives: their effects differ"
    );
}

/// A nested scene is flattened into its items for a Move only while it and they all
/// draw `normal` (ADR-0082 §5): its items blend with its own layer, so flattening one
/// with a blend mode would draw something else. Flattened, `n1` in the nested scene
/// pairs with `a1`, both placing `red`; whole, nothing pairs.
#[test]
fn a_nested_scene_with_a_blend_mode_moves_as_one_picture() {
    use jstream_protocol::{BlendMode, ItemId};
    let (engine, clock) = studio();
    let control = connected(&engine);
    let hub = engine.render_hub();
    batch(
        &control,
        edits(vec![
            preset("move", "move", 400),
            create("n"),
            Edit::SourceCreate {
                source_id: SourceId::new("nest"),
                name: "nest".into(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new("n"),
                },
                settings: Settings::default(),
                duplicated_from: None,
            },
            add("n", "n1", "red"),
            add("b", "b2", "nest"),
        ]),
    )
    .expect("b nests n");
    let set = |item: &str, blend: BlendMode| {
        batch(
            &control,
            edits(vec![Edit::ItemSetBlend {
                item_id: ItemId::new(item),
                blend,
            }]),
        )
        .expect("blend set");
    };
    let tracks = |to: &str| {
        switch(&control, to, Some("move")).expect("switched");
        let tracks = hub.load().shot().transition_tracks();
        clock.advance(400_000);
        engine.replan();
        tracks
    };
    assert_eq!(tracks("b"), Some(2), "a1 glides to n1, and b1 arrives");
    assert_eq!(tracks("a"), Some(2));
    set("n1", BlendMode::Multiply);
    assert_eq!(tracks("b"), Some(3), "a1 leaves, b1 and n arrive");
    assert_eq!(tracks("a"), Some(3));
    set("n1", BlendMode::Normal);
    set("b2", BlendMode::Screen);
    assert_eq!(tracks("b"), Some(3), "n is placed with a mode");
}

/// The shot planned when a transition ends draws an item's effects (ADR-0065 §5): the
/// program scene is planned again with each item's box and its effects' chain, not a
/// box the transition left without its chain (#960).
#[test]
fn an_items_effects_run_once_a_transition_onto_its_scene_ends() {
    use jstream_protocol::{FilterChain, FilterId, FilterOwner, ItemId};
    let (engine, clock) = studio();
    let control = connected(&engine);
    let hub = engine.render_hub();
    batch(
        &control,
        edits(vec![Edit::FilterAdd {
            owner: FilterOwner::Item {
                item_id: ItemId::new("b1"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("sharp"),
            kind: "sharpen".into(),
            settings: Settings::default(),
            enabled: None,
            index: None,
        }]),
    )
    .expect("b1 sharpened");
    switch(&control, "b", Some("fade")).expect("to b");
    assert!(
        hub.load().shot().transition_tracks().is_some(),
        "a fade runs"
    );
    clock.advance(400_000);
    engine.replan();
    let shot = hub.load();
    let shot = shot.shot();
    assert_eq!(shot.transition_tracks(), None, "the fade ended");
    assert!(
        shot.item_chain(&SceneId::new("b"), &ItemId::new("b1"))
            .is_some(),
        "b1's effects are planned"
    );
    assert_eq!(shot.chain_cost([]).item_effects, 1, "and run each frame");
}

/// A `stinger` preset (`scene`, `cut_ms`).
fn stinger(id: &str, scene: Option<&str>, duration_ms: u32, cut_ms: u32) -> Edit {
    let mut settings = Settings::default();
    if let Some(scene) = scene {
        settings.insert("scene", json!({"type": "scene", "scene_id": scene}));
    }
    settings.insert("cut_ms", json!(cut_ms));
    Edit::TransitionCreate {
        preset_id: TransitionPresetId::new(id),
        name: id.into(),
        kind: "stinger".into(),
        duration_ms,
        easing: Easing::Linear,
        settings,
    }
}

/// A stinger draws the old scene, then the new one from its cut point, and its own
/// scene's items over both until it ends; without a scene it cuts at the cut point.
#[test]
fn a_stinger_plays_its_scene_over_the_cut() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            stinger("sting", Some("c"), 1000, 400),
            stinger("bare", None, 600, 600),
        ]),
    )
    .expect("presets");
    let mut events = control.events();
    let hub = engine.render_hub();

    switch(&control, "b", Some("sting")).expect("switch");
    assert_eq!(started(drain(&mut events)), [Some(("sting".into(), 1000))]);
    assert_eq!(
        hub.load().shot().transition_tracks(),
        Some(3),
        "a1 until the cut, b1 from it, and c1 over both"
    );
    clock.advance(999_000);
    engine.replan();
    assert_eq!(hub.load().shot().transition_tracks(), Some(3), "running");
    clock.advance(1_000);
    engine.replan();
    assert_eq!(hub.load().shot().transition_tracks(), None, "ended");

    switch(&control, "a", Some("bare")).expect("switch");
    assert_eq!(started(drain(&mut events)), [Some(("bare".into(), 600))]);
    assert_eq!(hub.load().shot().transition_tracks(), Some(2));
}

/// What a stinger draws, read back from the program mix: the stinger scene comes in over
/// the old picture, the picture under it changes at the cut, and it goes again.
#[test]
fn a_snapshot_shows_the_stinger_cover_the_cut() {
    let _gpu = super::one_gpu_test_at_a_time();
    use crate::snapshot::{decode_base64, decode_png, is_no_adapter};
    use std::io::Write;

    fn fill(id: &str, hex: &str) -> Edit {
        let settings = [
            ("color", json!(hex)),
            ("width", json!(1920)),
            ("height", json!(1080)),
        ];
        Edit::SourceCreate {
            source_id: SourceId::new(id),
            name: id.into(),
            kind: SourceKind::Builtin {
                kind: "color".into(),
            },
            settings: Settings(
                settings
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), v.clone()))
                    .collect(),
            ),
            duplicated_from: None,
        }
    }

    fn centre(control: &dyn Control) -> Option<[u8; 4]> {
        let result = match query(control, Query::VideoSnapshot) {
            Ok(result) => result,
            Err(error) if error.protocol().is_some_and(is_no_adapter) => {
                if std::env::var_os("CI").is_some() {
                    panic!("CI has no wgpu adapter: {error}");
                }
                let _ = writeln!(
                    std::io::stderr(),
                    "jstream-core: skipping stinger GPU test, no adapter: {error}"
                );
                return None;
            }
            Err(error) => panic!("video.snapshot failed: {error}"),
        };
        let QueryResult::VideoSnapshot { png, .. } = result else {
            panic!("not a snapshot: {result:?}");
        };
        let bytes = decode_base64(&png).expect("png is base64");
        let (width, height, rgba) = decode_png(&bytes).expect("png decodes");
        let i = ((height / 2) as usize * width as usize + (width / 2) as usize) * 4;
        Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
    }

    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            create("b"),
            create("s"),
            fill("red", "#ff0000ff"),
            fill("green", "#00ff00ff"),
            fill("blue", "#0000ffff"),
            add("a", "a1", "red"),
            add("b", "b1", "green"),
            add("s", "s1", "blue"),
            stinger("sting", Some("s"), 1000, 500),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let Some(before) = centre(&control) else {
        return;
    };
    assert_eq!(before, [0xff, 0, 0, 0xff]);

    switch(&control, "b", Some("sting")).expect("switch");
    clock.advance(250_000);
    let [red, green, blue, _] = centre(&control).expect("an adapter");
    assert!(
        (32..224).contains(&red) && green == 0 && (32..224).contains(&blue),
        "coming in over the old scene: {red} {green} {blue}"
    );
    clock.advance(250_000);
    assert_eq!(
        centre(&control),
        Some([0, 0, 0xff, 0xff]),
        "covering the cut"
    );
    clock.advance(250_000);
    let [red, green, blue, _] = centre(&control).expect("an adapter");
    assert!(
        red == 0 && (32..224).contains(&green) && (32..224).contains(&blue),
        "going over the new scene: {red} {green} {blue}"
    );
    clock.advance(250_000);
    assert_eq!(centre(&control), Some([0, 0xff, 0, 0xff]), "ended");
}

/// A scene camera at `x`, otherwise the framing camera (ADR-0094).
fn camera_at(x: f32) -> jstream_protocol::SceneCamera {
    let framing = jstream_protocol::SceneCamera::framing(jstream_protocol::Canvas::DEFAULT);
    jstream_protocol::SceneCamera {
        position: jstream_protocol::Vec3::new(x, 540.0, 1304.0).expect("finite"),
        ..framing
    }
}

fn set_camera(scene: &str, camera: Option<jstream_protocol::SceneCamera>) -> Edit {
    Edit::SceneSetCamera {
        scene_id: SceneId::new(scene),
        camera,
    }
}

/// A switch that cuts short a Fade between two cameras moves no camera: what was on
/// screen leaves through the camera each item had, and the new scene comes in through
/// its own, even by a `move` preset (ADR-0094 decision 7).
#[test]
fn a_switch_mid_fade_keeps_each_leaving_items_camera() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let (a, b, c) = (camera_at(900.0), camera_at(1000.0), camera_at(1100.0));
    batch(
        &control,
        edits(vec![
            set_camera("a", Some(a)),
            set_camera("b", Some(b)),
            set_camera("c", Some(c)),
            preset("move", "move", 400),
        ]),
    )
    .expect("cameras");
    let hub = engine.render_hub();

    switch(&control, "b", Some("fade")).expect("to b");
    assert_eq!(
        hub.load().shot().track_cameras(100.0),
        Some(vec![Some(a), Some(b)])
    );
    clock.advance(100_000);
    switch(&control, "c", Some("move")).expect("retarget to c");
    assert_eq!(
        hub.load().shot().track_cameras(0.0),
        Some(vec![Some(a), Some(b), Some(c)]),
        "a1 and b1 leave through their own cameras, c1 arrives through c's"
    );
    assert_eq!(
        hub.load().shot().track_cameras(200.0),
        Some(vec![Some(a), Some(b), Some(c)])
    );
}

/// A stinger's scene is seen through its own camera, or none, over both sides, and
/// keeps it when a switch cuts the stinger short (ADR-0094 decision 7).
#[test]
fn a_stingers_items_keep_their_scenes_camera() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let (a, b) = (camera_at(900.0), camera_at(1000.0));
    batch(
        &control,
        edits(vec![
            set_camera("a", Some(a)),
            set_camera("b", Some(b)),
            stinger("sting", Some("c"), 1000, 400),
        ]),
    )
    .expect("presets");
    let hub = engine.render_hub();

    switch(&control, "b", Some("sting")).expect("switch");
    assert_eq!(
        hub.load().shot().track_cameras(100.0),
        Some(vec![Some(a), Some(b), None]),
        "a 2D stinger scene over two 3D ones"
    );
    clock.advance(100_000);
    switch(&control, "a", Some("fade")).expect("cut it short");
    let cameras = hub.load().shot().track_cameras(0.0).expect("a fade");
    assert_eq!(
        cameras.last(),
        Some(&Some(a)),
        "a1 comes back through its camera"
    );
    assert!(
        cameras[..cameras.len() - 1].contains(&None),
        "the stinger's c1 leaves in 2D: {cameras:?}"
    );
    let runs = hub.load().shot().track_depth_runs().expect("a fade");
    assert_eq!(
        runs.iter().filter(|run| **run == 1).count(),
        1,
        "c1 keeps the stinger's own depth run as it leaves: {runs:?}"
    );

    clock.advance(1_000_000);
    engine.replan();
    batch(&control, edits(vec![set_camera("c", Some(b))])).expect("c in 3D");
    switch(&control, "b", Some("sting")).expect("switch");
    assert_eq!(
        hub.load().shot().track_cameras(100.0),
        Some(vec![Some(a), Some(b), Some(b)]),
        "a 3D stinger scene through its own camera"
    );
    // A stinger that cuts another short sorts its items apart from the held ones.
    clock.advance(100_000);
    switch(&control, "a", Some("sting")).expect("cut it short");
    let runs = hub.load().shot().track_depth_runs().expect("a stinger");
    assert!(
        runs.contains(&1) && runs.last() == Some(&2),
        "held c1 in run 1, the new stinger's c1 in run 2: {runs:?}"
    );
}

/// A Move cut short by another Move keeps moving one camera, from where it was, for
/// every track, so a third quick switch moves too (ADR-0094 decision 7).
#[test]
fn moves_cut_short_keep_moving_one_camera() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            set_camera("a", Some(camera_at(900.0))),
            set_camera("b", Some(camera_at(1000.0))),
            set_camera("c", Some(camera_at(1100.0))),
            preset("move", "move", 400),
        ]),
    )
    .expect("cameras");
    let hub = engine.render_hub();
    let one_camera = |elapsed_ms: f32| {
        let cameras = hub.load().shot().track_cameras(elapsed_ms).expect("moving");
        assert!(cameras.len() > 1, "{cameras:?}");
        assert!(
            cameras.windows(2).all(|pair| pair[0] == pair[1]),
            "one camera for every track: {cameras:?}"
        );
        cameras[0].map(|camera| camera.position.x.get())
    };

    switch(&control, "b", Some("move")).expect("to b");
    clock.advance(100_000);
    switch(&control, "c", Some("move")).expect("to c");
    assert_eq!(
        one_camera(0.0),
        Some(925.0),
        "from a quarter of the way to b"
    );
    clock.advance(100_000);
    switch(&control, "a", Some("move")).expect("back to a");
    let x = one_camera(0.0).expect("3D");
    assert!(x > 925.0 && x < 1100.0, "from on the way to c: {x}");
}

/// A scene camera's live aim turns the picture the program mix draws (ADR-0152): panned
/// 60° away, the canvas leaves the centre of the view, and aimed home again it is back.
/// A missing software adapter skips the test, and fails it when `CI` is set.
#[test]
fn a_scene_cameras_live_aim_turns_the_drawn_picture() {
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(Arc::new(clock.clone()));
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            fill("red", "#ff0000ff"),
            Edit::ItemAdd {
                scene_id: SceneId::new("a"),
                item_id: jstream_protocol::ItemId::new("a1"),
                source_id: SourceId::new("red"),
                transform: None,
                geometry: Some(
                    jstream_protocol::ItemGeometry::try_new(
                        jstream_protocol::Vec2::new(960.0, 540.0).expect("finite"),
                        jstream_protocol::Size::try_new(600.0, 600.0).expect("size"),
                    )
                    .expect("geometry"),
                ),
                opacity: None,
                blend: None,
            },
            set_camera(
                "a",
                Some(jstream_protocol::SceneCamera::framing(
                    jstream_protocol::Canvas::DEFAULT,
                )),
            ),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let aim = |pan: f32| Call::Action {
        action: Action::SceneAimCamera {
            scene_id: SceneId::new("a"),
            aim: jstream_protocol::CameraAim {
                pan_deg: jstream_protocol::Finite32::new(pan),
                ..Default::default()
            },
            speed: None,
        },
    };
    let Some(home) = centre(&control) else {
        return;
    };
    assert_eq!(home, [0xff, 0, 0, 0xff], "the red item fills the view");
    block_on(control.call(aim(60.0))).expect("pan away");
    clock.advance(2_000_000);
    let away = centre(&control).expect("drawn");
    assert_ne!(away, home, "the canvas left the centre of the view");
    block_on(control.call(aim(0.0))).expect("home");
    clock.advance(2_000_000);
    assert_eq!(centre(&control), Some(home), "back home");
}

/// An item shown with a transition on a keyframe scene of a 3D scene is seen, with the
/// rest of the scene, through the keyframe's camera while it appears, as it is before
/// and after: the switch keeps the one camera.
#[test]
fn an_item_shown_on_a_3d_keyframe_keeps_its_camera() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let (a, k) = (camera_at(900.0), camera_at(1100.0));
    batch(
        &control,
        edits(vec![
            set_camera("a", Some(a)),
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("a"),
                name: "K".into(),
            },
            set_camera("k", Some(k)),
            add("a", "a2", "green"),
            Edit::ItemSetVisible {
                item_id: jstream_protocol::ItemId::new("a2"),
                scene_id: None,
                visible: false,
            },
            Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("fade"),
            },
            // An effect: a2 is drawn in a box of its own.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Item {
                    item_id: jstream_protocol::ItemId::new("a2"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("fx"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("a keyframe with its own camera");
    switch(&control, "k", Some("fade")).expect("to k");
    clock.advance(1_000_000);
    engine.replan();
    let hub = engine.render_hub();
    assert_eq!(
        hub.load().shot().track_cameras(0.0),
        None,
        "k is on program"
    );

    let action = Action::ItemShow {
        item_id: jstream_protocol::ItemId::new("a2"),
        scene_id: None,
    };
    block_on(control.call(Call::Action { action })).expect("show a2");
    clock.advance(200_000);
    engine.replan();
    assert_eq!(
        hub.load().shot().track_cameras(200.0),
        Some(vec![Some(k), Some(k)]),
        "a1 stays and a2 appears through k's camera"
    );
}

/// An item shown on program in a 3D scene whose camera moves on its own (here a sway on
/// its roll) starts its Move from the camera the screen showed, the scene's camera moved
/// by its motion, not from the scene's camera without it: the held screen is moved by
/// the family's motion as the scene is, so the camera doesn't jump away and glide back.
#[test]
fn an_item_shown_on_a_moving_3d_camera_moves_the_screen_with_it() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let sway = jstream_protocol::CameraMotionModifier {
        mode: jstream_protocol::MappingMode::Add,
        modifier_id: "sway".into(),
        property: jstream_protocol::CameraProperty::Roll,
        kind: jstream_protocol::MotionKind::Drift {
            rate_per_s: jstream_protocol::Finite32::ONE,
            wrap: None,
        },
        clock: jstream_protocol::MotionClock::Engine,
        enabled: true,
        amount: None,
    };
    batch(
        &control,
        edits(vec![
            set_camera("a", Some(camera_at(900.0))),
            Edit::SceneSetCameraMotion {
                scene_id: SceneId::new("a"),
                motion: vec![sway],
            },
            add("a", "a2", "green"),
            Edit::ItemSetVisible {
                item_id: jstream_protocol::ItemId::new("a2"),
                scene_id: None,
                visible: false,
            },
            preset("move", "move", 400),
            Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("move"),
            },
        ]),
    )
    .expect("a 3D scene whose camera sways");
    switch(&control, "a", None).expect("to a");
    clock.advance(1_000_000);
    engine.replan();
    let hub = engine.render_hub();
    assert_eq!(
        hub.load().shot().held_camera_moves(),
        None,
        "a is on program"
    );
    let action = Action::ItemShow {
        item_id: jstream_protocol::ItemId::new("a2"),
        scene_id: None,
    };
    block_on(control.call(Call::Action { action })).expect("show a2");
    clock.advance(100_000);
    engine.replan();
    assert_eq!(
        hub.load().shot().held_camera_moves(),
        Some(true),
        "the screen's camera sways as the scene's does"
    );
}

/// #1797: the held screen of a by-item Move is moved from the time the shown end is
/// (`held`), not left at its modifiers' start. With a camera modifier on the `shown`
/// clock the two differ, so both ends being the same camera mid-Move pins that time.
#[test]
fn a_held_screen_moves_from_the_time_its_shown_end_does() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    let sway = jstream_protocol::CameraMotionModifier {
        mode: jstream_protocol::MappingMode::Add,
        modifier_id: "sway".into(),
        property: jstream_protocol::CameraProperty::Roll,
        kind: jstream_protocol::MotionKind::Drift {
            rate_per_s: jstream_protocol::Finite32::ONE,
            wrap: None,
        },
        clock: jstream_protocol::MotionClock::Shown,
        enabled: true,
        amount: None,
    };
    batch(
        &control,
        edits(vec![
            set_camera("a", Some(camera_at(900.0))),
            Edit::SceneSetCameraMotion {
                scene_id: SceneId::new("a"),
                motion: vec![sway],
            },
            add("a", "a2", "green"),
            Edit::ItemSetVisible {
                item_id: jstream_protocol::ItemId::new("a2"),
                scene_id: None,
                visible: false,
            },
            preset("move", "move", 400),
            Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("move"),
            },
        ]),
    )
    .expect("a 3D scene whose camera sways from when it is shown");
    switch(&control, "a", None).expect("to a");
    clock.advance(1_000_000);
    engine.replan();
    let action = Action::ItemShow {
        item_id: jstream_protocol::ItemId::new("a2"),
        scene_id: None,
    };
    block_on(control.call(Call::Action { action })).expect("show a2");
    let hub = engine.render_hub();
    let shot = hub.load();
    let shot = shot.shot();
    assert_eq!(shot.held_camera_moves(), Some(true), "a held screen");
    let (from, to) = shot.moved_end_cameras(200).expect("a Move runs");
    let (from, to) = (from.expect("a held end"), to.expect("a shown end"));
    let at_rest = shot
        .moved_end_cameras(0)
        .and_then(|(_, to)| to)
        .expect("a shown end");
    assert_ne!(to, at_rest, "the shown end sways on its shown clock");
    assert_eq!(from, to, "the held end sways from the same time");
}

/// A scene with a video chain is one picture in a transition (ADR-0065 §6), drawn by its
/// own camera: a Fade into or out of a 3D one draws that picture flat, through no camera,
/// so it isn't seen through its camera a second time.
#[test]
fn a_3d_scene_with_a_chain_fades_as_a_flat_picture() {
    let (engine, clock) = studio();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            set_camera("b", Some(camera_at(1000.0))),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("b"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("a 3D scene with a chain");
    let hub = engine.render_hub();
    switch(&control, "b", Some("fade")).expect("into it");
    assert_eq!(
        hub.load().shot().track_cameras(200.0),
        Some(vec![None, None]),
        "a1 leaves in 2D and b's picture comes in flat"
    );
    clock.advance(1_000_000);
    engine.replan();
    switch(&control, "a", Some("fade")).expect("out of it");
    assert_eq!(
        hub.load().shot().track_cameras(200.0),
        Some(vec![None, None]),
        "b's picture leaves flat"
    );
}
