use super::*;
use world::{Solid, World};

impl Pilots {
    /// [`Pilots::tick`] in a scene with nothing in it.
    fn tick_flat(&mut self, at: MediaTime) -> bool {
        self.tick(at, |_, _| World::default())
    }
}

/// Running pace on a 1080-pixel canvas, in scene pixels a second.
const RUN_MPS_PX: f64 = walk::RUN_MPS * 360.0;

fn f(v: f32) -> Finite32 {
    Finite32::new(v).expect("finite")
}

/// `secs` seconds on a microsecond clock.
fn t(secs: f64) -> MediaTime {
    MediaTime::new(
        (secs * 1e6).round() as i64,
        jstream_media::Timebase::new(1, 1_000_000).expect("timebase"),
    )
}

/// A camera at (960, 540, 1000) looking straight into the scene, on a 1080-pixel canvas
/// (360 px a metre).
fn camera() -> SceneCamera {
    SceneCamera {
        position: Vec3::new(960.0, 540.0, 1000.0).expect("finite"),
        target: Vec3::new(960.0, 540.0, 0.0).expect("finite"),
        ..SceneCamera::framing(jstream_protocol::Canvas::DEFAULT)
    }
}

fn forward(run: bool) -> PilotControls {
    PilotControls {
        moves: [Finite32::ZERO, Finite32::ZERO, Finite32::ONE],
        look: [Finite32::ZERO; 2],
        run,
        jump: false,
        roll: Finite32::ZERO,
        use_item: false,
    }
}

fn family() -> SceneId {
    SceneId::new("a")
}

fn on(at: f64) -> Pilots {
    let mut pilots = Pilots::default();
    assert!(pilots.enable(&family(), Some(PilotMode::Walk), &camera(), 1080, t(at)));
    pilots
}

/// Ticks `pilots` every 10 ms from `from` to `to` seconds, as the pilot thread does.
fn run(pilots: &mut Pilots, from: f64, to: f64) -> bool {
    let mut changed = false;
    let mut at = from;
    while at < to {
        at = (at + 0.01).min(to);
        changed |= pilots.tick_flat(t(at));
    }
    changed
}

fn eye(pilots: &Pilots) -> [f64; 3] {
    pilots.by_family[&family()].body.pose.eye
}

#[test]
fn a_pilot_starts_where_the_camera_was_drawn() {
    let pilots = on(0.0);
    let info = pilots.info(&family(), 1080);
    assert!(info.enabled && !info.driven);
    assert_eq!(info.position, Vec3::new(960.0, 540.0, 1000.0));
    assert_eq!((info.yaw_deg.get(), info.pitch_deg.get()), (0.0, 0.0));
    assert_eq!(info.px_per_m.get(), 360.0);
    // Drawn at once, it is the camera it started from.
    let drawn = pilots.drawn()[&family()];
    assert!(!drawn.moves());
    let seen = drawn.apply(camera(), t(0.5));
    assert_eq!(seen.position, camera().position);
    assert_eq!(seen.target, camera().target);
}

#[test]
fn holding_forward_walks_into_the_scene_at_walking_pace() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    assert_eq!(
        pilots.input(&family(), &me, &forward(false), t(0.0)),
        Ok(true),
        "the first input drives it"
    );
    // A tenth of a second at a time, as the input keeps coming.
    for i in 1..=20 {
        let at = f64::from(i) * 0.1;
        pilots.tick_flat(t(at));
        pilots
            .input(&family(), &me, &forward(false), t(at))
            .expect("still driving");
    }
    let [x, y, z] = eye(&pilots);
    assert_eq!(x, 960.0, "straight ahead");
    assert!((y - 540.0).abs() < 1e-6, "on the level: {y}");
    // Two seconds at 1.4 m/s is 2.8 m, less the moment it takes to reach full pace.
    let walked = (1000.0 - z) / 360.0;
    assert!((2.5..2.8).contains(&walked), "{walked} m");
    let info = pilots.info(&family(), 1080);
    assert!((info.speed_mps.get() - 1.4).abs() < 0.01, "{info:?}");
}

