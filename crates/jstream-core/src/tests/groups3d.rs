//! 3D groups: a group that shares its 3D scene's space draws its children in
//! that space, each sorting on its own; the group item's geometry and opacity move and
//! fade them all; and a camera anchored to the group rides with it. Each test draws the
//! program with `video.snapshot`; a missing software adapter skips it, and fails it
//! when `CI` is set.

use super::transitions::fill;
use super::{batch, connected, create, edits, query};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Canvas, Edit, Finite32, FitMode, ItemGeometry, ItemId, Query, QueryResult, SceneCamera,
    SceneId, SceneOptions, SceneRole, SourceId, SourceKind, Vec2,
};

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
                format_args!("jstream-core: skipping 3D group GPU test, no adapter: {error}\n"),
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
    // The snapshot may be smaller than the canvas: the point's place in it.
    let (x, y) = (x * width / 1920, y * height / 1080);
    let i = (y as usize * width as usize + x as usize) * 4;
    Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
}

fn finite(value: f32) -> Finite32 {
    Finite32::new(value).expect("finite")
}

/// A box of `width` by `height` centred at `(x, y)`, `depth` toward the camera, its
/// source stretched to fill it.
fn boxed(x: f32, y: f32, (width, height): (f32, f32), depth: f32) -> ItemGeometry {
    let mut geometry = ItemGeometry::covering_canvas(1920, 1080).expect("a canvas");
    geometry.center = Vec2 {
        x: finite(x),
        y: finite(y),
    };
    geometry.size.width = finite(width);
    geometry.size.height = finite(height);
    geometry.depth_px = finite(depth);
    geometry.fit_mode = FitMode::Stretch;
    geometry
}

fn place(scene: &str, item: &str, source: &str, geometry: ItemGeometry) -> Edit {
    Edit::ItemAdd {
        scene_id: SceneId::new(scene),
        item_id: ItemId::new(item),
        source_id: SourceId::new(source),
        transform: None,
        geometry: Some(geometry),
        opacity: None,
        blend: None,
    }
}

fn move_to(item: &str, geometry: ItemGeometry) -> Edit {
    Edit::ItemSetGeometry {
        item_id: ItemId::new(item),
        scene_id: None,
        geometry,
    }
}

fn share(on: bool) -> Edit {
    Edit::SceneSetOptions {
        scene_id: SceneId::new("rig"),
        options: SceneOptions {
            share_space: on,
            reflections: false,
            ..SceneOptions::default()
        },
    }
}

const RED: [u8; 4] = [0xff, 0, 0, 0xff];
const BLUE: [u8; 4] = [0, 0, 0xff, 0xff];

/// Scene `main`, 3D through the framing camera, placing group `rig` over the whole
/// canvas as `rig_item`, then a blue card over the whole canvas at the same depth, on
/// top. The group holds one red card, 400 px square at its centre, 200 px toward the
/// camera. Returns the connected engine, with its sources built.
fn rig(share_space: bool) -> (Engine, crate::InProcessControl) {
    rig_with(share_space, Engine::new())
}

/// [`rig`] in `engine`.
fn rig_with(share_space: bool, engine: Engine) -> (Engine, crate::InProcessControl) {
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("main"),
            create("rig"),
            Edit::SceneSetRole {
                scene_id: SceneId::new("rig"),
                role: SceneRole::Group,
            },
            share(share_space),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
            },
            fill("red", "#ff0000ff"),
            fill("blue", "#0000ffff"),
            Edit::SourceCreate {
                source_id: SourceId::new("rig_src"),
                name: "Rig".into(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new("rig"),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
            place(
                "rig",
                "part",
                "red",
                boxed(960.0, 540.0, (400.0, 400.0), 200.0),
            ),
            place(
                "main",
                "rig_item",
                "rig_src",
                boxed(960.0, 540.0, (1920.0, 1080.0), 0.0),
            ),
            place(
                "main",
                "wall",
                "blue",
                boxed(960.0, 540.0, (1920.0, 1080.0), 0.0),
            ),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    (engine, control)
}

/// Shared, the group's red child is 200 px nearer than the wall and sorts in front of
/// it; flat, the group is one card at the wall's depth, under it in stacking order.
#[test]
fn a_3d_groups_children_sort_with_the_scenes_items() {
    let _gpu = super::one_gpu_test_at_a_time();
    let (_engine, control) = rig(false);
    let Some(flat) = pixel(&control, 960, 540) else {
        return;
    };
    assert_eq!(flat, BLUE, "a flat group is a card under the wall");
    batch(&control, edits(vec![share(true)])).expect("share");
    assert_eq!(
        pixel(&control, 960, 540),
        Some(RED),
        "its child sorts in front"
    );
}

/// Moving the group item moves its child; fading it fades the child.
#[test]
fn the_group_item_moves_and_fades_its_children() {
    let _gpu = super::one_gpu_test_at_a_time();
    let (_engine, control) = rig(true);
    if pixel(&control, 960, 540).is_none() {
        return;
    }
    batch(
        &control,
        edits(vec![move_to(
            "rig_item",
            boxed(1560.0, 540.0, (1920.0, 1080.0), 0.0),
        )]),
    )
    .expect("move");
    // 600 px right at the child's depth, magnified by `f / (f - 200)` through the
    // framing camera.
    let focal = 540.0 / 22.5_f32.to_radians().tan();
    let x = 960.0 + 600.0 * focal / (focal - 200.0);
    assert_eq!(pixel(&control, 960, 540), Some(BLUE), "the child left");
    assert_eq!(
        pixel(&control, x as u32, 540),
        Some(RED),
        "it is where it moved"
    );

    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("wall"),
            },
            Edit::ItemSetOpacity {
                item_id: ItemId::new("rig_item"),
                scene_id: None,
                opacity: finite(0.5),
            },
        ]),
    )
    .expect("fade");
    let [red, green, blue, _] = pixel(&control, x as u32, 540).expect("an adapter");
    assert!(
        (64..200).contains(&red) && green == 0 && blue == 0,
        "half the group's opacity: {red} {green} {blue}"
    );
}

/// A camera anchored to the group rides with it: moving the group item leaves its child
/// where it was on the picture.
#[test]
fn an_anchored_camera_rides_with_its_group() {
    let _gpu = super::one_gpu_test_at_a_time();
    let (_engine, control) = rig(true);
    if pixel(&control, 960, 540).is_none() {
        return;
    }
    batch(
        &control,
        edits(vec![
            Edit::SceneSetCameraAnchor {
                scene_id: SceneId::new("main"),
                anchor: Some(ItemId::new("rig_item")),
            },
            Edit::ItemRemove {
                item_id: ItemId::new("wall"),
            },
            move_to("rig_item", boxed(1560.0, 300.0, (1920.0, 1080.0), -400.0)),
        ]),
    )
    .expect("anchor and move");
    assert_eq!(
        pixel(&control, 960, 540),
        Some(RED),
        "the camera moved with the group"
    );
    batch(
        &control,
        edits(vec![Edit::SceneSetCameraAnchor {
            scene_id: SceneId::new("main"),
            anchor: None,
        }]),
    )
    .expect("unanchor");
    assert_eq!(
        pixel(&control, 960, 540),
        Some([0, 0, 0, 0xff]),
        "without it, the child is off the centre"
    );
}

