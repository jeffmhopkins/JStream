//! Sky backdrop goldens: the sky drawn into a layer through a camera, placed
//! under a scene and read back.

use jstream_media::FrameSize;
use jstream_protocol::{Canvas, Finite32, SceneCamera, Vec3};

use super::SkyDraw;
use crate::model::Environment;
use crate::tests::open;
use crate::{Color, Compositor, Crop, Image, LegacyTransform, Placement, Scene, Snapshot};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 100;

fn canvas() -> Canvas {
    Canvas {
        width: WIDTH,
        height: HEIGHT,
    }
}

fn vec3(x: f32, y: f32, z: f32) -> Vec3 {
    let f = |v: f32| Finite32::new(v).expect("finite");
    Vec3 {
        x: f(x),
        y: f(y),
        z: f(z),
    }
}

/// A camera at `position` looking along `aim`.
fn looking(position: [f32; 3], aim: [f32; 3]) -> SceneCamera {
    let [x, y, z] = position;
    SceneCamera {
        position: vec3(x, y, z),
        target: vec3(x + aim[0] * 500.0, y + aim[1] * 500.0, z + aim[2] * 500.0),
        ..SceneCamera::framing(canvas())
    }
}

const BLACK: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn gradient() -> Environment<'static> {
    Environment {
        sky: Color {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
        horizon: Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        ground: Color {
            r: 0.0,
            g: 1.0,
            b: 0.0,
            a: 1.0,
        },
        intensity: 1.0,
        turn_deg: 0.0,
        tilt_deg: 0.0,
        roll_deg: 0.0,
        image: None,
    }
}

fn sky(environment: Environment<'_>, camera: SceneCamera) -> SkyDraw<'_> {
    SkyDraw {
        environment,
        camera,
        stars: 0.0,
        star_brightness: 1.0,
        opacity: 1.0,
        deep: super::DeepSky::NONE,
        warp: 0.0,
        travel: 0.0,
        dropping: 0.0,
        pictures: [None; super::MAX_SKY_PICTURES],
    }
}

/// Draws `draw` into a layer, places it over a red background and reads the scene back.
fn shot(compositor: &mut Compositor, draw: &SkyDraw<'_>) -> Snapshot {
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor.draw_sky(draw, &layer).expect("the sky draws");
    let items = [crate::tests::item(
        &layer,
        Placement::Legacy(LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let scene = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::rgb(1.0, 0.0, 0.0),
        items: &items,
    };
    compositor
        .render(&scene, true)
        .expect("the scene renders")
        .pixels()
        .expect("readback was requested")
        .clone()
}

fn rgb(snapshot: &Snapshot, x: u32, y: u32) -> [u8; 3] {
    let p = snapshot.pixel(x, y).expect("inside the canvas");
    [p[0], p[1], p[2]]
}

/// A 16 by 2 panorama: four colours around the horizon, a quarter turn each, four
/// columns wide, so linear filtering inside a quarter reads its own colour.
fn quarters(compositor: &Compositor) -> Image {
    let colours: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    let mut rgba = Vec::new();
    for _ in 0..2 {
        for colour in colours {
            for _ in 0..4 {
                rgba.extend_from_slice(&colour);
            }
        }
    }
    compositor
        .upload_rgba8(16, 2, &rgba)
        .expect("the panorama uploads")
}

/// The framing camera looks level, so the horizon runs across the middle of the
/// picture: the sky colour above, toward blue at the top, and the ground below.
#[test]
fn golden_sky_a_level_camera_sees_the_horizon_across_the_middle() {
    let Some(mut opened) = open() else {
        return;
    };
    let camera = SceneCamera::framing(canvas());
    let got = shot(&mut opened.compositor, &sky(gradient(), camera));
    let middle = rgb(&got, 80, 50);
    assert!(
        middle.iter().all(|&c| c > 200),
        "the horizon is white: {middle:?}"
    );
    let top = rgb(&got, 80, 0);
    assert!(top[2] > top[0] + 20, "bluer above: {top:?}");
    let bottom = rgb(&got, 80, 99);
    assert!(bottom[1] > bottom[0] + 100, "the ground below: {bottom:?}");
    // Nothing of the red background shows through.
    assert!(top[0] < 250 || top[1] > 0, "{top:?}");
}

/// Infinitely far away: moving the camera without turning it leaves every pixel as it
/// was, stars included.
#[test]
fn golden_sky_moving_the_camera_does_not_move_the_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let picture = quarters(&opened.compositor);
    let environment = Environment {
        image: Some(&picture),
        ..gradient()
    };
    let draw = |camera| SkyDraw {
        stars: 1.0,
        ..sky(environment, camera)
    };
    let here = shot(
        &mut opened.compositor,
        &draw(looking([0.0, 0.0, 0.0], [0.3, -0.2, -1.0])),
    );
    let there = shot(
        &mut opened.compositor,
        &draw(looking([5000.0, -800.0, 12000.0], [0.3, -0.2, -1.0])),
    );
    assert_eq!(here.rgba(), there.rgba());
}

/// Turning the camera turns the sky: a quarter turn right shows the next quarter of the
/// panorama, and the light's turn spins it.
#[test]
fn golden_sky_turning_the_camera_turns_the_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let picture = quarters(&opened.compositor);
    let environment = Environment {
        image: Some(&picture),
        ..gradient()
    };
    // Ahead (-z) is the panorama's centre, the seam between its second and third
    // quarters; a little right of it is the third, blue.
    let ahead = shot(
        &mut opened.compositor,
        &sky(environment, looking([0.0; 3], [0.2, 0.0, -1.0])),
    );
    assert_eq!(rgb(&ahead, 80, 50), [0, 0, 255]);
    // Looking right (+x) is a quarter of the way on: the fourth quarter, yellow.
    let right = shot(
        &mut opened.compositor,
        &sky(environment, looking([0.0; 3], [1.0, 0.0, 0.2])),
    );
    assert_eq!(rgb(&right, 80, 50), [255, 255, 0]);
    // The light's turn spins the sky about the vertical the other way: turned a
    // quarter, the camera looking right sees the first quarter, red.
    let turned = Environment {
        turn_deg: 90.0,
        ..environment
    };
    let spun = shot(
        &mut opened.compositor,
        &sky(turned, looking([0.0; 3], [1.0, 0.0, 0.2])),
    );
    assert_eq!(rgb(&spun, 80, 50), [255, 0, 0]);
}

/// The light's tilt and rotation orient the sky as they do any item: tilted a
/// quarter, the camera looking ahead sees the sky's zenith, the other way its ground,
/// and rolled a half turn, a camera looking a little up sees the ground.
#[test]
fn golden_sky_the_lights_tilt_and_roll_orient_the_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let ahead = |environment: Environment<'_>, aim: [f32; 3], compositor: &mut Compositor| {
        rgb(
            &shot(compositor, &sky(environment, looking([0.0; 3], aim))),
            80,
            50,
        )
    };
    let level = ahead(gradient(), [0.0, 0.0, -1.0], &mut opened.compositor);
    assert!(
        level.iter().all(|&c| c > 200),
        "at rest, ahead is the horizon: {level:?}"
    );
    let up = Environment {
        tilt_deg: 90.0,
        ..gradient()
    };
    let zenith = ahead(up, [0.0, 0.0, -1.0], &mut opened.compositor);
    assert!(
        zenith[2] > 200 && zenith[0] < 60 && zenith[1] < 60,
        "tilted a quarter, ahead is the sky: {zenith:?}"
    );
    let down = Environment {
        tilt_deg: -90.0,
        ..gradient()
    };
    let ground = ahead(down, [0.0, 0.0, -1.0], &mut opened.compositor);
    assert!(
        ground[1] > 200 && ground[0] < 60 && ground[2] < 60,
        "tilted the other way, ahead is the ground: {ground:?}"
    );
    let above = ahead(gradient(), [0.0, -0.5, -1.0], &mut opened.compositor);
    assert!(above[2] > above[1], "a little up is sky: {above:?}");
    let rolled = Environment {
        roll_deg: 180.0,
        ..gradient()
    };
    let below = ahead(rolled, [0.0, -0.5, -1.0], &mut opened.compositor);
    assert!(
        below[1] > below[2],
        "rolled a half turn, a little up is ground: {below:?}"
    );
}

