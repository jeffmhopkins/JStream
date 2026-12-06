//! Pilot mode through the engine: `pilot.set_enabled` turns a scene family's pilot on
//! and off from any session, `pilot.input` drives it from one session at a time, the
//! `jstream-pilot` thread walks it and publishes it on the parameter channel, and
//! `scene.pilot` and `pilot.changed` report it.

use super::{batch, block_on, code, connected, create, drain, query, switch_call};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Action, Batch, Call, Canvas, Edit, Event, Finite32, PilotControls, PilotInfo, PilotMode,
    PilotSwitch, Query, QueryResult, SceneCamera, SceneId,
};

fn set(scene: Option<&str>, enabled: PilotSwitch) -> Call {
    Call::Action {
        action: Action::PilotSetEnabled {
            scene_id: scene.map(SceneId::new),
            enabled,
            mode: None,
            vehicle: None,
        },
    }
}

fn input(scene: &str, forward: f32) -> Call {
    Call::Action {
        action: Action::PilotInput {
            scene_id: SceneId::new(scene),
            controls: PilotControls {
                moves: [
                    Finite32::ZERO,
                    Finite32::ZERO,
                    Finite32::new(forward).expect("finite"),
                ],
                ..PilotControls::default()
            },
        },
    }
}

fn pilot(control: &dyn jstream_control::Control, scene: &str) -> PilotInfo {
    match query(
        control,
        Query::ScenePilot {
            scene_id: SceneId::new(scene),
        },
    )
    .expect("scene.pilot")
    {
        QueryResult::ScenePilot { pilot } => pilot,
        other => panic!("{other:?}"),
    }
}

fn changes(events: Vec<Event>) -> Vec<(String, bool, bool)> {
    events
        .into_iter()
        .filter_map(|event| match event {
            Event::PilotChanged {
                scene_id,
                enabled,
                driven,
            } => Some((scene_id.as_str().to_owned(), enabled, driven)),
            _ => None,
        })
        .collect()
}

/// Scene `a`, 3D, with a keyframe `a2`, and scene `b`, 2D.
fn scenes() -> Batch {
    super::edits(vec![
        create("a"),
        create("b"),
        Edit::SceneSetCamera {
            scene_id: SceneId::new("a"),
            camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
        },
        Edit::SceneCreateVariant {
            scene_id: SceneId::new("a2"),
            variant_of: SceneId::new("a"),
            name: "A2".into(),
        },
    ])
}

#[test]
fn a_pilot_is_turned_on_driven_walked_and_turned_off() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let mut events = control.events();
    batch(&control, scenes()).expect("scenes");
    let off = pilot(&control, "a");
    assert!(!off.enabled && off.position.is_none());
    assert_eq!(off.px_per_m.get(), 360.0, "a third of a 1080-pixel canvas");
    drain(&mut events);

    // Turned on through a keyframe scene, it pilots the family, from its stored camera
    // since nothing has drawn it.
    block_on(control.call(set(Some("a2"), PilotSwitch::On))).expect("on");
    let on = pilot(&control, "a");
    let framing = SceneCamera::framing(Canvas::DEFAULT);
    assert!(on.enabled && !on.driven, "{on:?}");
    assert_eq!(on.mode, Some(PilotMode::Walk));
    assert_eq!(on.position, Some(framing.position));
    assert_eq!(pilot(&control, "a2"), on, "one pilot for the family");
    assert!(hub.load_live().pilots().contains_key(&SceneId::new("a")));
    // On again changes nothing.
    block_on(control.call(set(Some("a"), PilotSwitch::On))).expect("on again");

    // Another session drives it; the first input makes it the driver.
    let driver = connected(&engine);
    block_on(driver.call(input("a", 1.0))).expect("drive");
    let refused = block_on(control.call(input("a", 1.0))).expect_err("driven by another");
    assert_eq!(code(&refused), Some("action_failed"));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let walking = pilot(&control, "a");
    assert!(
        walking.driven && walking.speed_mps.get() > 1.0,
        "{walking:?}"
    );
    let z = |info: &PilotInfo| info.position.expect("on").z.get();
    assert!(z(&walking) < framing.position.z.get(), "it walked in");
    assert!(
        hub.load_live().pilots_move(),
        "the render thread draws it moving"
    );

    // Its session ends: the pilot comes to a stop, still on, and anyone may drive.
    drop(driver);
    std::thread::sleep(std::time::Duration::from_millis(600));
    let stopped = pilot(&control, "a");
    assert!(stopped.enabled && !stopped.driven, "{stopped:?}");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(z(&pilot(&control, "a")), z(&stopped), "it stays put");
    block_on(control.call(input("a", 0.0))).expect("anyone may drive now");

    // Toggled off, it glides back and is forgotten.
    block_on(control.call(set(Some("a"), PilotSwitch::Toggle))).expect("off");
    assert!(!pilot(&control, "a").enabled);
    let refused = block_on(control.call(input("a", 1.0))).expect_err("off");
    assert_eq!(code(&refused), Some("action_failed"));
    assert!(hub.load_live().pilots_move(), "gliding back");
    std::thread::sleep(std::time::Duration::from_millis(900));
    assert!(
        hub.load_live().pilots().is_empty(),
        "the glide over, it is gone"
    );

    assert_eq!(
        changes(drain(&mut events)),
        vec![
            ("a".into(), true, false),
            ("a".into(), true, true),
            ("a".into(), true, false),
            ("a".into(), true, true),
            ("a".into(), false, false),
        ]
    );
}