/// A Move between two views of a 3D scene with a video chain moves item by item through
/// the moving camera, and keeps a shared group's children in the scene's
/// space while it runs: the red child, 200 px nearer than the wall, stays in front of
/// it half-way through, as it is at either end.
#[test]
fn a_3d_groups_children_stay_in_its_space_during_a_move() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    if pixel(&control, 960, 540).is_none() {
        return;
    }
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::ItemSetGeometry {
                item_id: ItemId::new("wall"),
                scene_id: Some(SceneId::new("k")),
                geometry: boxed(960.0, 540.0, (1920.0, 1080.0), 100.0),
            },
            // The scene has a chain, as a 3D set with depth effects has: the Move still
            // moves by item.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            // The child has an effect, so it is drawn in a box of its own.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Item {
                    item_id: ItemId::new("part"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("fx"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            // The view moves too: the camera steps back.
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
                duration_ms: 400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
        ]),
    )
    .expect("a keyframe and a move");
    let switch = |scene: &str| {
        let action = Action::SceneSwitch {
            scene_id: SceneId::new(scene),
            preset_id: Some(TransitionPresetId::new("move")),
            via: Vec::new(),
        };
        super::block_on(control.call(Call::Action { action })).expect("switch");
    };
    switch("k");
    clock.advance(200_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    assert!(shot.transitioning(), "the Move runs");
    let cameras = shot.track_cameras(200.0).expect("tracks");
    assert!(
        cameras.len() > 1 && cameras.iter().all(|camera| camera.is_some()),
        "item by item, through the moving camera: {cameras:?}"
    );
    assert_eq!(
        pixel(&control, 960, 540),
        Some(RED),
        "the child is still in front of the wall half-way"
    );
}

/// A Move between two views of a 3D scene with a video chain that differ only in their
/// camera draws the scene as it is, chain and all, through a camera that glides from one
/// view to the other, rather than track by track with its chain paused,
/// an item that can't glide included. Once the Move ends, the keyframe's own
/// camera is drawn.
#[test]
fn a_camera_only_move_in_a_3d_family_keeps_its_chain() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    let start = SceneCamera::framing(Canvas::DEFAULT);
    let end = {
        let mut camera = start;
        camera.position.z = finite(camera.position.z.get() + 300.0);
        camera
    };
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            // The wall's effect runs over the canvas, as a model's layer does, so it
            // can't glide: it goes and comes back the same.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Item {
                    item_id: ItemId::new("wall"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("wall_fx"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            Edit::ItemSetEffectsSpace {
                item_id: ItemId::new("wall"),
                space: jstream_protocol::EffectsSpace::Canvas,
            },
            // Only the camera differs: it steps back.
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k"),
                camera: Some(end),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("move"),
                name: "Move".into(),
                kind: "move".into(),
                duration_ms: 400,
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
    clock.advance(200_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    let k = SceneId::new("k");
    assert!(
        !shot.transitioning(),
        "no tracks: the scene is drawn as it is"
    );
    assert!(shot.scene_chain(&k).is_some(), "with its chain");
    let half = shot.gliding_camera(&k, 200.0).expect("its camera glides");
    let z = half.position.z.get();
    let (from, to) = (start.position.z.get(), end.position.z.get());
    assert!(
        (z - (from + to) / 2.0).abs() < 1.0,
        "half-way between the views at half-time: {z} from {from} to {to}"
    );
    if pixel(&control, 960, 540).is_some() {
        assert_eq!(
            pixel(&control, 960, 540),
            Some(RED),
            "the child is still in front of the wall half-way"
        );
    }
    clock.advance(400_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    assert!(!shot.transitioning());
    assert!(
        shot.gliding_camera(&k, 600.0).is_none(),
        "the glide is over"
    );
    assert!(shot.scene_chain(&k).is_some(), "the chain stays");
}

/// #1801: while a camera-only Move glides program from `main` to its keyframe
/// `k`, only `k` glides. A mix showing `k` shares its gliding camera, but a mix showing
/// `main` itself, or the sibling keyframe `k2`, keeps that scene's own camera.
#[test]
fn a_camera_only_glide_moves_only_the_scene_it_goes_to() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{
        Action, Call, Easing, MixInput, MixResolution, Settings, TransitionPresetId, VideoMix,
        VideoMixId,
    };
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    let start = SceneCamera::framing(Canvas::DEFAULT);
    let stepped = |dz: f32| {
        let mut camera = start;
        camera.position.z = finite(camera.position.z.get() + dz);
        camera
    };
    let mix = |id: &str, scene: &str| Edit::VideoMixCreate {
        mix_id: VideoMixId::new(id),
        name: id.into(),
        mix: VideoMix {
            input: MixInput::Scene {
                scene_id: SceneId::new(scene),
            },
            resolution: MixResolution {
                width: 64,
                height: 36,
            },
            fps_divisor: 1,
        },
    };
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k2"),
                variant_of: SceneId::new("main"),
                name: "K2".into(),
            },
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k"),
                camera: Some(stepped(300.0)),
            },
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k2"),
                camera: Some(stepped(-200.0)),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("move"),
                name: "Move".into(),
                kind: "move".into(),
                duration_ms: 400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
            mix("km", "k"),
            mix("mainm", "main"),
            mix("k2m", "k2"),
        ]),
    )
    .expect("two keyframes, mixes of each scene and a move");
    let action = Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: Some(TransitionPresetId::new("move")),
        via: Vec::new(),
    };
    super::block_on(control.call(Call::Action { action })).expect("switch");
    clock.advance(200_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    let (main, k, k2) = (SceneId::new("main"), SceneId::new("k"), SceneId::new("k2"));
    assert!(!shot.transitioning(), "a camera-only glide");
    assert_eq!(shot.root_of(Some(&VideoMixId::new("km"))), Some(&k));
    assert_eq!(shot.root_of(Some(&VideoMixId::new("mainm"))), Some(&main));
    assert_eq!(shot.root_of(Some(&VideoMixId::new("k2m"))), Some(&k2));
    assert!(
        shot.gliding_camera(&k, 200.0).is_some(),
        "program, and the mix of it, glide"
    );
    assert!(
        shot.gliding_camera(&main, 200.0).is_none(),
        "a mix of the family's own scene keeps its camera"
    );
    assert!(
        shot.gliding_camera(&k2, 200.0).is_none(),
        "a mix of a sibling keyframe keeps its camera"
    );
}