/// Stars: none at 0; at 1, scattered points brighter than the black sky they are on,
/// most of the sky still black. A narrow view keeps a star to a few of this small
/// canvas's pixels, as it is at full size.
#[test]
fn golden_sky_stars_scatter_points_over_the_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let night = Environment {
        sky: BLACK,
        horizon: BLACK,
        ground: BLACK,
        ..gradient()
    };
    let camera = SceneCamera {
        fov_deg: Finite32::new(15.0).expect("finite"),
        ..SceneCamera::framing(canvas())
    };
    let dark = shot(&mut opened.compositor, &sky(night, camera));
    assert!(dark.rgba().chunks(4).all(|p| p[..3] == [0, 0, 0]));
    let starry = shot(
        &mut opened.compositor,
        &SkyDraw {
            stars: 1.0,
            ..sky(night, camera)
        },
    );
    let lit = starry
        .rgba()
        .chunks(4)
        .filter(|p| p[0].max(p[1]).max(p[2]) > 40)
        .count();
    let total = (WIDTH * HEIGHT) as usize;
    assert!(lit >= 5, "some stars show: {lit}");
    assert!(
        lit * 4 < total,
        "most of the sky stays dark: {lit} of {total}"
    );
}

/// The backdrop's opacity lets the scene's background show through it.
#[test]
fn golden_sky_its_opacity_fades_it_over_the_background() {
    let Some(mut opened) = open() else {
        return;
    };
    let night = Environment {
        sky: BLACK,
        horizon: BLACK,
        ground: BLACK,
        ..gradient()
    };
    let camera = SceneCamera::framing(canvas());
    let half = shot(
        &mut opened.compositor,
        &SkyDraw {
            opacity: 0.5,
            ..sky(night, camera)
        },
    );
    let got = rgb(&half, 80, 50);
    assert!(
        (100..=200).contains(&got[0]) && got[1] < 5,
        "half the red background: {got:?}"
    );
}

fn night() -> Environment<'static> {
    Environment {
        sky: BLACK,
        horizon: BLACK,
        ground: BLACK,
        ..gradient()
    }
}

