//! A 3D scene's ground: an environment light that lays one draws it under
//! the scene's items, through the scene's camera, and one that doesn't draws nothing
//! new. Each test draws the program with `video.snapshot`; a missing software adapter
//! skips it, and fails it when `CI` is set.

use super::transitions::fill;
use super::{batch, connected, create, edits, query};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Canvas, Edit, FilterChain, FilterId, FilterOwner, Finite32, FitMode, ItemGeometry, ItemId,
    Query, QueryResult, SceneCamera, SceneId, Settings, SourceId, SourceKind, Vec2,
};
use serde_json::{Value, json};

/// The program's pixel at `(x, y)` on the 1920x1080 canvas, or `None` without an
/// adapter.
fn pixel(control: &dyn Control, x: u32, y: u32) -> Option<[u8; 4]> {
    let result = match query(control, Query::VideoSnapshot) {
        Ok(result) => result,
        Err(error) if error.protocol().is_some_and(crate::snapshot::is_no_adapter) => {
            if std::env::var_os("CI").is_some() {
                panic!("CI has no wgpu adapter: {error}");
            }
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!("jstream-core: skipping ground GPU test, no adapter: {error}\n"),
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
    let (x, y) = (x * width / 1920, y * height / 1080);
    let i = (y as usize * width as usize + x as usize) * 4;
    Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
}

fn light(id: &str, settings: Value) -> Edit {
    let Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "light".into(),
        },
        settings: Settings(map.into_iter().collect()),
        duplicated_from: None,
    }
}

fn place(item: &str, source: &str, geometry: Option<ItemGeometry>) -> Edit {
    Edit::ItemAdd {
        scene_id: SceneId::new("main"),
        item_id: ItemId::new(item),
        source_id: SourceId::new(source),
        transform: None,
        geometry,
        opacity: None,
        blend: None,
    }
}

/// Scene `main`, 3D through the framing camera, with an environment light of
/// `environment`'s settings, and a red card 200 px square in the bottom left corner.
fn scene(environment: Value) -> (Engine, crate::InProcessControl) {
    scene_on(Engine::new(), environment)
}