/// #2054: a camera-only glide plans the scene it goes to again from nothing, and that
/// plan records the family's camera controller bindings again, though the transition's
/// plan already worked out the camera's moves: a MIDI camera modifier keeps following its
/// controller through the glide.
#[test]
fn a_camera_only_glide_keeps_its_cameras_controller() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{
        Action, Call, CameraMotionModifier, CameraProperty, Easing, MixInput, MixResolution,
        MotionClock, MotionKind, Settings, Size, TransitionPresetId, VideoMix, VideoMixId,
    };
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    let mut stepped = SceneCamera::framing(Canvas::DEFAULT);
    stepped.position.z = finite(stepped.position.z.get() + 300.0);
    let zoom = CameraMotionModifier {
        mode: jstream_protocol::MappingMode::Add,
        modifier_id: "zoom".into(),
        property: CameraProperty::Fov,
        kind: MotionKind::Midi {
            control: jstream_protocol::MotionMidiControl::Cc,
            controller: Some(25),
            channel: Some(16),
            input: Some("Bitwig".into()),
            smoothing_ms: 0,
            curve: jstream_protocol::MotionCurve::Linear,
            from: finite(0.0),
            to: finite(-30.0),
        },
        clock: MotionClock::Engine,
        enabled: true,
        amount: None,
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
                settings: jstream_protocol::Settings(
                    [("shape".to_owned(), serde_json::json!("cube"))]
                        .into_iter()
                        .collect(),
                ),
                duplicated_from: None,
            },
            Edit::ItemAdd {
                scene_id: SceneId::new("main"),
                item_id: ItemId::new("cube"),
                source_id: SourceId::new("cube"),
                transform: None,
                geometry: Some(
                    ItemGeometry::try_new(
                        Vec2::new(300.0, 300.0).expect("finite"),
                        Size::try_new(200.0, 200.0).expect("size"),
                    )
                    .expect("geometry"),
                ),
                opacity: None,
                blend: None,
            },
            Edit::SceneSetCameraMotion {
                scene_id: SceneId::new("main"),
                motion: vec![zoom],
            },
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k"),
                camera: Some(stepped),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("move"),
                name: "Move".into(),
                kind: "move".into(),
                duration_ms: 400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
            Edit::VideoMixCreate {
                mix_id: VideoMixId::new("km"),
                name: "km".into(),
                mix: VideoMix {
                    input: MixInput::Scene {
                        scene_id: SceneId::new("k"),
                    },
                    resolution: MixResolution {
                        width: 64,
                        height: 36,
                    },
                    fps_divisor: 1,
                },
            },
        ]),
    )
    .expect("a cube, a camera on a fader, a keyframe, its mix and a move");
    let action = Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: Some(TransitionPresetId::new("move")),
        via: Vec::new(),
    };
    super::block_on(control.call(Call::Action { action })).expect("switch");
    clock.advance(200_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    let (main, k) = (SceneId::new("main"), SceneId::new("k"));
    assert!(!shot.transitioning(), "a camera-only glide");
    assert!(shot.gliding_camera(&k, 200.0).is_some(), "it glides");
    assert_eq!(
        shot.audio().camera_level(&main, "zoom"),
        Some(0.0),
        "the family's fader is still followed mid-glide"
    );
}

/// An item with an effect shown with a Fade on a keyframe scene of a 3D scene is drawn
/// through the keyframe's camera while it appears: the red card, 400 px square, fades in
/// at its place, and the wall around it stays as it is. The scene has a chain, which
/// keeps running while the card appears: the keyframe is drawn as it is, the
/// card fading in its pass, rather than track by track with the chain paused.
#[test]
fn an_item_shown_on_a_3d_keyframe_is_drawn_through_its_camera() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    if pixel(&control, 960, 540).is_none() {
        return;
    }
    let call = |action: Action| {
        super::block_on(control.call(Call::Action { action })).expect("action");
    };
    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("rig_item"),
            },
            place(
                "main",
                "card",
                "red",
                boxed(960.0, 540.0, (400.0, 400.0), 200.0),
            ),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Item {
                    item_id: ItemId::new("card"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("fx"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            // The scene has a chain: a transition draws it as one picture.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            Edit::ItemSetVisible {
                item_id: ItemId::new("card"),
                scene_id: None,
                visible: false,
            },
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k"),
                camera: Some({
                    let mut camera = SceneCamera::framing(Canvas::DEFAULT);
                    camera.position.z = finite(camera.position.z.get() + 300.0);
                    camera
                }),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("fade"),
                name: "Fade".into(),
                kind: "fade".into(),
                duration_ms: 400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
        ]),
    )
    .expect("a card to show and a keyframe");
    call(Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: None,
        via: Vec::new(),
    });
    batch(
        &control,
        edits(vec![Edit::TransitionSetDefault {
            preset_id: TransitionPresetId::new("fade"),
        }]),
    )
    .expect("fade by default");
    assert_eq!(pixel(&control, 200, 200), Some(BLUE), "the wall, before");
    call(Action::ItemShow {
        item_id: ItemId::new("card"),
        scene_id: None,
    });
    clock.advance(200_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    assert!(
        !shot.transitioning(),
        "no tracks: the keyframe is drawn as it is"
    );
    assert!(
        shot.scene_chain(&SceneId::new("k")).is_some(),
        "with its chain, while the card appears"
    );
    // The wall is still there, seen through k's camera, and the card fades in at its
    // place in the keyframe's pass.
    let [red, green, blue, _] = pixel(&control, 200, 200).expect("an adapter");
    assert!(
        red == 0 && green == 0 && blue > 150,
        "the wall, while it appears: {red} {green} {blue}"
    );
    let [red, green, _, _] = pixel(&control, 960, 540).expect("an adapter");
    assert!(
        red > 64 && green == 0,
        "the card coming in at its place: {red} {green}"
    );
    clock.advance(400_000);
    engine.replan();
    assert_eq!(pixel(&control, 200, 200), Some(BLUE), "the wall, after");
    assert_eq!(pixel(&control, 960, 540), Some(RED), "the card, after");
    // Hidden, it fades out the same way, the chain still running.
    call(Action::ItemHide {
        item_id: ItemId::new("card"),
        scene_id: None,
    });
    clock.advance(200_000);
    engine.replan();
    let loaded = engine.render_hub().load();
    let shot = loaded.shot();
    assert!(!shot.transitioning(), "no tracks while it goes");
    assert!(
        shot.scene_chain(&SceneId::new("k")).is_some(),
        "with its chain, while the card goes"
    );
    let [red, green, blue, _] = pixel(&control, 960, 540).expect("an adapter");
    assert!(
        red > 64 && green == 0 && blue > 64,
        "the card half gone over the wall: {red} {green} {blue}"
    );
    clock.advance(400_000);
    engine.replan();
    assert_eq!(
        pixel(&control, 960, 540),
        Some(BLUE),
        "the wall, once it has gone"
    );
}

