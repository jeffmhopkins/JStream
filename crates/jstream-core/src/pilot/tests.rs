use super::*;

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
    }
}

fn family() -> SceneId {
    SceneId::new("a")
}

fn on(at: f64) -> Pilots {
    let mut pilots = Pilots::default();
    assert!(pilots.enable(&family(), PilotMode::Walk, &camera(), 1080, t(at)));
    pilots
}

/// Ticks `pilots` every 10 ms from `from` to `to` seconds, as the pilot thread does.
fn run(pilots: &mut Pilots, from: f64, to: f64) -> bool {
    let mut changed = false;
    let mut at = from;
    while at < to {
        at = (at + 0.01).min(to);
        changed |= pilots.tick(t(at));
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
        pilots.tick(t(at));
        pilots
            .input(&family(), &me, &forward(false), t(at))
            .expect("still driving");
    }
    let [x, y, z] = eye(&pilots);
    assert_eq!((x, y), (960.0, 540.0), "straight ahead, on the level");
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
    assert_eq!(y, 540.0);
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
    assert!(!pilots.tick(t(1.0 + RELEASE_SECS / 2.0)));
    assert!(pilots.any());
    assert!(pilots.tick(t(1.0 + RELEASE_SECS + 0.01)));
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
    assert!(pilots.enable(&family(), PilotMode::Walk, &elsewhere, 1080, t(1.1)));
    assert!(pilots.enabled(&family()));
    assert_eq!(eye(&pilots), [0.0, 540.0, 500.0]);
    assert!(
        !pilots.enable(&family(), PilotMode::Walk, &camera(), 1080, t(1.2)),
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
    pilots.tick(t(0.5));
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