/// [`scene`] on `engine`.
fn scene_on(engine: Engine, environment: Value) -> (Engine, crate::InProcessControl) {
    let control = connected(&engine);
    let mut card = ItemGeometry::covering_canvas(1920, 1080).expect("a canvas");
    let finite = |v: f32| Finite32::new(v).expect("finite");
    card.center = Vec2 {
        x: finite(100.0),
        y: finite(980.0),
    };
    card.size.width = finite(200.0);
    card.size.height = finite(200.0);
    card.fit_mode = FitMode::Stretch;
    batch(
        &control,
        edits(vec![
            create("main"),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
            },
            light("sky", environment),
            fill("red", "#ff0000ff"),
            place("sky_item", "sky", None),
            place("card", "red", Some(card)),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    (engine, control)
}

/// A grass ground under the framing camera covers the canvas below the horizon in
/// green, leaves the sky above it as it was, and stays under the scene's card.
#[test]
fn a_ground_draws_below_the_horizon_and_under_the_items() {
    let (_engine, control) = scene(json!({
        "type": "environment",
        "ground_surface": "grass",
    }));
    let Some(low) = pixel(&control, 960, 1060) else {
        return;
    };
    assert!(
        low[1] > low[0] && low[1] > low[2],
        "green grass along the bottom: {low:?}"
    );
    let high = pixel(&control, 960, 100).expect("drawn");
    // The program is black where nothing is drawn.
    assert_eq!(high, [0, 0, 0, 0xff], "nothing above the horizon");
    let card = pixel(&control, 100, 980).expect("drawn");
    assert_eq!(card, [0xff, 0, 0, 0xff], "the card is over the ground");
}

/// An environment light without a ground, as every one saved before it, draws none.
#[test]
fn no_ground_draws_nothing_new() {
    let (_engine, control) = scene(json!({"type": "environment"}));
    let Some(low) = pixel(&control, 960, 1060) else {
        return;
    };
    assert_eq!(low, [0, 0, 0, 0xff], "the bottom is empty");
}

/// A glossy ground mirrors the scene's items: with the red card
/// stood back on a studio floor, the floor under the card turns red where it reflects
/// it; at a `ground_reflection` of 0 it doesn't.
#[test]
fn a_glossy_ground_mirrors_the_items_above_it() {
    let reddest = |reflection: f64| {
        let (engine, control) = scene(json!({
            "type": "environment",
            "ground_surface": "studio",
            "ground_reflection": reflection,
        }));
        stand_back(&control);
        let most = reddest_floor(&control);
        drop(engine);
        most
    };
    let Some(mirrored) = reddest(1.0) else {
        return;
    };
    let plain = reddest(0.0).expect("drawn");
    assert!(
        mirrored > plain + 40,
        "the floor reflects the red card: {mirrored} against {plain}"
    );
}

/// Stands the card of [`scene`] back and in the middle, so the ground in front of it
/// shows its reflection.
fn stand_back(control: &dyn Control) {
    let finite = |v: f32| Finite32::new(v).expect("finite");
    let mut card = ItemGeometry::covering_canvas(1920, 1080).expect("a canvas");
    card.center = Vec2 {
        x: finite(960.0),
        y: finite(880.0),
    };
    card.size.width = finite(600.0);
    card.size.height = finite(400.0);
    card.depth_px = finite(-1500.0);
    card.fit_mode = FitMode::Stretch;
    batch(
        control,
        edits(vec![Edit::ItemSetGeometry {
            scene_id: Some(SceneId::new("main")),
            item_id: ItemId::new("card"),
            geometry: card,
        }]),
    )
    .expect("moved");
}

/// How red the ground is at its reddest down the middle of the program, the card's own
/// pixels left out; `None` without an adapter.
fn reddest_floor(control: &dyn Control) -> Option<i32> {
    let mut most = 0i32;
    for y in (560..1080).step_by(16) {
        let p = pixel(control, 960, y)?;
        if p[0] < 250 || p[1] > 4 || p[2] > 4 {
            most = most.max(i32::from(p[0]) - i32::from(p[2]));
        }
    }
    Some(most)
}

/// A glossy ground keeps mirroring the scene while a Move runs between two keyframes
/// of it, as it does at either end: half-way through, the floor in front of the card
/// is still red with its reflection, and the floor under a green cube model beside it
/// still green with the cube's.
#[test]
fn a_glossy_ground_mirrors_through_a_move() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = scene_on(
        engine,
        json!({
            "type": "environment",
            "ground_surface": "studio",
            "ground_reflection": 1.0,
        }),
    );
    stand_back(&control);
    let finite = |v: f32| Finite32::new(v).expect("finite");
    // A green cube stood back beside the card, so the Move mirrors a model too.
    let mut cube = ItemGeometry::covering_canvas(1920, 1080).expect("a canvas");
    cube.center = Vec2 {
        x: finite(1500.0),
        y: finite(880.0),
    };
    cube.size.width = finite(200.0);
    cube.size.height = finite(200.0);
    cube.depth_px = finite(-1500.0);
    batch(
        &control,
        edits(vec![
            Edit::SourceCreate {
                source_id: SourceId::new("cube"),
                name: "Cube".into(),
                kind: SourceKind::Builtin {
                    kind: "model".into(),
                },
                settings: Settings(
                    [
                        ("shape".to_owned(), json!("cube")),
                        ("color".to_owned(), json!("#00ff00")),
                        ("lighting".to_owned(), json!("unlit")),
                    ]
                    .into_iter()
                    .collect(),
                ),
                duplicated_from: None,
            },
            place("cube", "cube", Some(cube)),
        ]),
    )
    .expect("a cube");
    assert!(engine.settle_sources(), "the cube was built in time");
    let Some(before) = reddest_floor(&control) else {
        return;
    };
    let ((_, _), cube_before) = green_and_mirror(&control, 900).expect("the cube is drawn");
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            // The view moves: the camera steps back.
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k"),
                camera: Some({
                    let mut camera = SceneCamera::framing(Canvas::DEFAULT);
                    camera.position.z = finite(camera.position.z.get() + 300.0);
                    camera
                }),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("move"),
                name: "Move".into(),
                kind: "move".into(),
                duration_ms: 2400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
        ]),
    )
    .expect("a keyframe and a move");
    let action = Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: Some(TransitionPresetId::new("move")),
        via: Vec::new(),
    };
    super::block_on(control.call(Call::Action { action })).expect("switch");
    clock.advance(1_200_000);
    engine.replan();
    assert!(
        engine.render_hub().load().shot().transitioning(),
        "the Move runs"
    );
    let during = reddest_floor(&control).expect("drawn");
    assert!(
        during > before / 2,
        "the floor still reflects the red card half-way: {during} against {before}"
    );
    // The model path: the cube is drawn again mirrored, posed where its track is.
    let ((_, _), cube_during) = green_and_mirror(&control, 900).expect("the cube is drawn");
    assert!(
        cube_during > cube_before / 2,
        "the floor still reflects the green cube half-way: {cube_during} against {cube_before}"
    );
}