/// An effect's setting changed after its first frame reaches the card in a 3D scene:
/// the chain draws into the same layer, which is marked changed so the card's mips are
/// made again. The hologram pop-up drives `reveal` this way.
#[test]
fn an_effect_setting_changed_later_reaches_a_3d_card() {
    use jstream_protocol::{FilterChain, FilterId, FilterOwner};
    let _gpu = super::one_gpu_test_at_a_time();
    let engine = Engine::new();
    let control = connected(&engine);
    let owner = FilterOwner::Item {
        item_id: ItemId::new("card"),
    };
    let brightness = |value: f64| {
        serde_json::from_value(serde_json::json!({ "brightness": value })).expect("settings")
    };
    batch(
        &control,
        edits(vec![
            create("main"),
            fill("red", "#ff0000ff"),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
            },
            place(
                "main",
                "card",
                "red",
                boxed(960.0, 540.0, (400.0, 400.0), 200.0),
            ),
            Edit::FilterAdd {
                owner: owner.clone(),
                chain: FilterChain::Video,
                filter_id: FilterId::new("fx"),
                kind: "color_correction".into(),
                settings: brightness(-1.0),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let set = |value: f64| {
        batch(
            &control,
            edits(vec![Edit::FilterSetSettings {
                owner: owner.clone(),
                filter_id: FilterId::new("fx"),
                patch: brightness(value),
            }]),
        )
        .expect("set");
    };
    let Some(dark) = pixel(&control, 960, 540) else {
        return;
    };
    assert_eq!(dark, [0, 0, 0, 0xff], "at brightness -1 the card is black");
    set(0.0);
    assert_eq!(pixel(&control, 960, 540), Some(RED), "then red");
    set(-1.0);
    assert_eq!(
        pixel(&control, 960, 540),
        Some([0, 0, 0, 0xff]),
        "then black again"
    );
}

/// #1632: a Move between two views of a 3D scene drawn as one picture through its chain,
/// started once the Fade onto it from a 2D scene has ended but before a plan let that
/// go, moves as from the scene at rest (here, its camera alone glides), so the group's red child, 200 px
/// nearer than the wall, stays in front of it half-way; it is not the Fade's flat
/// picture of the scene leaving under the keyframe's items.
#[test]
fn a_3d_groups_children_stay_in_its_space_in_a_move_after_a_fade() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    if pixel(&control, 960, 540).is_none() {
        return;
    }
    let preset = |id: &str, kind: &str| Edit::TransitionCreate {
        preset_id: TransitionPresetId::new(id),
        name: id.into(),
        kind: kind.into(),
        duration_ms: 400,
        easing: Easing::Linear,
        settings: Settings::default(),
    };
    batch(
        &control,
        edits(vec![
            create("z"),
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::SceneSetCamera {
                scene_id: SceneId::new("k"),
                camera: Some({
                    let mut camera = SceneCamera::framing(Canvas::DEFAULT);
                    camera.position.z = finite(camera.position.z.get() + 300.0);
                    camera
                }),
            },
            // The scene has a chain, as a 3D set with depth effects has: a Fade onto it
            // from another scene shows it as one picture.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            preset("move", "move"),
            preset("fade", "fade"),
        ]),
    )
    .expect("a keyframe and presets");
    let switch = |scene: &str, preset: Option<&str>| {
        let action = Action::SceneSwitch {
            scene_id: SceneId::new(scene),
            preset_id: preset.map(TransitionPresetId::new),
            via: Vec::new(),
        };
        super::block_on(control.call(Call::Action { action })).expect("switch");
    };
    switch("z", None);
    switch("main", Some("fade"));
    // Past the Fade's end, with no plan since to let it go.
    clock.advance(600_000);
    switch("k", Some("move"));
    clock.advance(200_000);
    engine.replan();
    // The views differ only in their camera, so the Move runs as the scene gliding its
    // camera.
    assert!(
        engine
            .render_hub()
            .load()
            .shot()
            .gliding_camera(&SceneId::new("k"), 200.0)
            .is_some(),
        "the Move runs"
    );
    assert_eq!(
        pixel(&control, 960, 540),
        Some(RED),
        "the child is still in front of the wall half-way"
    );
}

// Follow-ups of #1591's review (#1596): group motion while a transition runs, the pass
// and the transition splitting the same groups, and a legacy-transform child.

/// `item`'s motion: one drift along x at `rate` pixels a second on the engine's clock.
fn drift_x(item: &str, rate: f32) -> Edit {
    Edit::ItemSetMotion {
        item_id: ItemId::new(item),
        scene_id: None,
        motion: vec![jstream_protocol::MotionModifier {
            mode: jstream_protocol::MappingMode::Add,
            modifier_id: "drift".into(),
            property: jstream_protocol::MotionProperty::X,
            effect: None,
            source: None,
            kind: jstream_protocol::MotionKind::Drift {
                rate_per_s: finite(rate),
                wrap: None,
            },
            clock: jstream_protocol::MotionClock::Engine,
            enabled: true,
            amount: None,
        }],
    }
}

fn secs(s: f64) -> jstream_media::MediaTime {
    jstream_media::MediaTime::new((s * 1e6) as i64, jstream_media::Timebase::MICROS)
}

/// [`rig`] with `more` applied, then a keyframe scene `k` of `main` that only moves the
/// wall nearer, and a 400 ms Move from `main` to it started: the engine, mid-switch.
fn moving_rig(more: Vec<Edit>) -> Engine {
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let (engine, control) = rig(true);
    let mut list = more;
    list.extend([
        Edit::SceneCreateVariant {
            scene_id: SceneId::new("k"),
            variant_of: SceneId::new("main"),
            name: "K".into(),
        },
        Edit::ItemSetGeometry {
            item_id: ItemId::new("wall"),
            scene_id: Some(SceneId::new("k")),
            geometry: boxed(960.0, 540.0, (1920.0, 1080.0), 100.0),
        },
        Edit::TransitionCreate {
            preset_id: TransitionPresetId::new("move"),
            name: "Move".into(),
            kind: "move".into(),
            duration_ms: 400,
            easing: Easing::Linear,
            settings: Settings::default(),
        },
    ]);
    batch(&control, edits(list)).expect("a keyframe and a move");
    assert!(engine.settle_sources(), "the sources were built in time");
    let action = Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: Some(TransitionPresetId::new("move")),
        via: Vec::new(),
    };
    super::block_on(control.call(Call::Action { action })).expect("switch");
    engine
}

/// The centre and width of each of the running transition's tracks `elapsed_ms` into it,
/// at `at`, with their motion, in drawing order.
fn tracks_at(engine: &Engine, elapsed_ms: f32, at: f64) -> Vec<(f32, f32, f32)> {
    engine
        .render_hub()
        .load()
        .shot()
        .tracks_moved_at(elapsed_ms, secs(at))
        .expect("a transition runs")
        .into_iter()
        .flatten()
        .map(|end| {
            let g = end.geometry;
            (g.center.x.get(), g.center.y.get(), g.size.width.get())
        })
        .collect()
}

/// A 3D group item's motion moves its children while a transition runs, as it does in
/// the scene's pass (#1596 N1): two seconds into its 100 px a second drift,
/// half-way through a Move, the red child is 200 px right of where it is planned.
#[test]
fn a_3d_groups_motion_moves_its_children_during_a_transition() {
    let engine = moving_rig(vec![drift_x("rig_item", 100.0)]);
    let tracks = tracks_at(&engine, 200.0, 2.0);
    assert!(
        tracks.contains(&(1160.0, 540.0, 400.0)),
        "the child moved with its group: {tracks:?}"
    );
    assert!(
        tracks.contains(&(960.0, 540.0, 1920.0)),
        "the wall stays: {tracks:?}"
    );
}

/// A child's own motion moves it in its group's space while a transition runs, as it
/// does in the scene's pass (#1596 N1): in a group turned half a turn in the canvas
/// plane, the child's drift to the right moves it left on the canvas.
#[test]
fn a_3d_groups_childs_motion_is_in_its_groups_space_during_a_transition() {
    let mut turned = boxed(960.0, 540.0, (1920.0, 1080.0), 0.0);
    turned.rotation_deg = finite(180.0);
    let engine = moving_rig(vec![move_to("rig_item", turned), drift_x("part", 100.0)]);
    let tracks = tracks_at(&engine, 200.0, 2.0);
    assert!(
        tracks.iter().any(|&(x, y, width)| (x - 760.0).abs() < 0.01
            && (y - 540.0).abs() < 0.01
            && width == 400.0),
        "the child drifted left, in its turned group's space: {tracks:?}"
    );
}

/// A second item placing the same 3D group draws it flat in the scene's pass, since a
/// group shares a scene's space once; a transition takes it the same way, so the two
/// agree on what is drawn (#1596 N2): at the start of a Move, the tracks are the pass's
/// items at the same sizes, the flat group's card among them.
#[test]
fn a_transition_splits_the_groups_the_scenes_pass_splits() {
    let engine = moving_rig(vec![place(
        "main",
        "rig_again",
        "rig_src",
        boxed(480.0, 270.0, (960.0, 540.0), 0.0),
    )]);
    let mut widths: Vec<f32> = tracks_at(&engine, 0.0, 0.0)
        .into_iter()
        .map(|(_, _, width)| width)
        .collect();
    widths.sort_by(f32::total_cmp);
    assert_eq!(
        widths,
        [400.0, 960.0, 1920.0],
        "one child, the second placement's card and the wall"
    );
}

/// A run of `levels` 3D groups, each placing the next over its whole canvas, the last
/// holding the red card, inside scene `s`, 3D through its own camera, which `main`
/// places over its whole canvas: so a Move flattens `s` into `main`'s tracks.
fn deep_rig(levels: usize) -> Vec<Edit> {
    let mut list = vec![
        create("s"),
        Edit::SceneSetCamera {
            scene_id: SceneId::new("s"),
            camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
        },
        Edit::SourceCreate {
            source_id: SourceId::new("s_src"),
            name: "S".into(),
            kind: SourceKind::Scene {
                scene_id: SceneId::new("s"),
            },
            settings: Default::default(),
            duplicated_from: None,
        },
        Edit::ItemRemove {
            item_id: ItemId::new("rig_item"),
        },
        place(
            "main",
            "s_item",
            "s_src",
            boxed(960.0, 540.0, (1920.0, 1080.0), 0.0),
        ),
    ];
    let whole = boxed(960.0, 540.0, (1920.0, 1080.0), 0.0);
    for level in 0..levels {
        let group = format!("g{level}");
        list.extend([
            create(&group),
            Edit::SceneSetRole {
                scene_id: SceneId::new(&group),
                role: SceneRole::Group,
            },
            Edit::SceneSetOptions {
                scene_id: SceneId::new(&group),
                options: SceneOptions {
                    share_space: true,
                    reflections: false,
                    ..SceneOptions::default()
                },
            },
            Edit::SourceCreate {
                source_id: SourceId::new(format!("{group}_src")),
                name: group.to_uppercase(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new(&group),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
        ]);
        let parent = match level {
            0 => String::from("s"),
            _ => format!("g{}", level - 1),
        };
        list.push(place(
            &parent,
            &format!("{group}_item"),
            &format!("{group}_src"),
            whole,
        ));
    }
    list.push(place(
        &format!("g{}", levels - 1),
        "deep_part",
        "red",
        boxed(960.0, 540.0, (400.0, 400.0), 200.0),
    ));
    list
}

/// Groups nested as deep as a scene's pass splits them are split as deep by a
/// transition, which counts groups as the pass does, not the nested scenes it flattens
/// on the way (#1596 N2): with the most groups a pass splits, inside a scene a Move
/// flattens, the innermost child is still a track of its own, 400 px wide, rather than
/// the innermost group's card over the canvas.
#[test]
fn a_transition_nests_3d_groups_as_deep_as_the_pass() {
    let engine = moving_rig(deep_rig(crate::snapshot::MAX_NESTING - 1));
    let widths: Vec<f32> = tracks_at(&engine, 0.0, 0.0)
        .into_iter()
        .map(|(_, _, width)| width)
        .collect();
    assert!(
        widths.contains(&400.0),
        "the innermost child is its own track: {widths:?}"
    );
}

/// A 3D group's child with a legacy transform is placed through the group as any child
/// is, as the box its transform draws (#1596 N3): here a fifth of
/// the red source's size at the group's centre, in a group moved 600 px right.
#[test]
fn a_3d_groups_legacy_transform_child_is_placed_through_it() {
    use jstream_protocol::ItemTransform;
    let _gpu = super::one_gpu_test_at_a_time();
    let (_engine, control) = rig(true);
    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("wall"),
            },
            Edit::ItemRemove {
                item_id: ItemId::new("part"),
            },
            Edit::ItemAdd {
                scene_id: SceneId::new("rig"),
                item_id: ItemId::new("legacy"),
                source_id: SourceId::new("red"),
                transform: Some(ItemTransform {
                    position: Vec2 {
                        x: finite(768.0),
                        y: finite(432.0),
                    },
                    scale: Vec2 {
                        x: finite(0.2),
                        y: finite(0.2),
                    },
                    rotation_deg: finite(0.0),
                }),
                geometry: None,
                opacity: None,
                blend: None,
            },
            move_to("rig_item", boxed(1560.0, 540.0, (1920.0, 1080.0), 0.0)),
        ]),
    )
    .expect("a legacy child");
    let Some(placed) = pixel(&control, 1560, 540) else {
        return;
    };
    assert_eq!(placed, RED, "the child, where the group places it");
    assert_eq!(
        pixel(&control, 960, 540),
        Some([0, 0, 0, 0xff]),
        "not where it is in the group's own canvas"
    );
}