#[test]
fn running_is_faster_and_diagonals_are_not() {
    let me = ClientId::new("me");
    let walked = |controls: PilotControls| {
        let mut pilots = on(0.0);
        pilots.input(&family(), &me, &controls, t(0.0)).expect("on");
        run(&mut pilots, 0.0, 0.9);
        let [x, _, z] = eye(&pilots);
        (x - 960.0).hypot(z - 1000.0)
    };
    let walk = walked(forward(false));
    let run = walked(forward(true));
    assert!(run > walk * 2.5, "{run} vs {walk}");
    let diagonal = walked(PilotControls {
        moves: [Finite32::ONE, Finite32::ZERO, Finite32::ONE],
        ..forward(false)
    });
    assert!((diagonal - walk).abs() < 1e-6, "{diagonal} vs {walk}");
}

#[test]
fn looking_turns_the_walk_and_holds_the_head_short_of_straight_up() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    let look = PilotControls {
        look: [f(90.0), f(120.0)],
        ..PilotControls::default()
    };
    pilots.input(&family(), &me, &look, t(0.0)).expect("on");
    run(&mut pilots, 0.0, 0.01);
    let info = pilots.info(&family(), 1080);
    assert_eq!((info.yaw_deg.get(), info.pitch_deg.get()), (90.0, 89.0));
    // Facing right (+x), forward walks along +x, still on the level although it looks
    // up.
    pilots
        .input(&family(), &me, &forward(false), t(0.01))
        .expect("on");
    run(&mut pilots, 0.01, 1.0);
    let [x, y, z] = eye(&pilots);
    assert!(x > 960.0 + 300.0, "{x}");
    assert!((y - 540.0).abs() < 1e-6, "{y}");
    assert!((z - 1000.0).abs() < 1e-6, "{z}");
}

#[test]
fn letting_go_stops_and_so_does_input_that_stops_coming() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    pilots
        .input(&family(), &me, &forward(false), t(0.0))
        .expect("on");
    run(&mut pilots, 0.0, 0.5);
    pilots
        .input(&family(), &me, &PilotControls::default(), t(0.5))
        .expect("on");
    run(&mut pilots, 0.5, 1.5);
    let stopped = eye(&pilots);
    run(&mut pilots, 1.5, 2.0);
    assert_eq!(eye(&pilots), stopped, "it came to rest");
    assert!(!pilots.drawn()[&family()].moves(), "and draws still");

    // Input that stops coming lets go after a second.
    pilots
        .input(&family(), &me, &forward(false), t(2.0))
        .expect("on");
    run(&mut pilots, 2.0, 3.5);
    let a = eye(&pilots);
    run(&mut pilots, 3.5, 5.0);
    assert_eq!(eye(&pilots), a, "stopped once the input went quiet");
}

#[test]
fn one_session_drives_until_it_goes() {
    let mut pilots = on(0.0);
    let (me, you) = (ClientId::new("me"), ClientId::new("you"));
    assert_eq!(
        pilots.input(&family(), &me, &forward(false), t(0.0)),
        Ok(true)
    );
    assert_eq!(
        pilots.input(&family(), &me, &forward(false), t(0.0)),
        Ok(false)
    );
    assert_eq!(
        pilots.input(&family(), &you, &forward(false), t(0.0)),
        Err(Refused::Driven)
    );
    assert_eq!(
        pilots.forget(&me),
        vec![Change {
            family: family(),
            enabled: true,
            driven: false
        }]
    );
    assert!(pilots.enabled(&family()), "still on");
    assert_eq!(
        pilots.input(&family(), &you, &forward(false), t(0.0)),
        Ok(true)
    );
    assert_eq!(
        Pilots::default().input(&family(), &you, &forward(false), t(0.0)),
        Err(Refused::Off)
    );
}