/// Pixels brighter than a dim threshold in `shot`.
fn lit(shot: &Snapshot) -> usize {
    shot.rgba()
        .chunks(4)
        .filter(|p| p[0].max(p[1]).max(p[2]) > 30)
        .count()
}

/// A black sky with `nebula` and a `galaxy` band laid out by `seed`.
fn deep(nebula: f32, galaxy: f32, seed: u32) -> SkyDraw<'static> {
    SkyDraw {
        deep: super::DeepSky {
            nebula,
            nebula_colors: [Color::rgb(1.0, 0.2, 0.8), Color::rgb(0.2, 0.5, 1.0)],
            galaxy,
            seed,
        },
        ..sky(night(), SceneCamera::framing(canvas()))
    }
}

/// The sum of every pixel's colour channels.
fn total(shot: &Snapshot) -> u64 {
    shot.rgba()
        .chunks(4)
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum()
}

/// Nebulae and a galaxy band light a black sky where there were no stars; another seed
/// lays them out differently.
#[test]
fn golden_sky_nebulae_and_a_galaxy_band_light_the_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let clouds = shot(&mut opened.compositor, &deep(1.0, 0.0, 1));
    assert!(
        total(&clouds) > 50_000,
        "the nebulae glow: {}",
        total(&clouds)
    );
    let other = shot(&mut opened.compositor, &deep(1.0, 0.0, 2));
    assert_ne!(clouds.rgba(), other.rgba(), "another seed, another sky");
    // The band crosses the sky somewhere: look along a few directions for it.
    let band: u64 = [
        [0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
    ]
    .into_iter()
    .map(|aim| {
        total(&shot(
            &mut opened.compositor,
            &SkyDraw {
                camera: looking([0.0; 3], aim),
                ..deep(0.0, 1.0, 1)
            },
        ))
    })
    .sum();
    assert!(band > 20_000, "the galaxy band glows: {band}");
    let none = shot(&mut opened.compositor, &deep(0.0, 0.0, 1));
    assert_eq!(total(&none), 0);
}

/// Warp stretches each star into a streak, so more of the sky is lit, looking ahead or
/// to the side; and travel moves the stars.
#[test]
fn golden_sky_warp_streaks_the_stars_at_any_angle() {
    let Some(mut opened) = open() else {
        return;
    };
    let narrow = |aim| SceneCamera {
        fov_deg: Finite32::new(20.0).expect("finite"),
        ..looking([0.0; 3], aim)
    };
    for aim in [[0.3, 0.2, -1.0], [1.0, 0.1, 0.0]] {
        let still = shot(
            &mut opened.compositor,
            &SkyDraw {
                stars: 1.0,
                ..sky(night(), narrow(aim))
            },
        );
        let warp = shot(
            &mut opened.compositor,
            &SkyDraw {
                stars: 1.0,
                warp: 0.5,
                ..sky(night(), narrow(aim))
            },
        );
        assert!(
            lit(&warp) > lit(&still) * 2,
            "looking {aim:?}: {} lit at warp, {} still",
            lit(&warp),
            lit(&still)
        );
        let moved = shot(
            &mut opened.compositor,
            &SkyDraw {
                stars: 1.0,
                travel: 0.05,
                ..sky(night(), narrow(aim))
            },
        );
        assert_ne!(still.rgba(), moved.rgba(), "travel moves the stars");
    }
}

/// At warp the nebulae fade out, the background radiation glows blue ahead, and the
/// stars' light is Doppler shifted: ahead they are bluer and brighter, behind redder and
/// dimmer.
#[test]
fn golden_sky_warp_fades_the_nebulae_and_shifts_the_stars_light() {
    let Some(mut opened) = open() else {
        return;
    };
    // Looking back, where the background radiation doesn't reach.
    let gas = |warp, aim| SkyDraw {
        warp,
        camera: looking([0.0; 3], aim),
        ..deep(1.0, 0.0, 1)
    };
    let back = [0.0, 0.0, 1.0];
    let still = total(&shot(&mut opened.compositor, &gas(0.0, back)));
    let fast = total(&shot(&mut opened.compositor, &gas(0.9, back)));
    assert!(still > 20_000, "the nebulae glow when still: {still}");
    assert!(fast * 20 < still, "they fade at warp: {fast} of {still}");
    // Ahead, the background radiation glows blue.
    let ahead = shot(&mut opened.compositor, &gas(0.9, [0.0, 0.0, -1.0]));
    let [r, _, b] = rgb(&ahead, WIDTH / 2, HEIGHT / 2);
    assert!(b > 40 && b > r * 2, "a blue glow ahead: {:?}", [r, b]);

    let warp = |aim| SkyDraw {
        stars: 1.0,
        warp: 0.8,
        ..sky(night(), looking([0.0; 3], aim))
    };
    let channels = |snapshot: &Snapshot| {
        snapshot.rgba().chunks(4).fold([0u64; 3], |mut sum, p| {
            for (s, v) in sum.iter_mut().zip(p) {
                *s += u64::from(*v);
            }
            sum
        })
    };
    let ahead = channels(&shot(&mut opened.compositor, &warp([0.0, 0.0, -1.0])));
    let behind = channels(&shot(&mut opened.compositor, &warp([0.0, 0.0, 1.0])));
    let sum = |c: [u64; 3]| c.iter().sum::<u64>();
    assert!(
        sum(ahead) > sum(behind) * 3,
        "brighter ahead: {ahead:?} vs {behind:?}"
    );
    assert!(ahead[2] > ahead[0], "bluer ahead: {ahead:?}");
    assert!(behind[0] > behind[2], "redder behind: {behind:?}");
}