/// Two items hidden one after the other on a filtered 3D keyframe, the second while the
/// first still fades, keep the scene's chain running throughout: the second
/// Move starts from what is on screen, the first card part way gone, and is drawn as
/// the scene too. Another item that a sequence's lane moves meanwhile, here by an edit,
/// differs at its ends only by that, so the Moves still draw the scene as it is.
#[test]
fn items_hidden_one_after_another_on_a_3d_keyframe_keep_its_chain() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    let call = |action: Action| {
        super::block_on(control.call(Call::Action { action })).expect("action");
    };
    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("rig_item"),
            },
            place(
                "main",
                "card",
                "red",
                boxed(700.0, 540.0, (300.0, 300.0), 200.0),
            ),
            place(
                "main",
                "beam",
                "red",
                boxed(1220.0, 540.0, (300.0, 300.0), 200.0),
            ),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("fade"),
                name: "Fade".into(),
                kind: "fade".into(),
                duration_ms: 400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
        ]),
    )
    .expect("two cards and a keyframe");
    call(Action::SceneSwitch {
        scene_id: SceneId::new("k"),
        preset_id: None,
        via: Vec::new(),
    });
    batch(
        &control,
        edits(vec![Edit::TransitionSetDefault {
            preset_id: TransitionPresetId::new("fade"),
        }]),
    )
    .expect("fade by default");
    let k = SceneId::new("k");
    let check = |when: &str| {
        engine.replan();
        let loaded = engine.render_hub().load();
        let shot = loaded.shot();
        assert!(!shot.transitioning(), "no tracks {when}");
        assert!(shot.scene_chain(&k).is_some(), "the chain runs {when}");
    };
    call(Action::ItemHide {
        item_id: ItemId::new("card"),
        scene_id: None,
    });
    clock.advance(100_000);
    batch(
        &control,
        edits(vec![Edit::ItemSetGeometry {
            item_id: ItemId::new("beam"),
            scene_id: Some(SceneId::new("k")),
            geometry: boxed(1260.0, 540.0, (300.0, 300.0), 200.0),
        }]),
    )
    .expect("the beam moves on");
    clock.advance(100_000);
    check("while the card goes and the beam moves on");
    call(Action::ItemHide {
        item_id: ItemId::new("beam"),
        scene_id: None,
    });
    clock.advance(100_000);
    check("while the beam goes after it");
    clock.advance(200_000);
    check("once the card has gone");
}