#[test]
fn the_render_thread_draws_between_the_last_two_steps() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    pilots
        .input(&family(), &me, &forward(true), t(0.0))
        .expect("on");
    run(&mut pilots, 0.0, 1.0);
    let drawn = pilots.drawn()[&family()];
    assert!(drawn.moves());
    let (t0, from) = drawn.from;
    let (t1, to) = drawn.to;
    let z = |at: f64| f64::from(drawn.apply(camera(), t(at)).position.z.get());
    // One step behind: at t1 it shows `from`, a step later `to`, halfway between them
    // halfway along.
    assert!((z(t0 + STEP) - from.eye[2]).abs() < 0.01);
    assert!((z(t1 + STEP) - to.eye[2]).abs() < 0.01);
    let mid = z((t0 + t1) / 2.0 + STEP);
    assert!(
        (mid - (from.eye[2] + to.eye[2]) / 2.0).abs() < 0.01,
        "{mid}"
    );
}

#[test]
fn turned_off_it_glides_back_and_is_forgotten() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    let turn = PilotControls {
        look: [f(170.0), Finite32::ZERO],
        ..forward(true)
    };
    pilots.input(&family(), &me, &turn, t(0.0)).expect("on");
    run(&mut pilots, 0.0, 1.0);
    assert!(pilots.disable(&family(), t(1.0)));
    assert!(!pilots.disable(&family(), t(1.0)), "already off");
    assert!(!pilots.enabled(&family()));
    assert_eq!(
        pilots.input(&family(), &me, &forward(false), t(1.0)),
        Err(Refused::Off)
    );
    let drawn = pilots.drawn()[&family()];
    assert!(drawn.moves());
    let away = drawn.apply(camera(), t(1.0));
    assert_ne!(away.position, camera().position);
    let half = drawn.apply(camera(), t(1.0 + RELEASE_SECS / 2.0));
    let back = drawn.apply(camera(), t(1.0 + RELEASE_SECS));
    assert_eq!(back, camera(), "back home");
    let between = |v: f32, a: f32, b: f32| (a.min(b)..=a.max(b)).contains(&v);
    assert!(between(
        half.position.z.get(),
        away.position.z.get(),
        back.position.z.get()
    ));
    // The glide over, the pilot is gone.
    assert!(!pilots.tick_flat(t(1.0 + RELEASE_SECS / 2.0)));
    assert!(pilots.any());
    assert!(pilots.tick_flat(t(1.0 + RELEASE_SECS + 0.01)));
    assert!(!pilots.any());
}

#[test]
fn turned_on_while_gliding_back_it_starts_again_from_the_camera_drawn() {
    let mut pilots = on(0.0);
    assert!(pilots.disable(&family(), t(1.0)));
    let elsewhere = SceneCamera {
        position: Vec3::new(0.0, 540.0, 500.0).expect("finite"),
        ..camera()
    };
    assert!(pilots.enable(&family(), Some(PilotMode::Walk), &elsewhere, 1080, t(1.1)));
    assert!(pilots.enabled(&family()));
    assert_eq!(eye(&pilots), [0.0, 540.0, 500.0]);
    assert!(
        !pilots.enable(&family(), Some(PilotMode::Walk), &camera(), 1080, t(1.2)),
        "already on"
    );
}

#[test]
fn a_stalled_thread_skips_the_time_it_missed() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    pilots
        .input(&family(), &me, &forward(true), t(0.0))
        .expect("on");
    // A wake after half a second steps a quarter of one, and no more.
    pilots.tick_flat(t(0.5));
    let z = eye(&pilots)[2];
    let most = RUN_MPS_PX * f64::from(MAX_STEPS) * STEP;
    assert!(1000.0 - z <= most, "{z}");
    assert_eq!(pilots.by_family[&family()].stepped, 0.5);
}

#[test]
fn a_pilot_standing_still_changes_nothing_it_draws() {
    let mut pilots = on(0.0);
    assert!(!run(&mut pilots, 0.0, 0.5), "nobody drives it");
    let me = ClientId::new("me");
    pilots
        .input(&family(), &me, &forward(false), t(0.5))
        .expect("on");
    assert!(run(&mut pilots, 0.5, 0.7), "it walks");
    pilots
        .input(&family(), &me, &PilotControls::default(), t(0.7))
        .expect("on");
    run(&mut pilots, 0.7, 1.5);
    assert!(!run(&mut pilots, 1.5, 2.0), "at rest, it publishes nothing");
}