#[test]
fn no_scene_named_pilots_the_program_and_refusals_change_nothing() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    batch(&control, scenes()).expect("scenes");
    for (call, expected) in [
        (set(Some("b"), PilotSwitch::On), "action_failed"),
        (set(Some("nope"), PilotSwitch::On), "not_found"),
        (input("a", 1.0), "action_failed"),
        (input("a", 2.0), "invalid_argument"),
    ] {
        let failed = block_on(control.call(call.clone())).expect_err("refused");
        assert_eq!(code(&failed), Some(expected), "{call:?}");
    }
    assert!(!pilot(&control, "a").enabled);

    block_on(control.call(switch_call("a2"))).expect("program");
    block_on(control.call(set(None, PilotSwitch::Toggle))).expect("on");
    assert!(pilot(&control, "a").enabled, "the program's family");
    block_on(control.call(set(None, PilotSwitch::Off))).expect("off");
    assert!(!pilot(&control, "a").enabled);

    // `pilot.set_enabled` can be bound; `pilot.input` can't.
    let bind = |action: Action| {
        batch(
            &control,
            Batch::single(Edit::HotkeySet {
                chord: jstream_protocol::Chord::new("F1"),
                action,
            }),
        )
    };
    let refused = bind(Action::PilotInput {
        scene_id: SceneId::new("a"),
        controls: PilotControls::default(),
    })
    .expect_err("input can't be bound");
    assert_eq!(code(&refused), Some("invalid_argument"));
    bind(Action::PilotSetEnabled {
        scene_id: None,
        enabled: PilotSwitch::Toggle,
        mode: None,
        vehicle: None,
    })
    .expect("a toggle can be bound");
}

/// A pilot whose family can no longer be piloted is forgotten at once, so nothing keeps
/// overriding its camera; off where no pilot is on does nothing.
#[test]
fn a_pilot_goes_when_its_family_loses_its_camera_and_off_always_answers() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    batch(&control, scenes()).expect("scenes");
    let mut events = control.events();
    block_on(control.call(set(Some("a"), PilotSwitch::On))).expect("on");
    batch(
        &control,
        Batch::single(Edit::SceneSetCamera {
            scene_id: SceneId::new("a"),
            camera: None,
        }),
    )
    .expect("the camera goes");
    assert!(
        until(|| hub.load_live().pilots().is_empty()),
        "the pilot is gone"
    );
    assert_eq!(
        changes(drain(&mut events)),
        vec![("a".into(), true, false), ("a".into(), false, false)]
    );
    // Off where none is on answers, whatever the scene draws; on is refused.
    block_on(control.call(set(Some("a"), PilotSwitch::Off))).expect("off does nothing");
    let refused = block_on(control.call(set(Some("a"), PilotSwitch::On))).expect_err("no camera");
    assert_eq!(code(&refused), Some("action_failed"));
    let missing = block_on(control.call(set(Some("nope"), PilotSwitch::Off))).expect_err("missing");
    assert_eq!(code(&missing), Some("not_found"));
}