/// Items shown one after another on a 3D scene keep its chain running while an item that
/// can't glide stays on it: the second show starts while the first
/// is still running, from what is on screen, where that item is both going and coming
/// back. On a streaming PC, a hologram's second cue showed its cards beside a cockpit
/// model and dropped the chain.
#[test]
fn items_shown_one_after_another_beside_an_item_that_cant_glide_keep_the_chain() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let (engine, control) = rig_with(true, engine);
    let call = |action: Action| {
        super::block_on(control.call(Call::Action { action })).expect("action");
    };
    let hidden = |item: &str| Edit::ItemSetVisible {
        item_id: ItemId::new(item),
        scene_id: None,
        visible: false,
    };
    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("rig_item"),
            },
            place(
                "main",
                "beam",
                "red",
                boxed(700.0, 540.0, (300.0, 300.0), 200.0),
            ),
            place(
                "main",
                "card",
                "red",
                boxed(1220.0, 540.0, (300.0, 300.0), 200.0),
            ),
            hidden("beam"),
            hidden("card"),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("look"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            // The wall's effect runs over the canvas, as a model's layer does, so it
            // can't glide: it goes and comes back the same.
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Item {
                    item_id: ItemId::new("wall"),
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new("wall_fx"),
                kind: "sharpen".into(),
                settings: Settings::default(),
                enabled: None,
                index: None,
            },
            Edit::ItemSetEffectsSpace {
                item_id: ItemId::new("wall"),
                space: jstream_protocol::EffectsSpace::Canvas,
            },
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("fade"),
                name: "Fade".into(),
                kind: "fade".into(),
                duration_ms: 400,
                easing: Easing::Linear,
                settings: Settings::default(),
            },
        ]),
    )
    .expect("two cards, a wall that can't glide and a keyframe");
    batch(
        &control,
        edits(vec![Edit::TransitionSetDefault {
            preset_id: TransitionPresetId::new("fade"),
        }]),
    )
    .expect("fade by default");
    let main = SceneId::new("main");
    let check = |when: &str| {
        engine.replan();
        let loaded = engine.render_hub().load();
        let shot = loaded.shot();
        assert!(!shot.transitioning(), "no tracks {when}");
        assert!(shot.scene_chain(&main).is_some(), "the chain runs {when}");
    };
    for (visible, what) in [(true, "shown"), (false, "hidden")] {
        let act = |item: &str| {
            let item_id = ItemId::new(item);
            call(if visible {
                Action::ItemShow {
                    item_id,
                    scene_id: None,
                }
            } else {
                Action::ItemHide {
                    item_id,
                    scene_id: None,
                }
            });
        };
        act("beam");
        clock.advance(120_000);
        check(&format!("while the beam is {what}"));
        act("card");
        clock.advance(80_000);
        check(&format!("while the card is {what} after it"));
        clock.advance(200_000);
        check(&format!("once the beam is {what}"));
        clock.advance(400_000);
        check(&format!("once both are {what}"));
    }
}

/// A second show or hide on a 3D scene, partway through the first, carries the first
/// item's fade on from where it is: the card, half gone or half
/// come, neither jumps back nor starts its fade again, whether the second cue is another
/// item's or the card's own turned back.
#[test]
fn a_second_show_or_hide_carries_a_fade_on_from_where_it_is() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    // An item and whether the cue shows it.
    type Cue = (&'static str, bool);
    // What the card starts as, its first cue, and the second cue.
    let cases: [(bool, Cue, Cue); 3] = [
        (true, ("card", false), ("beam", false)),
        (true, ("card", false), ("card", true)),
        (false, ("card", true), ("beam", false)),
    ];
    for (shown, first, second) in cases {
        let _gpu = super::one_gpu_test_at_a_time();
        let clock = FakeClock::new(Timebase::MICROS);
        let engine = Engine::new();
        engine.set_source_clock(std::sync::Arc::new(clock.clone()));
        let (engine, control) = rig_with(true, engine);
        if pixel(&control, 960, 540).is_none() {
            return;
        }
        let call = |(item, visible): (&str, bool)| {
            let item_id = ItemId::new(item);
            let action = if visible {
                Action::ItemShow {
                    item_id,
                    scene_id: None,
                }
            } else {
                Action::ItemHide {
                    item_id,
                    scene_id: None,
                }
            };
            super::block_on(control.call(Call::Action { action })).expect("action");
        };
        batch(
            &control,
            edits(vec![
                Edit::ItemRemove {
                    item_id: ItemId::new("rig_item"),
                },
                place(
                    "main",
                    "card",
                    "red",
                    boxed(700.0, 540.0, (300.0, 300.0), 200.0),
                ),
                place(
                    "main",
                    "beam",
                    "red",
                    boxed(1220.0, 540.0, (300.0, 300.0), 200.0),
                ),
                Edit::ItemSetVisible {
                    item_id: ItemId::new("card"),
                    scene_id: None,
                    visible: shown,
                },
                Edit::FilterAdd {
                    owner: jstream_protocol::FilterOwner::Scene {
                        scene_id: SceneId::new("main"),
                    },
                    chain: jstream_protocol::FilterChain::Video,
                    filter_id: jstream_protocol::FilterId::new("look"),
                    kind: "sharpen".into(),
                    settings: Settings::default(),
                    enabled: None,
                    index: None,
                },
                Edit::TransitionCreate {
                    preset_id: TransitionPresetId::new("fade"),
                    name: "Fade".into(),
                    kind: "fade".into(),
                    duration_ms: 400,
                    easing: Easing::Linear,
                    settings: Settings::default(),
                },
            ]),
        )
        .expect("two cards");
        batch(
            &control,
            edits(vec![Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("fade"),
            }]),
        )
        .expect("fade by default");
        let half = |when: &str| {
            engine.replan();
            let loaded = engine.render_hub().load();
            let shot = loaded.shot();
            assert!(
                !shot.transitioning() && shot.scene_chain(&SceneId::new("main")).is_some(),
                "drawn as the scene, with its chain, {when}: {first:?} then {second:?}"
            );
            let [red, green, blue, _] = pixel(&control, 700, 540).expect("an adapter");
            assert!(
                (100..=160).contains(&red) && green == 0 && (95..=155).contains(&blue),
                "the card half there {when}: {red} {green} {blue}, {first:?} then {second:?}"
            );
        };
        call(first);
        clock.advance(200_000);
        half("half-way");
        call(second);
        clock.advance(1_000);
        half("just after the second cue");
    }
}