/// Ticks `pilots` every 10 ms from `from` to `to` seconds in `world`.
fn run_in(pilots: &mut Pilots, world: &World, from: f64, to: f64) {
    let mut at = from;
    while at < to {
        at = (at + 0.01).min(to);
        pilots.tick(t(at), |_, _| world.clone());
    }
}

/// A box from `min` to `max`, square to the scene's axes.
fn block(min: [f64; 3], max: [f64; 3]) -> Solid {
    let map = |p: [f64; 3]| p;
    Solid::of(min.map(|v| v as f32), max.map(|v| v as f32), map).expect("a box")
}

/// The feet of a walker whose eye is at `eye`, on a 1080-pixel canvas.
fn feet(eye: [f64; 3]) -> f64 {
    eye[1] + walk::EYE_M * 360.0
}

fn body(pilots: &Pilots) -> walk::Body {
    pilots.by_family[&family()].body
}

#[test]
fn a_walker_falls_to_the_ground_and_stands_there() {
    let mut pilots = on(0.0);
    let ground = 2000.0;
    let world = World {
        ground: Some(ground),
        solids: Vec::new(),
        ..World::default()
    };
    run_in(&mut pilots, &world, 0.0, 2.0);
    assert!(
        (feet(eye(&pilots)) - ground).abs() < 1e-6,
        "{:?}",
        eye(&pilots)
    );
    assert!(body(&pilots).grounded);
    assert!(pilots.info(&family(), 1080).grounded);
}

#[test]
fn a_wall_stops_a_walker_and_it_slides_along_one_met_at_an_angle() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    let floor = feet([0.0, 540.0, 0.0]);
    // A wall across the way, 2 m ahead.
    let wall = block([-20000.0, 0.0, 200.0], [20000.0, floor, 280.0]);
    let world = World {
        ground: None,
        solids: vec![wall],
        ..World::default()
    };
    pilots
        .input(&family(), &me, &forward(true), t(0.0))
        .expect("on");
    for i in 0..30 {
        let from = f64::from(i) * 0.1;
        run_in(&mut pilots, &world, from, from + 0.1);
        pilots
            .input(&family(), &me, &forward(true), t(from + 0.1))
            .expect("on");
    }
    let z = eye(&pilots)[2];
    // Stopped a body's radius short of the wall's near face.
    assert!((z - (280.0 + 0.3 * 360.0)).abs() < 1.0, "{z}");

    // Turned 45° to the wall, it slides along it.
    let mut pilots = on(0.0);
    let half = PilotControls {
        look: [f(45.0), Finite32::ZERO],
        ..forward(true)
    };
    pilots.input(&family(), &me, &half, t(0.0)).expect("on");
    for i in 0..30 {
        let from = f64::from(i) * 0.1;
        run_in(&mut pilots, &world, from, from + 0.1);
        pilots
            .input(&family(), &me, &forward(true), t(from + 0.1))
            .expect("on");
    }
    let [x, _, z] = eye(&pilots);
    assert!(z > 280.0, "{z}");
    assert!(x > 960.0 + 1000.0, "slid along: {x}");
}

/// Walks forward for `secs` in `world`, from the camera's place.
fn walk_into(world: &World, secs: f64, jump: bool) -> Pilots {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    let go = PilotControls {
        jump,
        ..forward(false)
    };
    let steps = (secs / 0.1).round() as u32;
    for i in 0..steps {
        let from = f64::from(i) * 0.1;
        pilots.input(&family(), &me, &go, t(from)).expect("on");
        run_in(&mut pilots, world, from, from + 0.1);
    }
    pilots
}