/// Coming out of warp the nebulae return early, squeezed toward straight ahead, where
/// going in they are already gone at the same warp.
#[test]
fn golden_sky_dropping_out_of_warp_zooms_the_nebulae_back() {
    let Some(mut opened) = open() else {
        return;
    };
    let at = |dropping| SkyDraw {
        warp: 0.3,
        dropping,
        camera: looking([0.0; 3], [0.0, 0.0, 1.0]),
        ..deep(1.0, 0.0, 1)
    };
    let rising = total(&shot(&mut opened.compositor, &at(0.0)));
    let dropping = total(&shot(&mut opened.compositor, &at(1.0)));
    assert!(
        dropping > rising * 5 + 5_000,
        "the nebulae rush back: {dropping} dropping, {rising} rising"
    );
}

/// Draws `draw` into `layer` and reads the layer back over a red background.
fn shot_into(compositor: &mut Compositor, draw: &SkyDraw<'_>, layer: &Image) -> Snapshot {
    compositor.draw_sky(draw, layer).expect("the sky draws");
    let items = [crate::tests::item(
        layer,
        Placement::Legacy(LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let scene = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::rgb(1.0, 0.0, 0.0),
        items: &items,
    };
    compositor
        .render(&scene, true)
        .expect("the scene renders")
        .pixels()
        .expect("readback was requested")
        .clone()
}

/// The same sky asked for again, into the layer that holds it, is not drawn again, and
/// the layer shows what it showed. Moving the camera without turning it asks for the
/// same sky; turning it, or changing a setting, draws.
#[test]
fn a_layer_that_holds_the_sky_is_not_drawn_again() {
    let Some(opened) = open() else { return };
    let mut compositor = opened.compositor;
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let level = [0.0, 0.0, -1.0];
    let draw = deep(0.8, 0.6, 7);
    let draw = SkyDraw {
        camera: looking([80.0, 50.0, 400.0], level),
        ..draw
    };
    let first = shot_into(&mut compositor, &draw, &layer);
    assert_eq!(compositor.sky_draws(), 1);
    let again = shot_into(&mut compositor, &draw, &layer);
    assert_eq!(compositor.sky_draws(), 1, "the same sky draws once");
    assert_eq!(first.rgba(), again.rgba());

    let moved = SkyDraw {
        camera: looking([300.0, -120.0, 900.0], level),
        ..draw
    };
    let elsewhere = shot_into(&mut compositor, &moved, &layer);
    assert_eq!(compositor.sky_draws(), 1, "the sky is infinitely far away");
    assert_eq!(first.rgba(), elsewhere.rgba());

    let turned = SkyDraw {
        camera: looking([80.0, 50.0, 400.0], [0.6, 0.0, -0.8]),
        ..draw
    };
    let other = shot_into(&mut compositor, &turned, &layer);
    assert_eq!(
        compositor.sky_draws(),
        2,
        "a turned camera sees another sky"
    );
    assert_ne!(first.rgba(), other.rgba());

    let dimmer = SkyDraw {
        opacity: 0.5,
        ..turned
    };
    shot_into(&mut compositor, &dimmer, &layer);
    assert_eq!(compositor.sky_draws(), 3, "a changed setting draws");

    // Back to the first sky: the layer holds another now.
    let back = shot_into(&mut compositor, &draw, &layer);
    assert_eq!(compositor.sky_draws(), 4);
    assert_eq!(first.rgba(), back.rgba());
}

/// A layer something else drew into since no longer holds its sky, and neither does
/// another layer: each is drawn.
#[test]
fn a_layer_written_since_gets_its_sky_again() {
    let Some(opened) = open() else { return };
    let mut compositor = opened.compositor;
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let draw = deep(0.8, 0.6, 7);
    let first = shot_into(&mut compositor, &draw, &layer);
    let empty = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::rgb(0.0, 1.0, 0.0),
        items: &[],
    };
    compositor
        .render_into(&empty, &layer)
        .expect("the layer is drawn over");
    let again = shot_into(&mut compositor, &draw, &layer);
    assert_eq!(compositor.sky_draws(), 2, "the layer had been drawn over");
    assert_eq!(first.rgba(), again.rgba());

    let second = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let there = shot_into(&mut compositor, &draw, &second);
    assert_eq!(compositor.sky_draws(), 3, "another layer holds nothing yet");
    assert_eq!(first.rgba(), there.rgba());
    // Each layer holds its own.
    shot_into(&mut compositor, &draw, &layer);
    shot_into(&mut compositor, &draw, &second);
    assert_eq!(compositor.sky_draws(), 3);
}

/// A sky with a picture is drawn again when the picture's texels change, and not while
/// they stay.
#[test]
fn a_sky_is_drawn_again_when_its_picture_changes() {
    let Some(opened) = open() else { return };
    let mut compositor = opened.compositor;
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let picture = quarters(&compositor);
    let environment = Environment {
        image: Some(&picture),
        ..gradient()
    };
    let draw = sky(environment, looking([80.0, 50.0, 400.0], [0.0, 0.0, -1.0]));
    let first = shot_into(&mut compositor, &draw, &layer);
    shot_into(&mut compositor, &draw, &layer);
    assert_eq!(compositor.sky_draws(), 1);
    let white = vec![255u8; 16 * 2 * 4];
    compositor
        .rewrite_rgba8(&picture, &white)
        .expect("the picture is rewritten");
    let after = shot_into(&mut compositor, &draw, &layer);
    assert_eq!(compositor.sky_draws(), 2, "the picture changed");
    assert_ne!(first.rgba(), after.rgba());
    // Without the picture it is another sky.
    let plain = sky(gradient(), looking([80.0, 50.0, 400.0], [0.0, 0.0, -1.0]));
    shot_into(&mut compositor, &plain, &layer);
    assert_eq!(compositor.sky_draws(), 3);
}

/// The nebulae and the band are baked once per seed: turning the camera,
/// warping, and changing their colours or amounts read the same bake, another seed
/// makes its own, and a sky without them makes none.
#[test]
fn golden_sky_the_deep_sky_is_baked_once_per_seed() {
    let Some(mut opened) = open() else {
        return;
    };
    let plain = shot(
        &mut opened.compositor,
        &SkyDraw {
            stars: 1.0,
            ..sky(night(), SceneCamera::framing(canvas()))
        },
    );
    assert_eq!(opened.compositor.sky_bakes(), 0, "{}", total(&plain));
    let first = shot(&mut opened.compositor, &deep(1.0, 1.0, 1));
    assert_eq!(opened.compositor.sky_bakes(), 1);
    let turned = shot(
        &mut opened.compositor,
        &SkyDraw {
            camera: looking([0.0; 3], [1.0, -0.4, 0.3]),
            ..deep(1.0, 1.0, 1)
        },
    );
    assert_ne!(first.rgba(), turned.rgba(), "the sky turned");
    let recoloured = shot(
        &mut opened.compositor,
        &SkyDraw {
            deep: super::DeepSky {
                nebula: 0.5,
                nebula_colors: [Color::rgb(0.1, 1.0, 0.3), Color::rgb(1.0, 0.6, 0.1)],
                galaxy: 0.2,
                seed: 1,
            },
            ..deep(1.0, 1.0, 1)
        },
    );
    assert_ne!(first.rgba(), recoloured.rgba(), "other colours");
    shot(
        &mut opened.compositor,
        &SkyDraw {
            warp: 0.1,
            ..deep(1.0, 1.0, 1)
        },
    );
    assert_eq!(opened.compositor.sky_bakes(), 1, "one seed, one bake");
    shot(&mut opened.compositor, &deep(1.0, 1.0, 2));
    assert_eq!(opened.compositor.sky_bakes(), 2, "another seed");
    // Both are kept, so going back to the first bakes nothing, and draws what it drew.
    let again = shot(&mut opened.compositor, &deep(1.0, 1.0, 1));
    assert_eq!(opened.compositor.sky_bakes(), 2);
    assert_eq!(first.rgba(), again.rgba());
}

/// The nebulae's colours and amount scale what the bake holds: each colour lights its
/// own channels, and half the amount is half the light.
#[test]
fn golden_sky_the_nebulae_take_their_colours_and_amount_from_the_settings() {
    let Some(mut opened) = open() else {
        return;
    };
    let channels = |snapshot: &Snapshot| {
        snapshot.rgba().chunks(4).fold([0u64; 3], |mut sum, p| {
            for (s, v) in sum.iter_mut().zip(p) {
                *s += u64::from(*v);
            }
            sum
        })
    };
    let coloured = |nebula, colours: [Color; 2]| SkyDraw {
        deep: super::DeepSky {
            nebula,
            nebula_colors: colours,
            galaxy: 0.0,
            seed: 1,
        },
        ..deep(1.0, 0.0, 1)
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let [r, _, b] = channels(&shot(&mut opened.compositor, &coloured(1.0, [red, red])));
    assert!(r > 20_000 && r > b * 3, "red nebulae: {r} red, {b} blue");
    let [r, _, b] = channels(&shot(&mut opened.compositor, &coloured(1.0, [blue, blue])));
    assert!(b > 20_000 && b > r * 3, "blue nebulae: {r} red, {b} blue");
    // Both colours show where a sky has both.
    let [r, _, b] = channels(&shot(&mut opened.compositor, &coloured(1.0, [red, blue])));
    assert!(r > 5_000 && b > 5_000, "both colours: {r} red, {b} blue");
    let full = total(&shot(&mut opened.compositor, &coloured(1.0, [red, blue])));
    let faint = total(&shot(&mut opened.compositor, &coloured(0.25, [red, blue])));
    assert!(faint * 2 < full, "a quarter is fainter: {faint} of {full}");
    assert_eq!(opened.compositor.sky_bakes(), 1);
}

/// A bake's six faces meet without a seam: seen close up, across an edge or a corner
/// of the cube, the nebulae run on as smoothly as they do inside a face.
#[test]
fn golden_sky_a_bakes_faces_meet_without_a_seam() {
    let Some(mut opened) = open() else {
        return;
    };
    // The largest step between two pixels side by side or one above the other.
    let step = |snapshot: &Snapshot| {
        let at = |x: u32, y: u32| rgb(snapshot, x, y);
        let apart = |a: [u8; 3], b: [u8; 3]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap_or(0)
        };
        let mut most = 0;
        for y in 0..HEIGHT - 1 {
            for x in 0..WIDTH - 1 {
                most = most
                    .max(apart(at(x, y), at(x + 1, y)))
                    .max(apart(at(x, y), at(x, y + 1)));
            }
        }
        most
    };
    let close = |aim| SkyDraw {
        camera: SceneCamera {
            fov_deg: Finite32::new(3.0).expect("finite"),
            ..looking([0.0; 3], aim)
        },
        ..deep(1.0, 1.0, 5)
    };
    let mut lit = 0;
    for aim in [
        // Inside a face, for what smooth is.
        [0.3, 0.2, -1.0],
        // Each edge between two faces, and the corners.
        [1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [-1.0, -1.0, 0.0],
        [1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [-1.0, 0.0, 1.0],
        [-1.0, 0.0, -1.0],
        [0.0, 1.0, 1.0],
        [0.0, 1.0, -1.0],
        [0.0, -1.0, 1.0],
        [0.0, -1.0, -1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, -1.0],
        [1.0, -1.0, -1.0],
        [-1.0, -1.0, 1.0],
    ] {
        let got = shot(&mut opened.compositor, &close(aim));
        lit += total(&got);
        // Inside a face the steps are under 10 of 255; a face laid the wrong way round
        // steps by 20 or more at its edges.
        assert!(
            step(&got) <= 12,
            "looking {aim:?}: a step of {}",
            step(&got)
        );
    }
    assert!(lit > 1_000_000, "the edges show nebulae: {lit}");
}

/// Bakes are kept for the four seeds drawn last, and let go once no sky has read them
/// for 900 draws, whether or not the skies drawn since had nebulae.
#[test]
fn golden_sky_bakes_are_kept_for_the_seeds_in_use() {
    let Some(mut opened) = open() else {
        return;
    };
    let layer = opened.compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let draw = |compositor: &mut Compositor, sky: &SkyDraw<'_>| {
        compositor.draw_sky(sky, &layer).expect("the sky draws");
    };
    for seed in 1..=5 {
        draw(&mut opened.compositor, &deep(1.0, 1.0, seed));
    }
    assert_eq!(opened.compositor.sky_bakes(), 5);
    assert_eq!(
        opened.compositor.sky_bakes_kept(),
        4,
        "the first was let go"
    );
    // The four drawn last are kept, so they bake nothing; the first bakes again.
    for seed in [5, 4, 3, 2] {
        draw(&mut opened.compositor, &deep(1.0, 1.0, seed));
    }
    assert_eq!(opened.compositor.sky_bakes(), 5);
    draw(&mut opened.compositor, &deep(1.0, 1.0, 1));
    assert_eq!(opened.compositor.sky_bakes(), 6);
    // A sky with no nebulae and no band reads no bake: after 900 draws of it the kept
    // ones are gone, though it never asked for one. Each travels on, so each is drawn:
    // a layer that already holds its sky draws nothing and counts for nothing.
    for step in 0..900 {
        let plain = SkyDraw {
            travel: f64::from(step),
            ..sky(night(), SceneCamera::framing(canvas()))
        };
        draw(&mut opened.compositor, &plain);
    }
    assert_eq!(opened.compositor.sky_bakes_kept(), 0);
    assert_eq!(opened.compositor.sky_bakes(), 6);
}

/// A picture pinned in the sky covers the sky where it is, keeps to its place
/// in the sky as the camera turns, fades with its opacity and as the warp builds unless
/// drawn without the deep sky's fade, and is gone behind the camera.
#[test]
fn golden_sky_a_pinned_picture_covers_the_sky_where_it_is() {
    let Some(opened) = open() else { return };
    let mut compositor = opened.compositor;
    // A 4 by 2 picture, red, so it is twice as wide as tall.
    let red = compositor
        .upload_rgba8(4, 2, &[255, 0, 0, 255].repeat(8))
        .expect("the picture uploads");
    let ahead = looking([0.0; 3], [0.0, 0.0, -1.0]);
    let with = |camera, direction, opacity, warp| SkyDraw {
        warp,
        pictures: [
            Some(super::SkyPicture {
                image: &red,
                direction,
                width_deg: 30.0,
                opacity,
                with_deep: true,
            }),
            None,
            None,
            None,
        ],
        ..sky(night(), camera)
    };
    let got = shot(&mut compositor, &with(ahead, [0.0, 0.0, -1.0], 1.0, 0.0));
    let centre = rgb(&got, 80, 50);
    assert!(
        centre[0] > 200 && centre[1] < 20,
        "the picture ahead: {centre:?}"
    );
    // Twice as wide as tall: a pixel beside the centre still shows it, one as far above
    // doesn't.
    let framing = SceneCamera::framing(canvas());
    let px_per_rad = framing.view(canvas()).expect("a view").focal_px();
    let half_wide = (15.0_f32.to_radians().tan() * px_per_rad) as u32;
    let beside = rgb(&got, 80 + half_wide * 3 / 4, 50);
    let above = rgb(&got, 80, 50 - half_wide * 3 / 4);
    assert!(beside[0] > 200, "beside the centre: {beside:?}");
    assert!(above[0] < 60, "above, past its top: {above:?}");
    // Turned to look away to the right, it is gone; pinned there, it is ahead again.
    let right = looking([0.0; 3], [1.0, 0.0, 0.0]);
    let away = rgb(
        &shot(&mut compositor, &with(right, [0.0, 0.0, -1.0], 1.0, 0.0)),
        80,
        50,
    );
    assert!(away[0] < 60, "not where the camera looks: {away:?}");
    let there = rgb(
        &shot(&mut compositor, &with(right, [1.0, 0.0, 0.0], 1.0, 0.0)),
        80,
        50,
    );
    assert!(there[0] > 200, "pinned where it looks: {there:?}");
    // Half opaque, about half as bright; at warp, gone.
    let half = rgb(
        &shot(&mut compositor, &with(ahead, [0.0, 0.0, -1.0], 0.5, 0.0)),
        80,
        50,
    );
    assert!(half[0] > 60 && half[0] < 220, "half opaque: {half:?}");
    let warped = rgb(
        &shot(&mut compositor, &with(ahead, [0.0, 0.0, -1.0], 1.0, 0.6)),
        80,
        50,
    );
    assert!(warped[0] < 60, "gone at warp: {warped:?}");
    // Drawn without the deep sky's fade, it shows at warp at its opacity alone.
    let own = SkyDraw {
        pictures: [
            Some(super::SkyPicture {
                with_deep: false,
                ..with(ahead, [0.0, 0.0, -1.0], 1.0, 0.6).pictures[0].expect("a picture")
            }),
            None,
            None,
            None,
        ],
        ..with(ahead, [0.0, 0.0, -1.0], 1.0, 0.6)
    };
    let own = rgb(&shot(&mut compositor, &own), 80, 50);
    assert!(
        own[0] > 200,
        "without the deep sky's fade, at warp: {own:?}"
    );
    // Behind the camera, nothing.
    let behind = rgb(
        &shot(&mut compositor, &with(ahead, [0.0, 0.0, 1.0], 1.0, 0.0)),
        80,
        50,
    );
    assert!(behind[0] < 60, "behind: {behind:?}");
    // More than one: each where it is pinned, a later one over an earlier where they
    // meet, in any slot.
    let green = compositor
        .upload_rgba8(2, 2, &[0, 255, 0, 255].repeat(4))
        .expect("the picture uploads");
    let small = |image, direction, width_deg| {
        Some(super::SkyPicture {
            image,
            direction,
            width_deg,
            opacity: 1.0,
            with_deep: true,
        })
    };
    let both = SkyDraw {
        pictures: [
            small(&red, [0.0, 0.0, -1.0], 30.0),
            None,
            None,
            small(&green, [0.0, 0.0, -1.0], 4.0),
        ],
        ..sky(night(), ahead)
    };
    let got = shot(&mut compositor, &both);
    let centre = rgb(&got, 80, 50);
    assert!(
        centre[1] > 200 && centre[0] < 20,
        "the later one over: {centre:?}"
    );
    let beside = rgb(&got, 80 + half_wide * 3 / 4, 50);
    assert!(beside[0] > 200, "the earlier one around it: {beside:?}");
    let elsewhere = SkyDraw {
        pictures: [
            small(&red, [0.0, 0.0, -1.0], 30.0),
            small(&green, [1.0, 0.0, 0.0], 30.0),
            None,
            None,
        ],
        ..sky(night(), right)
    };
    let there = rgb(&shot(&mut compositor, &elsewhere), 80, 50);
    assert!(
        there[1] > 200 && there[0] < 20,
        "the second where it is pinned: {there:?}"
    );
}

/// At a slow warp the stars stream past a fraction of a pixel a frame, and none pops in:
/// a star's glow is drawn past its cell's edges, so it never jumps on as a pixel's
/// centre comes inside its cell, and a star that comes and goes with its cell's share
/// of the sky fades in and out. No pixel is much brighter than any pixel around it was
/// the frame before.
#[test]
fn golden_sky_a_slow_warp_fades_its_stars_in_and_out() {
    let Some(mut opened) = open() else {
        return;
    };
    let camera = SceneCamera {
        fov_deg: Finite32::new(40.0).expect("finite"),
        ..looking([0.0; 3], [0.7, 0.2, -0.7])
    };
    let frame = |compositor: &mut Compositor, travel: f64| {
        shot(
            compositor,
            &SkyDraw {
                stars: 1.0,
                warp: 0.08,
                travel,
                ..sky(night(), camera)
            },
        )
    };
    // How much brighter a pixel is than any pixel two or fewer away was the frame
    // before: a star that moves lights a pixel next to one it lit, one that pops in
    // lights a dark patch.
    let born = |before: &Snapshot, now: &Snapshot| {
        let light = |shot: &Snapshot, x: u32, y: u32| {
            let [r, g, b] = rgb(shot, x, y);
            r.max(g).max(b)
        };
        let mut most = 0_u8;
        for y in 2..HEIGHT - 2 {
            for x in 2..WIDTH - 2 {
                let mut around = 0_u8;
                for dy in 0..5 {
                    for dx in 0..5 {
                        around = around.max(light(before, x + dx - 2, y + dy - 2));
                    }
                }
                most = most.max(light(now, x, y).saturating_sub(around));
            }
        }
        most
    };
    let mut before = frame(&mut opened.compositor, 0.0);
    let mut most = 0_u8;
    // Steps of about a frame's travel at this warp, for two seconds.
    for step in 1..=200_u32 {
        let now = frame(&mut opened.compositor, f64::from(step) * 0.0004);
        most = most.max(born(&before, &now));
        before = now;
    }
    assert!(
        most < 40,
        "a star popped in: a pixel {most} brighter than any around it was"
    );
}

/// A compact compositor's bake is packed (`Rg11b10Ufloat`, half the memory) where the
/// device can draw into it, and draws the same sky as a full bake to within a few sRGB
/// steps a channel, looking along the band and into the nebulae. Turning compact off
/// bakes the seed again, full.
#[test]
fn golden_sky_a_packed_bake_draws_the_same_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let views = [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]].map(|aim| SkyDraw {
        camera: looking([0.0; 3], aim),
        ..deep(1.0, 1.0, 3)
    });
    let full: Vec<Snapshot> = views
        .iter()
        .map(|view| shot(&mut opened.compositor, view))
        .collect();
    assert_eq!(opened.compositor.sky_bakes(), 1);
    opened.compositor.set_compact_textures(true);
    let packs = opened
        .compositor
        .device_features()
        .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE);
    for (view, want) in views.iter().zip(&full) {
        let got = shot(&mut opened.compositor, view);
        let worst = got
            .rgba()
            .iter()
            .zip(want.rgba())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(worst <= 3, "packed differs by {worst} sRGB steps");
        assert!(total(&got) > 20_000, "the deep sky still glows");
    }
    assert_eq!(
        opened.compositor.sky_bakes(),
        if packs { 2 } else { 1 },
        "packed once, where the device can"
    );
    assert_eq!(opened.compositor.sky_bakes_kept(), 1, "the full bake goes");
    opened.compositor.set_compact_textures(false);
    let again = shot(&mut opened.compositor, &views[0]);
    assert_eq!(again.rgba(), full[0].rgba());
}