/// Whatever cues overlap on a 3D scene with a chain (items shown and hidden, views
/// switched, each cutting the last short at any point), an item whose effects cover
/// the canvas, as a model's layer does, never shows what is behind it: the wall stays
/// solid blue at every step. Between views that move only the camera, the scene is drawn
/// as itself, chain and all, throughout; a view that moves an item is drawn
/// track by track, where the wall swaps at once rather than crossfading with itself.
#[test]
fn no_overlap_of_cues_shows_through_what_covers_the_canvas() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    // The cues: an item shown or hidden with its Fade, or a Move to a view.
    const CUES: [(&str, Option<bool>); 7] = [
        ("card", Some(true)),
        ("card", Some(false)),
        ("beam", Some(true)),
        ("beam", Some(false)),
        ("main", None),
        ("k", None),
        ("k2", None),
    ];
    // A small fixed generator, so every run plays the same sequences.
    let mut seed = 0x2545_f491_u32;
    let mut next = |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    let sequences: Vec<Vec<(usize, u64)>> = (0..6)
        .map(|_| {
            (0..6)
                .map(|_| (next(7) as usize, u64::from(next(9)) * 50))
                .collect()
        })
        .collect();
    let views = |scene: &str| scene == "main" || scene == "k";
    for cues in sequences {
        let _gpu = super::one_gpu_test_at_a_time();
        let clock = FakeClock::new(Timebase::MICROS);
        let engine = Engine::new();
        engine.set_source_clock(std::sync::Arc::new(clock.clone()));
        let (engine, control) = rig_with(true, engine);
        if pixel(&control, 960, 540).is_none() {
            return;
        }
        let back = {
            let mut camera = SceneCamera::framing(Canvas::DEFAULT);
            camera.position.z = finite(camera.position.z.get() + 300.0);
            camera
        };
        let effect = |owner: jstream_protocol::FilterOwner, id: &str| Edit::FilterAdd {
            owner,
            chain: jstream_protocol::FilterChain::Video,
            filter_id: jstream_protocol::FilterId::new(id),
            kind: "sharpen".into(),
            settings: Settings::default(),
            enabled: None,
            index: None,
        };
        let preset = |id: &str, kind: &str| Edit::TransitionCreate {
            preset_id: TransitionPresetId::new(id),
            name: id.into(),
            kind: kind.into(),
            duration_ms: 400,
            easing: Easing::Linear,
            settings: Settings::default(),
        };
        let mut setup = vec![
            Edit::ItemRemove {
                item_id: ItemId::new("rig_item"),
            },
            place(
                "main",
                "card",
                "red",
                boxed(700.0, 540.0, (300.0, 300.0), 200.0),
            ),
            place(
                "main",
                "beam",
                "red",
                boxed(1220.0, 540.0, (300.0, 300.0), 200.0),
            ),
            effect(
                jstream_protocol::FilterOwner::Scene {
                    scene_id: SceneId::new("main"),
                },
                "look",
            ),
            // The wall's effect runs over the canvas, as a model's layer does.
            effect(
                jstream_protocol::FilterOwner::Item {
                    item_id: ItemId::new("wall"),
                },
                "wall_fx",
            ),
            Edit::ItemSetEffectsSpace {
                item_id: ItemId::new("wall"),
                space: jstream_protocol::EffectsSpace::Canvas,
            },
            preset("fade", "fade"),
            preset("move", "move"),
        ];
        // Two views: `k` steps the camera back, and `k2` also moves the beam.
        for view in ["k", "k2"] {
            setup.push(Edit::SceneCreateVariant {
                scene_id: SceneId::new(view),
                variant_of: SceneId::new("main"),
                name: view.into(),
            });
            setup.push(Edit::SceneSetCamera {
                scene_id: SceneId::new(view),
                camera: Some(back),
            });
        }
        setup.push(Edit::ItemSetGeometry {
            item_id: ItemId::new("beam"),
            scene_id: Some(SceneId::new("k2")),
            geometry: boxed(1220.0, 340.0, (300.0, 300.0), 200.0),
        });
        batch(&control, edits(setup)).expect("the rig");
        batch(
            &control,
            edits(vec![Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("fade"),
            }]),
        )
        .expect("fade by default");
        let mut seen = Vec::new();
        let mut moved = false;
        let mut program = "main";
        for (cue, wait) in cues.iter().map(|&(cue, wait)| (CUES[cue], wait)) {
            seen.push(cue);
            let action = match cue {
                (item, Some(true)) => Action::ItemShow {
                    item_id: ItemId::new(item),
                    scene_id: None,
                },
                (item, Some(false)) => Action::ItemHide {
                    item_id: ItemId::new(item),
                    scene_id: None,
                },
                (scene, None) => {
                    moved |= !views(scene);
                    program = scene;
                    Action::SceneSwitch {
                        scene_id: SceneId::new(scene),
                        preset_id: Some(TransitionPresetId::new("move")),
                        via: Vec::new(),
                    }
                }
            };
            super::block_on(control.call(Call::Action { action })).expect("the cue");
            let mut left = wait.max(25);
            while left > 0 {
                let step = left.min(100);
                clock.advance(step * 1000);
                left -= step;
                engine.replan();
                // Once a view that moves an item has played, a later Move can be drawn
                // track by track; until then, it is the scene as itself.
                if !moved {
                    let loaded = engine.render_hub().load();
                    let shot = loaded.shot();
                    assert!(
                        !shot.transitioning() && shot.scene_chain(&SceneId::new(program)).is_some(),
                        "drawn as the scene, with its chain, after {seen:?}"
                    );
                }
                assert_eq!(
                    pixel(&control, 960, 860),
                    Some(BLUE),
                    "the wall shows through after {seen:?}"
                );
            }
        }
    }
}

/// A built-in model source of `shape` and `colour`, unlit, so its pixels are its colour.
fn model(id: &str, shape: &str, colour: &str) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "model".into(),
        },
        settings: jstream_protocol::Settings(
            [
                ("shape".to_owned(), serde_json::json!(shape)),
                ("color".to_owned(), serde_json::json!(colour)),
                ("lighting".to_owned(), serde_json::json!("unlit")),
            ]
            .into_iter()
            .collect(),
        ),
        duplicated_from: None,
    }
}

/// How many of the program's pixels are pure green, or `None` without an adapter.
fn greens(control: &dyn Control) -> Option<usize> {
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
    let (_, _, rgba) = crate::snapshot::decode_png(&bytes).expect("png decodes");
    Some(
        rgba.chunks_exact(4)
            .filter(|p| p[1] > 150 && p[0] < 80 && p[2] < 80)
            .count(),
    )
}