#[test]
fn a_walker_climbs_a_low_step_but_not_a_high_one() {
    let floor = feet([0.0, 540.0, 0.0]);
    let tread = |rise_m: f64| World {
        ground: None,
        solids: vec![block(
            [0.0, floor - rise_m * 360.0, -4000.0],
            [2000.0, floor, 600.0],
        )],
        ..World::default()
    };
    let low = walk_into(&tread(0.2), 3.0, false);
    assert!(
        (feet(eye(&low)) - (floor - 0.2 * 360.0)).abs() < 1.0,
        "on the step: {:?}",
        eye(&low)
    );
    assert!(eye(&low)[2] < 600.0, "and on along it");
    let high = walk_into(&tread(0.8), 3.0, false);
    assert!((feet(eye(&high)) - floor).abs() < 1.0, "{:?}", eye(&high));
    assert!(eye(&high)[2] > 600.0, "stopped before it: {:?}", eye(&high));
}

#[test]
fn a_jump_lifts_a_walker_onto_what_it_could_not_step_up() {
    let floor = feet([0.0, 540.0, 0.0]);
    let world = World {
        ground: None,
        solids: vec![block(
            [0.0, floor - 0.6 * 360.0, -4000.0],
            [2000.0, floor, 600.0],
        )],
        ..World::default()
    };
    let jumped = walk_into(&world, 3.0, true);
    assert!(
        feet(eye(&jumped)) < floor - 0.5 * 360.0,
        "up on the block: {:?}",
        eye(&jumped)
    );
}

#[test]
fn a_flyer_goes_where_it_looks_and_up_through_anything() {
    let mut pilots = Pilots::default();
    pilots.enable(&family(), Some(PilotMode::Fly), &camera(), 1080, t(0.0));
    let me = ClientId::new("me");
    let rise = PilotControls {
        moves: [Finite32::ZERO, Finite32::ONE, Finite32::ZERO],
        ..PilotControls::default()
    };
    pilots.input(&family(), &me, &rise, t(0.0)).expect("on");
    let floor = feet([0.0, 540.0, 0.0]);
    let world = World {
        ground: Some(floor),
        solids: vec![block([0.0, 0.0, 0.0], [2000.0, 500.0, 2000.0])],
        ..World::default()
    };
    run_in(&mut pilots, &world, 0.0, 0.9);
    let [x, y, z] = eye(&pilots);
    assert!(y < 540.0 - 500.0, "it rose: {y}");
    assert_eq!((x, z), (960.0, 1000.0));
    assert!(!pilots.info(&family(), 1080).grounded);
}

#[test]
fn a_box_pushes_a_sphere_out_through_its_nearest_side() {
    let b = block([0.0, 0.0, 0.0], [100.0, 100.0, 100.0]);
    let (n, depth) = b.push([50.0, -5.0, 50.0], 10.0).expect("touching the top");
    assert_eq!(n, [0.0, -1.0, 0.0]);
    assert!((depth - 5.0).abs() < 1e-9);
    let (n, depth) = b.push([95.0, 50.0, 50.0], 10.0).expect("inside");
    assert_eq!(n, [1.0, 0.0, 0.0]);
    assert!((depth - 15.0).abs() < 1e-9);
    assert_eq!(b.push([150.0, 50.0, 50.0], 10.0), None);
    // A flat box keeps a side to be pushed off.
    let card = block([0.0, 0.0, 0.0], [100.0, 100.0, 0.0]);
    assert!(card.push([50.0, 50.0, 5.0], 10.0).is_some());
}