/// The ground is in its scene's view depth: `depth_fog` on the scene, white
/// from 3000 to 8000 pixels away with none where nothing is drawn, fogs
/// the far grass near the horizon nearly white and leaves the near grass green, where
/// before it saw nothing there and fogged none of it.
#[test]
fn depth_fog_sees_the_ground() {
    let (_engine, control) = scene(json!({
        "type": "environment",
        "ground_surface": "grass",
    }));
    batch(
        &control,
        edits(vec![Edit::FilterAdd {
            owner: FilterOwner::Scene {
                scene_id: SceneId::new("main"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("fog"),
            kind: "depth_fog".into(),
            settings: [
                ("mode", json!("linear")),
                ("color", json!("#ffffffff")),
                ("start_px", json!(3000.0)),
                ("end_px", json!(8000.0)),
                ("max", json!(1.0)),
                ("background", json!(false)),
            ]
            .into_iter()
            .collect(),
            enabled: Some(true),
            index: None,
        }]),
    )
    .expect("fogged");
    let Some(far) = pixel(&control, 960, 560) else {
        return;
    };
    assert!(
        far.iter().take(3).all(|&c| c > 200),
        "the far grass is fogged white: {far:?}"
    );
    let near = pixel(&control, 960, 1070).expect("drawn");
    assert!(
        near[1] > near[0] + 20 && near[1] > near[2] + 20,
        "the near grass stays green: {near:?}"
    );
}

/// Writes the program at each ground surface, in a lit scene with a sky backdrop, a
/// shadowing sun and two models on the ground, to `target/ground-shots/<surface>.png`,
/// and grass and the grid again under a depth fog to `<surface>-fog.png`,
/// for reviewing how they look. Not run by default: `cargo test -p jstream-core --lib
/// ground_shots -- --ignored`.
#[test]
#[ignore = "writes pictures"]
fn ground_shots() {
    let engine = Engine::new();
    let control = connected(&engine);
    let finite = |v: f32| Finite32::new(v).expect("finite");
    let at = |x: f32, y: f32, size: f32, depth: f32| {
        let mut g = ItemGeometry::covering_canvas(1920, 1080).expect("a canvas");
        g.center = Vec2 {
            x: finite(x),
            y: finite(y),
        };
        g.size.width = finite(size);
        g.size.height = finite(size);
        g.depth_px = finite(depth);
        g
    };
    let mut sun_at = at(960.0, 200.0, 100.0, 0.0);
    sun_at.tilt_deg = finite(50.0);
    sun_at.turn_deg = finite(-35.0);
    let model = |id: &str, shape: &str, colour: &str| Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "model".into(),
        },
        settings: Settings(
            [
                ("shape".to_owned(), json!(shape)),
                ("color".to_owned(), json!(colour)),
                ("lighting".to_owned(), json!("scene")),
            ]
            .into_iter()
            .collect(),
        ),
        duplicated_from: None,
    };
    let mut camera = SceneCamera::framing(Canvas::DEFAULT);
    camera.position = jstream_protocol::Vec3::new(960.0, 560.0, 1500.0).expect("finite");
    camera.target = jstream_protocol::Vec3::new(960.0, 860.0, -700.0).expect("finite");
    batch(
        &control,
        edits(vec![
            create("main"),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(camera),
            },
            light(
                "sky",
                json!({
                    "type": "environment",
                    "backdrop": true,
                    "sky_color": "#3f74c4",
                    "horizon_color": "#dce6ef",
                    "ground_color": "#8a8a80",
                    "ground_surface": "grass",
                    "ground_scale_px": 250.0,
                    "ground_fade_px": 40000.0,
                }),
            ),
            light(
                "sun",
                json!({
                    "type": "directional",
                    "color": "#fff1dc",
                    "intensity": 3.0,
                    "shadows": true,
                    "shadow_softness": 0.25,
                }),
            ),
            model("cube", "cube", "#d0d0d0"),
            model("ball", "sphere", "#c04030"),
            place("sky_item", "sky", None),
            place("sun_item", "sun", Some(sun_at)),
            place("cube_item", "cube", Some(at(700.0, 940.0, 280.0, -300.0))),
            place("ball_item", "ball", Some(at(1250.0, 930.0, 300.0, -700.0))),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ground-shots");
    std::fs::create_dir_all(&out).expect("the folder");
    for surface in ["grass", "sand", "water", "rock", "snow", "studio", "grid"] {
        batch(
            &control,
            edits(vec![Edit::SourceSetSettings {
                source_id: SourceId::new("sky"),
                patch: Settings(
                    [("ground_surface".to_owned(), json!(surface))]
                        .into_iter()
                        .collect(),
                ),
            }]),
        )
        .expect("set");
        assert!(engine.settle_sources(), "the sources were built in time");
        let QueryResult::VideoSnapshot { png, .. } =
            query(&control, Query::VideoSnapshot).expect("a snapshot")
        else {
            panic!("not a snapshot");
        };
        let bytes = crate::snapshot::decode_base64(&png).expect("png is base64");
        std::fs::write(out.join(format!("{surface}.png")), bytes).expect("written");
    }
    // The last surface again, through the scene's depth-aware filters, which see the
    // ground in its view depth: `<surface>-fog.png` with a pale depth fog.
    batch(
        &control,
        edits(vec![Edit::FilterAdd {
            owner: FilterOwner::Scene {
                scene_id: SceneId::new("main"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("fog"),
            kind: "depth_fog".into(),
            settings: [
                ("mode", json!("exponential")),
                ("color", json!("#dce6efff")),
                ("start_px", json!(1500.0)),
                ("density", json!(0.12)),
                ("max", json!(1.0)),
                ("background", json!(false)),
            ]
            .into_iter()
            .collect(),
            enabled: Some(true),
            index: None,
        }]),
    )
    .expect("fogged");
    for surface in ["grass", "grid"] {
        batch(
            &control,
            edits(vec![Edit::SourceSetSettings {
                source_id: SourceId::new("sky"),
                patch: Settings(
                    [("ground_surface".to_owned(), json!(surface))]
                        .into_iter()
                        .collect(),
                ),
            }]),
        )
        .expect("set");
        assert!(engine.settle_sources(), "the sources were built in time");
        let QueryResult::VideoSnapshot { png, .. } =
            query(&control, Query::VideoSnapshot).expect("a snapshot")
        else {
            panic!("not a snapshot");
        };
        let bytes = crate::snapshot::decode_base64(&png).expect("png is base64");
        std::fs::write(out.join(format!("{surface}-fog.png")), bytes).expect("written");
    }
}

/// The left and right edges of the pure green the program shows above
/// `below_y`, and how much greener than red the floor is at its greenest under them, at or
/// below `below_y`;
/// `None` without an adapter, or with no green shown.
fn green_and_mirror(control: &dyn Control, below_y: u32) -> Option<((u32, u32), i32)> {
    let result = match query(control, Query::VideoSnapshot) {
        Ok(result) => result,
        Err(error) if error.protocol().is_some_and(crate::snapshot::is_no_adapter) => {
            if std::env::var_os("CI").is_some() {
                panic!("CI has no wgpu adapter: {error}");
            }
            return None;
        }
        Err(error) => panic!("video.snapshot failed: {error}"),
    };
    let QueryResult::VideoSnapshot { png, .. } = result else {
        panic!("not a snapshot: {result:?}");
    };
    let bytes = crate::snapshot::decode_base64(&png).expect("png is base64");
    let (width, height, rgba) = crate::snapshot::decode_png(&bytes).expect("png decodes");
    let at = |x: u32, y: u32| {
        let i = (y as usize * width as usize + x as usize) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let floor = below_y * height / 1080;
    let (mut left, mut right) = (u32::MAX, 0);
    for y in 0..floor {
        for x in 0..width {
            let [r, g, b] = at(x, y);
            if g > 200 && r < 40 && b < 40 {
                left = left.min(x);
                right = right.max(x);
            }
        }
    }
    if left > right {
        return None;
    }
    let mut greenest = 0i32;
    for y in floor..height {
        for x in left..=right {
            let [r, g, _] = at(x, y);
            greenest = greenest.max(i32::from(g) - i32::from(r));
        }
    }
    Some(((left * 1920 / width, right * 1920 / width), greenest))
}

/// A model glides through a Move between two keyframes of its scene, as a card
/// does, and its reflection in a glossy ground glides with it: half-way through a Move
/// that takes a green cube from the left of the canvas to the right, the cube is drawn
/// half-way across, and the floor under it there is green with its reflection. Before,
/// a model swapped to its end pose as the Move started.
#[test]
fn a_model_and_its_reflection_glide_through_a_move() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = scene_on(
        engine,
        json!({
            "type": "environment",
            "ground_surface": "studio",
            "ground_reflection": 1.0,
        }),
    );
    let finite = |v: f32| Finite32::new(v).expect("finite");
    // Looking down at the floor, so the cube's reflection is in view.
    let mut camera = SceneCamera::framing(Canvas::DEFAULT);
    camera.position = jstream_protocol::Vec3::new(960.0, 300.0, 900.0).expect("finite");
    camera.target = jstream_protocol::Vec3::new(960.0, 800.0, -700.0).expect("finite");
    let cube_at = |x: f32| {
        let mut at = ItemGeometry::covering_canvas(1920, 1080).expect("a canvas");
        at.center = Vec2 {
            x: finite(x),
            y: finite(700.0),
        };
        at.size.width = finite(200.0);
        at.size.height = finite(200.0);
        at.depth_px = finite(-500.0);
        at
    };
    batch(
        &control,
        edits(vec![
            Edit::SourceCreate {
                source_id: SourceId::new("cube"),
                name: "Cube".into(),
                kind: SourceKind::Builtin {
                    kind: "model".into(),
                },
                settings: Settings(
                    [
                        ("shape".to_owned(), json!("cube")),
                        ("color".to_owned(), json!("#00ff00")),
                        ("lighting".to_owned(), json!("unlit")),
                    ]
                    .into_iter()
                    .collect(),
                ),
                duplicated_from: None,
            },
            place("cube", "cube", Some(cube_at(500.0))),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(camera),
            },
        ]),
    )
    .expect("a cube");
    assert!(engine.settle_sources(), "the cube was built in time");
    let Some(((start, _), _)) = green_and_mirror(&control, 900) else {
        return;
    };
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::ItemSetGeometry {
                scene_id: Some(SceneId::new("k")),
                item_id: ItemId::new("cube"),
                geometry: cube_at(1420.0),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("move"),
                name: "Move".into(),
                kind: "move".into(),
                duration_ms: 4000,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
        ]),
    )
    .expect("a keyframe and a move");
    let action = Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: Some(TransitionPresetId::new("move")),
        via: Vec::new(),
    };
    super::block_on(control.call(Call::Action { action })).expect("switch");
    clock.advance(2_000_000);
    engine.replan();
    assert!(
        engine.render_hub().load().shot().transitioning(),
        "the Move runs"
    );
    let ((left, _), mirrored) = green_and_mirror(&control, 900).expect("the cube is drawn");
    clock.advance(3_000_000);
    engine.replan();
    let ((end, _), _) = green_and_mirror(&control, 900).expect("the cube is drawn");
    let half = (start + end) / 2;
    assert!(
        left.abs_diff(half) < (end - start) / 8,
        "half-way through the Move the cube is half-way across: {left} between {start} and {end}"
    );
    assert!(
        mirrored > 30,
        "the floor under the cube half-way reflects it: {mirrored}"
    );
}