/// What a packed bake saves, measured from the device's allocator where it reports one:
/// the nebulae of one seed, baked full and then packed, each kept while the other is
/// made. The packed one takes half.
#[test]
fn a_packed_bake_takes_half_the_memory() {
    let Some(mut opened) = open() else {
        return;
    };
    if !opened
        .compositor
        .device_features()
        .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
    {
        return;
    }
    let nebula =
        |compositor: &Compositor| crate::tests::allocated(compositor, "jstream-render-sky-nebula");
    shot(&mut opened.compositor, &deep(1.0, 1.0, 5));
    let Some(full) = nebula(&opened.compositor) else {
        return;
    };
    opened.compositor.set_compact_textures(true);
    // Another seed, so the full bake is still kept while the packed one is made.
    shot(&mut opened.compositor, &deep(1.0, 1.0, 6));
    let both = nebula(&opened.compositor).expect("reported before");
    let packed = both - full;
    let mib = |bytes: u64| bytes as f64 / f64::from(1 << 20);
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!(
            "nebula bake: full {:.1} MiB, packed {:.1} MiB\n",
            mib(full),
            mib(packed)
        ),
    );
    assert!(packed * 100 <= full * 55, "{packed} of {full}");
}

/// A fully opaque sky drawn into a packed layer, where the device can draw
/// one, looks as it does in a plain layer, within the packed format's precision, at half
/// the memory; one under full opacity is refused there, since the layer holds no alpha.
#[test]
fn an_opaque_sky_draws_packed_as_it_does_plain() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = looking([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
    let mut draw = sky(gradient(), camera);
    draw.stars = 0.6;
    let place = |compositor: &mut Compositor, layer: &Image| {
        let items = [crate::tests::item(
            layer,
            Placement::Legacy(LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        let scene = Scene {
            canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
            background: Color::rgb(1.0, 0.0, 0.0),
            items: &items,
        };
        compositor
            .render(&scene, true)
            .expect("the scene renders")
            .pixels()
            .expect("readback was requested")
            .clone()
    };
    let plain = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor.draw_sky(&draw, &plain).expect("the sky draws");
    let packed = compositor.packed_layer(WIDTH, HEIGHT).expect("a layer");
    if packed.texture().format() != crate::image::PACKED_LAYER_FORMAT {
        return;
    }
    assert_eq!(
        crate::image::texture_bytes(packed.texture()) * 2,
        crate::image::texture_bytes(plain.texture()),
        "half the memory"
    );
    compositor.draw_sky(&draw, &packed).expect("the sky draws");
    let (plain, packed_shot) = (place(compositor, &plain), place(compositor, &packed));
    let mut worst = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (a, b) = (rgb(&plain, x, y), rgb(&packed_shot, x, y));
            for c in 0..3 {
                worst = worst.max(a[c].abs_diff(b[c]));
            }
        }
    }
    assert!(worst <= 3, "within {worst} levels of the plain layer");
    draw.opacity = 0.5;
    assert!(
        compositor.draw_sky(&draw, &packed).is_err(),
        "a faded sky is refused"
    );
}