#[test]
fn a_keyframe_switch_glides_the_pilot_to_its_camera_and_it_walks_on_from_there() {
    let mut pilots = on(0.0);
    assert!(!pilots.go_to(&family(), SceneId::new("a"), None, 1.0, t(0.0)));
    assert_eq!(pilots.shown(&family()), Some(&SceneId::new("a")));
    // The keyframe's camera stands to the right, turned to look back along +x: a yaw
    // of -90, reached the short way round.
    let shot = SceneCamera {
        position: Vec3::new(1500.0, 540.0, 1000.0).expect("finite"),
        target: Vec3::new(500.0, 540.0, 1000.0).expect("finite"),
        ..camera()
    };
    assert!(pilots.go_to(&family(), SceneId::new("a2"), Some(&shot), 1.0, t(0.0)));
    // Input waits until it lands.
    pilots
        .input(&family(), &ClientId::new("me"), &forward(true), t(0.0))
        .expect("on");
    run(&mut pilots, 0.0, 0.5);
    let half = body(&pilots).pose;
    assert!((half.eye[0] - 1230.0).abs() < 20.0, "halfway: {half:?}");
    assert!(half.yaw_deg > -90.0 && half.yaw_deg < 0.0, "{half:?}");
    run(&mut pilots, 0.5, 1.1);
    let landed = body(&pilots).pose;
    assert_eq!(landed.eye, [1500.0, 540.0, 1000.0]);
    assert!((landed.yaw_deg + 90.0).abs() < 1e-9, "{landed:?}");
    // It carries on from the shot: walking now heads along -x.
    pilots
        .input(&family(), &ClientId::new("me"), &forward(false), t(1.1))
        .expect("on");
    run(&mut pilots, 1.1, 1.6);
    let walked = body(&pilots).pose.eye;
    assert!(walked[0] < 1400.0, "{walked:?}");
    assert!(
        (walked[1] - 540.0).abs() < 1e-6,
        "it stands where it landed"
    );
}

/// Getting out of a vehicle while pilot mode stays on lets it glide home from where it
/// was flown, the pilot keeps its driver, and getting back in mid-glide takes it from
/// where it is drawn.
#[test]
fn a_vehicle_left_while_the_pilot_stays_on_glides_home_from_where_it_was() {
    let ship = ItemId::new("ship");
    let settings = PilotVehicle {
        item_id: ship.clone(),
        handling: jstream_protocol::PilotHandling::FreeFlight,
        max_speed_mps: None,
        nose_deg: Finite32::ZERO,
    };
    let stored = ItemGeometry::covering_canvas(1920, 1080).expect("canvas");
    let mut pilots = Pilots::default();
    assert!(pilots.enable_vehicle(
        &family(),
        (&ship, &settings, &stored),
        &camera(),
        1080,
        t(0.0)
    ));
    let me = ClientId::new("me");
    assert_eq!(
        pilots.input(&family(), &me, &forward(false), t(0.0)),
        Ok(true)
    );
    run(&mut pilots, 0.0, 1.0);
    let flown = pilots.vehicles()[&ship].apply(stored, t(1.0));
    assert_ne!(flown, stored, "it flew");

    // Out, on foot: it is where it was flown, and glides home.
    assert!(!pilots.enable(&family(), Some(PilotMode::Walk), &camera(), 1080, t(1.0)));
    assert_eq!(pilots.vehicles()[&ship].apply(stored, t(1.0)), flown);
    assert!(pilots.driven(&family()), "the driver stays at the controls");
    run(&mut pilots, 1.0, 1.0 + RELEASE_SECS / 2.0);
    let halfway = pilots.vehicles()[&ship].apply(stored, t(1.0 + RELEASE_SECS / 2.0));
    assert!(halfway != flown && halfway != stored, "{halfway:?}");

    // Back in mid-glide, it is taken from where it is drawn.
    let at = 1.0 + RELEASE_SECS / 2.0;
    assert!(!pilots.enable_vehicle(
        &family(),
        (&ship, &settings, &stored),
        &camera(),
        1080,
        t(at)
    ));
    let aboard = pilots.vehicles()[&ship].apply(stored, t(at));
    for (a, b) in [
        (aboard.center.x.get(), halfway.center.x.get()),
        (aboard.center.y.get(), halfway.center.y.get()),
        (aboard.depth_px.get(), halfway.depth_px.get()),
    ] {
        assert!((a - b).abs() < 1e-2, "{aboard:?} vs {halfway:?}");
    }

    // Out again and home: it is let go.
    assert!(!pilots.enable(&family(), Some(PilotMode::Fly), &camera(), 1080, t(at)));
    run(&mut pilots, at, at + RELEASE_SECS + 0.05);
    assert!(pilots.vehicles().is_empty(), "home and let go");
}