/// Scene `a`, 3D, with a built-in cube model `block`, 600 pixels a side, in the middle.
fn cube(engine: &Engine, control: &dyn jstream_control::Control) {
    use jstream_protocol::{FitMode, ItemId, SourceId, SourceKind, Vec2};
    let mut geometry = jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("canvas");
    geometry.center = Vec2::new(960.0, 540.0).expect("finite");
    geometry.size.width = Finite32::new(600.0).expect("finite");
    geometry.size.height = Finite32::new(600.0).expect("finite");
    geometry.fit_mode = FitMode::Stretch;
    batch(
        control,
        super::edits(vec![
            create("a"),
            Edit::SceneSetCamera {
                scene_id: SceneId::new("a"),
                camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
            },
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
                scene_id: SceneId::new("a"),
                item_id: ItemId::new("block"),
                source_id: SourceId::new("cube"),
                transform: None,
                geometry: Some(geometry),
                opacity: None,
                blend: None,
            },
        ]),
    )
    .expect("scene");
    assert!(engine.settle_sources(), "the sources were built in time");
}

/// A walking pilot meets the scene's models by their surfaces as they are drawn: it
/// stops in front of a cube in its way, where it would have walked through it before.
#[test]
fn a_walker_stops_in_front_of_a_model() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    cube(&engine, &control);
    block_on(control.call(switch_call("a"))).expect("program");
    let hub = engine.render_hub();
    let family = SceneId::new("a");
    let everywhere = ([-1e6; 3], [1e6; 3]);
    let mut triangles = 0;
    for _ in 0..100 {
        let world = crate::snapshot::pilot_world(
            hub.load().shot(),
            (&family, everywhere),
            jstream_media::MediaTime::zero(jstream_media::Timebase::NANOS),
            &hub.load_live(),
        );
        triangles = world.triangles.len();
        if triangles > 0 {
            assert!(world.solids.is_empty(), "its surface, not its box");
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(triangles, 12, "the cube's surface");
    // Far from the cube, none of it is gathered.
    let away = crate::snapshot::pilot_world(
        hub.load().shot(),
        (&family, ([1e5; 3], [1e5 + 10.0; 3])),
        jstream_media::MediaTime::zero(jstream_media::Timebase::NANOS),
        &hub.load_live(),
    );
    assert!(away.triangles.is_empty() && away.solids.is_empty());

    block_on(control.call(set(Some("a"), PilotSwitch::On))).expect("on");
    let start = pilot(&control, "a").position.expect("on").z.get();
    for _ in 0..30 {
        block_on(control.call(input("a", 1.0))).expect("walk");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let stopped = pilot(&control, "a");
    let z = stopped.position.expect("on").z.get();
    assert!(z < start - 100.0, "it walked: {start} to {z}");
    // Three seconds of walking is over four metres: through the cube and out the far side,
    // had it not stopped a body radius in front of the cube's near face.
    assert!(z > 400.0 && z < 420.0, "stopped short of the cube: {z}");
}

/// Waits up to two seconds for `done`, as the pilot thread gets to it.
fn until(done: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    done()
}

/// A keyframe with a camera of its own in a family whose scene has none can be piloted,
/// and its pilot stays on.
#[test]
fn a_keyframe_with_its_own_camera_keeps_its_pilot() {
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    let mut edits = scenes();
    edits.edits.extend([
        Edit::SceneSetCamera {
            scene_id: SceneId::new("a"),
            camera: None,
        },
        Edit::SceneSetCamera {
            scene_id: SceneId::new("a2"),
            camera: Some(SceneCamera::framing(Canvas::DEFAULT)),
        },
    ]);
    batch(&control, edits).expect("scenes");
    block_on(control.call(set(Some("a2"), PilotSwitch::On))).expect("on");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(pilot(&control, "a2").enabled, "still on after many ticks");
    // Losing the keyframe's camera too, nothing in the family can be piloted.
    batch(
        &control,
        Batch::single(Edit::SceneSetCamera {
            scene_id: SceneId::new("a2"),
            camera: None,
        }),
    )
    .expect("the camera goes");
    assert!(
        until(|| hub.load_live().pilots().is_empty()),
        "then it goes"
    );
}

/// A keyframe switch takes a pilot to the keyframe's camera from wherever it walked to,
/// and it carries on from there; a keyframe that keeps the camera leaves it be.
#[test]
fn a_keyframe_switch_takes_the_pilot_to_its_camera() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let mut shot = SceneCamera::framing(Canvas::DEFAULT);
    shot.position = jstream_protocol::Vec3::new(200.0, 400.0, 900.0).expect("finite");
    let mut batch_of = scenes();
    batch_of.edits.extend([
        Edit::SceneSetCamera {
            scene_id: SceneId::new("a2"),
            camera: Some(shot),
        },
        Edit::SceneCreateVariant {
            scene_id: SceneId::new("a3"),
            variant_of: SceneId::new("a"),
            name: "A3".into(),
        },
    ]);
    batch(&control, batch_of).expect("scenes");
    block_on(control.call(switch_call("a"))).expect("program");
    block_on(control.call(set(None, PilotSwitch::On))).expect("on");
    for _ in 0..3 {
        block_on(control.call(input("a", 1.0))).expect("walk");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    block_on(control.call(input("a", 0.0))).expect("stop");
    std::thread::sleep(std::time::Duration::from_millis(800));
    let walked = pilot(&control, "a").position.expect("on");

    // A keyframe with no camera of its own leaves the pilot where it is.
    block_on(control.call(switch_call("a3"))).expect("a3");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(pilot(&control, "a").position, Some(walked));

    // One with its own camera takes it there, and it stays on.
    block_on(control.call(switch_call("a2"))).expect("a2");
    let mut there = None;
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let now = pilot(&control, "a");
        assert!(now.enabled, "{now:?}");
        if now.position == Some(shot.position) {
            there = now.position;
            break;
        }
    }
    assert_eq!(
        there,
        Some(shot.position),
        "it went to the keyframe's camera"
    );

    // From there it walks on.
    for _ in 0..3 {
        block_on(control.call(input("a", 1.0))).expect("walk");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let z = pilot(&control, "a").position.expect("on").z.get();
    assert!(z < shot.position.z.get(), "it walked on from the shot: {z}");
}

/// A pilot drives a vehicle: the item moves and turns as the controls say, where it is
/// drawn and nowhere it is stored, and glides home when pilot mode is turned off.
#[test]
fn a_vehicle_pilot_drives_an_item_and_lets_it_go_home() {
    use jstream_protocol::{ItemId, PilotHandling, PilotVehicle};
    let engine = Engine::new().with_cpu_compositor();
    let hub = engine.render_hub();
    let control = connected(&engine);
    cube(&engine, &control);
    let block = ItemId::new("block");
    let drive = |vehicle: Option<PilotVehicle>, mode: Option<PilotMode>| Call::Action {
        action: Action::PilotSetEnabled {
            scene_id: Some(SceneId::new("a")),
            enabled: PilotSwitch::On,
            mode,
            vehicle,
        },
    };
    let ship = PilotVehicle {
        item_id: block.clone(),
        handling: PilotHandling::FreeFlight,
        max_speed_mps: Some(Finite32::new(10.0).expect("finite")),
        nose_deg: Finite32::ZERO,
    };
    // Each mode check comes before the scene is looked at.
    let refused =
        block_on(control.call(drive(None, Some(PilotMode::Vehicle)))).expect_err("no vehicle");
    assert_eq!(code(&refused), Some("invalid_argument"));
    let missing = PilotVehicle {
        item_id: ItemId::new("nope"),
        ..ship.clone()
    };
    let refused = block_on(control.call(drive(Some(missing), None))).expect_err("no item");
    assert_eq!(code(&refused), Some("not_found"));
    // An item of another scene isn't the family's to drive.
    batch(
        &control,
        super::edits(vec![
            create("b"),
            Edit::ItemAdd {
                scene_id: SceneId::new("b"),
                item_id: ItemId::new("elsewhere"),
                source_id: jstream_protocol::SourceId::new("cube"),
                transform: None,
                geometry: Some(
                    jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("canvas"),
                ),
                opacity: None,
                blend: None,
            },
        ]),
    )
    .expect("scene b");
    let elsewhere = PilotVehicle {
        item_id: ItemId::new("elsewhere"),
        ..ship.clone()
    };
    let refused = block_on(control.call(drive(Some(elsewhere), None))).expect_err("not a's");
    assert_eq!(code(&refused), Some("not_found"));

    block_on(control.call(drive(Some(ship), None))).expect("aboard");
    let aboard = pilot(&control, "a");
    assert_eq!(aboard.mode, Some(PilotMode::Vehicle));
    assert_eq!(aboard.vehicle.as_ref(), Some(&block));
    assert!(
        hub.load_live().pilots().is_empty(),
        "the camera is the scene's"
    );
    assert!(hub.load_live().vehicles().contains_key(&block));
    let start = aboard.position.expect("on");
    for _ in 0..5 {
        block_on(control.call(input("a", 1.0))).expect("thrust");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let flown = pilot(&control, "a");
    let at = flown.position.expect("on");
    assert!(
        at.z.get() < start.z.get() - 200.0,
        "it flew in: {start:?} to {at:?}"
    );
    assert!(flown.speed_mps.get() > 3.0, "{flown:?}");
    assert!(hub.load_live().vehicles_move());
    // Nothing stored moved.
    let Ok(jstream_protocol::QueryResult::StateGet { scenes, .. }) =
        query(&control, jstream_protocol::Query::StateGet)
    else {
        panic!("state.get");
    };
    let stored = scenes
        .iter()
        .flat_map(|scene| scene.items.iter())
        .find(|item| item.item_id == block)
        .and_then(|item| item.geometry)
        .expect("placed");
    assert_eq!(stored.depth_px.get(), 0.0);

    // Off, it glides home and is let go.
    block_on(control.call(set(Some("a"), PilotSwitch::Off))).expect("off");
    assert!(
        until(|| hub.load_live().vehicles().is_empty()),
        "home and let go"
    );
}

/// `on` with no mode leaves a pilot that is on as it is: a bound "on" key pressed while
/// someone flies doesn't drop them to the ground. Naming a mode switches it.
#[test]
fn on_with_no_mode_keeps_the_mode_of_a_pilot_that_is_on() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    batch(&control, scenes()).expect("scenes");
    let on = |mode: Option<PilotMode>| Call::Action {
        action: Action::PilotSetEnabled {
            scene_id: Some(SceneId::new("a")),
            enabled: PilotSwitch::On,
            mode,
            vehicle: None,
        },
    };
    block_on(control.call(on(Some(PilotMode::Fly)))).expect("fly");
    block_on(control.call(on(None))).expect("on again");
    assert_eq!(pilot(&control, "a").mode, Some(PilotMode::Fly));
    block_on(control.call(on(Some(PilotMode::Walk)))).expect("walk");
    assert_eq!(pilot(&control, "a").mode, Some(PilotMode::Walk));
    // Turned off and on with no mode, it walks.
    block_on(control.call(on(Some(PilotMode::Fly)))).expect("fly");
    block_on(control.call(set(Some("a"), PilotSwitch::Off))).expect("off");
    block_on(control.call(on(None))).expect("on");
    assert_eq!(pilot(&control, "a").mode, Some(PilotMode::Walk));
}

/// An item bound to `pilot: use` runs its actions when a walker in reach, looking at it,
/// presses use, and `scene.pilot` names it while it can be used.
#[test]
fn a_walker_uses_a_bound_item_it_looks_at() {
    use jstream_protocol::{BusId, ItemId, MuteTo, PilotOn, Trigger};
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    cube(&engine, &control);
    block_on(control.call(switch_call("a"))).expect("program");
    batch(
        &control,
        super::edits(vec![Edit::BindingSet {
            trigger: Trigger::Pilot {
                item_id: ItemId::new("block"),
                on: PilotOn::Use,
            },
            action: Action::BusMute {
                bus_id: BusId::master(),
                to: MuteTo::Muted,
            },
        }]),
    )
    .expect("binds");
    let muted = || match query(&control, Query::StateGet).expect("state.get") {
        QueryResult::StateGet { buses, .. } => buses
            .iter()
            .find(|bus| bus.bus_id == BusId::master())
            .is_some_and(|bus| bus.muted),
        other => panic!("{other:?}"),
    };

    block_on(control.call(set(Some("a"), PilotSwitch::On))).expect("on");
    // Walk up to the cube, where it stops a body radius from it.
    for _ in 0..30 {
        block_on(control.call(input("a", 1.0))).expect("walk");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        until(|| pilot(&control, "a").can_use == Some(ItemId::new("block"))),
        "in reach and looked at: {:?}",
        pilot(&control, "a")
    );
    assert!(!muted(), "not used yet");
    let press = Call::Action {
        action: Action::PilotInput {
            scene_id: SceneId::new("a"),
            controls: PilotControls {
                use_item: true,
                ..PilotControls::default()
            },
        },
    };
    block_on(control.call(press)).expect("use");
    assert!(until(muted), "the binding ran");
}