/// The models a Move's tracks draw are drawn in depth, as they are outside a Move: a
/// green cube in a 3D group, standing on a wide red floor whose centre is nearer the
/// camera than the cube, stays in front of the floor all the way through a Move that
/// slides the cube across and steps the camera back. Such a Move draws each model in a
/// layer of its own, stacked by how near each centre is; before, a layer was drawn with
/// no depth test against the other models, so the floor's layer covered half of the
/// cube while the Move ran. Stepping back, the cube shows a little smaller half-way.
#[test]
fn models_a_move_draws_stay_in_depth_order() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let control = connected(&engine);
    let mut floor = boxed(960.0, 800.0, (3000.0, 3000.0), 0.0);
    floor.tilt_deg = finite(90.0);
    batch(
        &control,
        edits(vec![
            create("main"),
            create("rig"),
            Edit::SceneSetRole {
                scene_id: SceneId::new("rig"),
                role: SceneRole::Group,
            },
            share(true),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
            },
            model("green", "cube", "#00ff00"),
            model("red_floor", "plane", "#ff0000"),
            Edit::SourceCreate {
                source_id: SourceId::new("rig_src"),
                name: "Rig".into(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new("rig"),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
            place(
                "rig",
                "cube",
                "green",
                boxed(960.0, 700.0, (200.0, 200.0), -600.0),
            ),
            place(
                "main",
                "rig_item",
                "rig_src",
                boxed(960.0, 540.0, (1920.0, 1080.0), 0.0),
            ),
            place("main", "floor", "red_floor", floor),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let Some(before) = greens(&control) else {
        return;
    };
    assert!(
        before > 1000,
        "the cube is in front of the floor before the Move: {before}"
    );
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::ItemSetGeometry {
                item_id: ItemId::new("rig_item"),
                scene_id: Some(SceneId::new("k")),
                geometry: boxed(1160.0, 540.0, (1920.0, 1080.0), 0.0),
            },
            // The view moves too, so the Move draws the scene item by item.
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
    let during = greens(&control).expect("drawn");
    assert!(
        during * 4 > before * 3,
        "half-way through the Move the cube is still in front of the floor: {during} green \
         pixels, {before} before"
    );
}

/// A Move started while another Move still runs keeps drawing a 3D group's model:
/// with the group the camera's anchor, a green cube in it, and three keyframes that
/// slide the group, switching to the third half-way through the Move to the second
/// starts from where the first had got to, and the cube stays in view.
#[test]
fn a_move_started_during_a_move_keeps_a_groups_model() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let control = connected(&engine);
    let mut floor = boxed(960.0, 800.0, (3000.0, 3000.0), -2000.0);
    floor.tilt_deg = finite(90.0);
    let rig_at = |x: f32| boxed(x, 540.0, (1920.0, 1080.0), 0.0);
    let mut built = vec![
        create("main"),
        create("rig"),
        Edit::SceneSetRole {
            scene_id: SceneId::new("rig"),
            role: SceneRole::Group,
        },
        share(true),
        Edit::SceneSetCamera {
            scene_id: SceneId::new("main"),
            camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
        },
        model("green", "cube", "#00ff00"),
        model("red_floor", "plane", "#ff0000"),
        Edit::SourceCreate {
            source_id: SourceId::new("rig_src"),
            name: "Rig".into(),
            kind: SourceKind::Scene {
                scene_id: SceneId::new("rig"),
            },
            settings: Default::default(),
            duplicated_from: None,
        },
        place(
            "rig",
            "cube",
            "green",
            boxed(960.0, 540.0, (200.0, 200.0), -600.0),
        ),
        place("main", "rig_item", "rig_src", rig_at(960.0)),
        place("main", "floor", "red_floor", floor),
        Edit::SceneSetCameraAnchor {
            scene_id: SceneId::new("main"),
            anchor: Some(ItemId::new("rig_item")),
        },
        Edit::TransitionCreate {
            preset_id: TransitionPresetId::new("move"),
            name: "Move".into(),
            kind: "move".into(),
            duration_ms: 9000,
            easing: Easing::Linear,
            settings: Settings::default(),
        },
    ];
    for (id, x) in [("a", 960.0), ("b", 1010.0), ("c", 1060.0)] {
        built.push(Edit::SceneCreateVariant {
            scene_id: SceneId::new(id),
            variant_of: SceneId::new("main"),
            name: id.to_uppercase(),
        });
        built.push(Edit::ItemSetGeometry {
            item_id: ItemId::new("rig_item"),
            scene_id: Some(SceneId::new(id)),
            geometry: rig_at(x),
        });
    }
    batch(&control, edits(built)).expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let switch = |id: &str, preset: Option<&str>| {
        let action = Action::SceneSwitch {
            scene_id: SceneId::new(id),
            preset_id: preset.map(TransitionPresetId::new),
            via: Vec::new(),
        };
        super::block_on(control.call(Call::Action { action })).expect("switch");
        engine.replan();
    };
    switch("a", None);
    let Some(before) = greens(&control) else {
        return;
    };
    assert!(before > 1000, "the cube is in view on A: {before}");
    switch("b", Some("move"));
    clock.advance(4_000_000);
    engine.replan();
    let first = greens(&control).expect("drawn");
    assert!(
        first * 2 > before,
        "the cube is in view during the Move to B: {first}, {before} before"
    );
    switch("c", Some("move"));
    clock.advance(2_000_000);
    engine.replan();
    assert!(
        engine.render_hub().load().shot().transitioning(),
        "the Move to C runs"
    );
    let second = greens(&control).expect("drawn");
    assert!(
        second * 2 > before,
        "the cube is in view during the Move to C, started during the Move to B: \
         {second}, {before} before"
    );
}

/// A one-sided model seen from its back hides nothing during a Move, as it doesn't at
/// rest: a red plane turned away from the camera, between it and a green cube in a 3D
/// group, draws nothing, and the cube shows through it all the way through a Move that
/// slides the group and steps the camera back. Each model a Move's track draws goes
/// behind the depth of the others; before, that depth was drawn from both faces of
/// every model, so the plane's unseen back face hid the cube while the Move ran.
#[test]
fn a_back_face_a_move_doesnt_draw_hides_nothing() {
    use jstream_media::Timebase;
    use jstream_platform::fake::FakeClock;
    use jstream_protocol::{Action, Call, Easing, Settings, TransitionPresetId};
    let _gpu = super::one_gpu_test_at_a_time();
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new();
    engine.set_source_clock(std::sync::Arc::new(clock.clone()));
    let control = connected(&engine);
    let mut screen = boxed(960.0, 700.0, (900.0, 900.0), -300.0);
    screen.turn_deg = finite(180.0);
    batch(
        &control,
        edits(vec![
            create("main"),
            create("rig"),
            Edit::SceneSetRole {
                scene_id: SceneId::new("rig"),
                role: SceneRole::Group,
            },
            share(true),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("main"),
                camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
            },
            model("green", "cube", "#00ff00"),
            model("red_screen", "plane", "#ff0000"),
            Edit::SourceCreate {
                source_id: SourceId::new("rig_src"),
                name: "Rig".into(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new("rig"),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
            place(
                "rig",
                "cube",
                "green",
                boxed(960.0, 700.0, (200.0, 200.0), -600.0),
            ),
            place(
                "main",
                "rig_item",
                "rig_src",
                boxed(960.0, 540.0, (1920.0, 1080.0), 0.0),
            ),
            place("main", "screen", "red_screen", screen),
        ]),
    )
    .expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    let Some(before) = greens(&control) else {
        return;
    };
    assert!(
        before > 1000,
        "the cube shows through the plane's back before the Move: {before}"
    );
    batch(
        &control,
        edits(vec![
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("main"),
                name: "K".into(),
            },
            Edit::ItemSetGeometry {
                item_id: ItemId::new("rig_item"),
                scene_id: Some(SceneId::new("k")),
                geometry: boxed(1060.0, 540.0, (1920.0, 1080.0), 0.0),
            },
            // The view moves too, so the Move draws the scene item by item.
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
    let during = greens(&control).expect("drawn");
    assert!(
        during * 2 > before,
        "half-way through the Move the cube still shows through the plane's back: {during} \
         green pixels, {before} before"
    );
}