/// The two triangles of the quad `a b c d`, its corners in order.
fn quad(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> [world::Triangle; 2] {
    [[a, b, c], [a, c, d]]
}

/// A hollow room's surface, by its triangles: a floor at `floor` and four walls from
/// `x0..x1` and `z0..z1`, `height` tall. No box around it would let a pilot inside.
fn room(
    floor: f64,
    (x0, x1): (f64, f64),
    (z0, z1): (f64, f64),
    height: f64,
) -> Vec<world::Triangle> {
    let top = floor - height;
    let mut out = Vec::new();
    out.extend(quad(
        [x0, floor, z0],
        [x1, floor, z0],
        [x1, floor, z1],
        [x0, floor, z1],
    ));
    for (a, b) in [
        ([x0, z0], [x1, z0]),
        ([x1, z0], [x1, z1]),
        ([x1, z1], [x0, z1]),
        ([x0, z1], [x0, z0]),
    ] {
        out.extend(quad(
            [a[0], floor, a[1]],
            [b[0], floor, b[1]],
            [b[0], top, b[1]],
            [a[0], top, a[1]],
        ));
    }
    out
}

/// Inside a hollow model a walker stands on its floor and stops at its walls, and is
/// never pushed out through its roof as it would be out of a box around it.
#[test]
fn a_walker_inside_a_hollow_model_stands_on_its_floor_and_stops_at_its_walls() {
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    let start = feet(eye(&pilots));
    // The room's floor is 200 px under the walker's feet, the scene's ground far below.
    let floor = start + 200.0;
    let world = World {
        ground: Some(start + 5000.0),
        triangles: room(floor, (0.0, 2000.0), (-1000.0, 2000.0), 1500.0),
        ..World::default()
    };
    run_in(&mut pilots, &world, 0.0, 1.0);
    assert!(
        (feet(eye(&pilots)) - floor).abs() < 1e-6,
        "{:?}",
        eye(&pilots)
    );
    assert!(body(&pilots).grounded);
    pilots
        .input(&family(), &me, &forward(true), t(1.0))
        .expect("on");
    for i in 0..30 {
        let from = 1.0 + f64::from(i) * 0.1;
        run_in(&mut pilots, &world, from, from + 0.1);
        pilots
            .input(&family(), &me, &forward(true), t(from + 0.1))
            .expect("on");
    }
    let [x, _, z] = eye(&pilots);
    // A body's radius short of the far wall, still inside, still on the floor.
    assert!((z - (-1000.0 + 0.3 * 360.0)).abs() < 1.0, "{z}");
    assert!((0.0..=2000.0).contains(&x));
    assert!((feet(eye(&pilots)) - floor).abs() < 1e-6);
}

#[test]
fn a_triangle_pushes_a_sphere_out_on_the_side_it_is_and_a_line_down_meets_it_from_above() {
    let t: world::Triangle = [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [0.0, 0.0, 100.0]];
    // A sphere above the triangle (y grows down) is pushed up; one below, down.
    let (n, depth) = world::triangle_push(&t, [10.0, -5.0, 10.0], 20.0).expect("overlaps");
    assert!(
        (n[1] + 1.0).abs() < 1e-9 && (depth - 15.0).abs() < 1e-9,
        "{n:?} {depth}"
    );
    let (n, _) = world::triangle_push(&t, [10.0, 5.0, 10.0], 20.0).expect("overlaps");
    assert!((n[1] - 1.0).abs() < 1e-9);
    assert!(world::triangle_push(&t, [10.0, -30.0, 10.0], 20.0).is_none());
    // Past its edge, the nearest point is on the edge.
    let (n, _) = world::triangle_push(&t, [-5.0, 0.0, 10.0], 20.0).expect("by its edge");
    assert!((n[0] + 1.0).abs() < 1e-9, "{n:?}");
    let (down, normal) = world::triangle_down_hit(&t, [10.0, -50.0, 10.0], 100.0).expect("met");
    assert!(
        (down - 50.0).abs() < 1e-9 && normal[1] < 0.0,
        "{down} {normal:?}"
    );
    assert!(
        world::triangle_down_hit(&t, [10.0, -50.0, 10.0], 40.0).is_none(),
        "out of reach"
    );
    assert!(
        world::triangle_down_hit(&t, [80.0, -50.0, 80.0], 100.0).is_none(),
        "beside it"
    );
}

fn item(id: &str) -> ItemId {
    ItemId::new(id)
}

#[test]
fn a_walker_uses_the_nearest_item_it_looks_at_within_reach_once_a_press() {
    use jstream_protocol::PilotOn;
    let mut pilots = on(0.0);
    let me = ClientId::new("me");
    // The eye is at z 1000 looking down -z; reach is 2.5 m, 900 px.
    let lever = block([900.0, 500.0, 150.0], [1020.0, 600.0, 250.0]);
    let behind = block([900.0, 500.0, 0.0], [1020.0, 600.0, 100.0]);
    let far = block([900.0, 500.0, -600.0], [1020.0, 600.0, -500.0]);
    let items = [
        (item("behind"), behind, true, false),
        (item("far"), far, true, false),
        (item("lever"), lever, true, false),
    ];
    assert_eq!(pilots.interact(&family(), &items), Vec::new());
    assert_eq!(pilots.info(&family(), 1080).can_use, Some(item("lever")));

    let press = |use_item| PilotControls {
        use_item,
        ..forward(false)
    };
    pilots
        .input(&family(), &me, &press(true), t(0.0))
        .expect("on");
    assert_eq!(
        pilots.interact(&family(), &items),
        vec![(item("lever"), PilotOn::Use)]
    );
    assert_eq!(
        pilots.interact(&family(), &items),
        Vec::new(),
        "one press, one use"
    );
    pilots
        .input(&family(), &me, &press(true), t(0.01))
        .expect("on");
    assert_eq!(
        pilots.interact(&family(), &items),
        Vec::new(),
        "held is not pressed again"
    );
    pilots
        .input(&family(), &me, &press(false), t(0.02))
        .expect("on");
    pilots
        .input(&family(), &me, &press(true), t(0.03))
        .expect("on");
    assert_eq!(
        pilots.interact(&family(), &items),
        vec![(item("lever"), PilotOn::Use)]
    );

    let out_of_reach = [(item("far"), far, true, false)];
    pilots
        .input(&family(), &me, &press(false), t(0.04))
        .expect("on");
    pilots
        .input(&family(), &me, &press(true), t(0.05))
        .expect("on");
    assert_eq!(pilots.interact(&family(), &out_of_reach), Vec::new());
    assert_eq!(pilots.info(&family(), 1080).can_use, None);
}

#[test]
fn a_walker_entering_and_leaving_a_zone_fires_each_once() {
    use jstream_protocol::PilotOn;
    let mut pilots = on(0.0);
    let around = block([800.0, 400.0, 900.0], [1100.0, 1200.0, 1100.0]);
    let elsewhere = block([3000.0, 400.0, 900.0], [3300.0, 1200.0, 1100.0]);
    let zone = |solid| [(item("door"), solid, false, true)];
    assert_eq!(pilots.interact(&family(), &zone(elsewhere)), Vec::new());
    assert_eq!(
        pilots.interact(&family(), &zone(around)),
        vec![(item("door"), PilotOn::Enter)]
    );
    assert_eq!(pilots.interact(&family(), &zone(around)), Vec::new());
    assert_eq!(
        pilots.interact(&family(), &zone(elsewhere)),
        vec![(item("door"), PilotOn::Exit)]
    );
    assert_eq!(
        pilots.info(&family(), 1080).can_use,
        None,
        "a zone is not used"
    );

    assert_eq!(
        pilots.interact(&family(), &zone(around)),
        vec![(item("door"), PilotOn::Enter)]
    );
    assert!(pilots.disable(&family(), t(0.1)));
    assert_eq!(
        pilots.interact(&family(), &zone(around)),
        Vec::new(),
        "off, it fires nothing"
    );
}
