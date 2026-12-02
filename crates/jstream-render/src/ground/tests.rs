//! Ground goldens (ADR-0308): the ground drawn into a layer through a camera, placed over
//! a red background and read back.

use jstream_media::FrameSize;
use jstream_protocol::{Canvas, Finite32, FitMode, ItemGeometry, SceneCamera, Size, Vec2, Vec3};

use super::{GroundDraw, GroundSurface};
use crate::model::{Environment, LightKind, SceneLight, ShadowMap};
use crate::tests::open;
use crate::{Color, Compositor, Crop, Item, LegacyTransform, Placement, Scene, Snapshot};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 100;

const SURFACES: [GroundSurface; 7] = [
    GroundSurface::Grass,
    GroundSurface::Sand,
    GroundSurface::Water,
    GroundSurface::Rock,
    GroundSurface::Snow,
    GroundSurface::Studio,
    GroundSurface::Grid,
];

fn canvas() -> Canvas {
    Canvas {
        width: WIDTH,
        height: HEIGHT,
    }
}

fn finite(value: f32) -> Finite32 {
    Finite32::new(value).expect("finite")
}

fn sky() -> Environment<'static> {
    Environment {
        sky: Color::rgb(0.3, 0.5, 0.9),
        horizon: Color::rgb(0.9, 0.9, 0.95),
        ground: Color::rgb(0.2, 0.2, 0.2),
        intensity: 1.0,
        turn_deg: 0.0,
        tilt_deg: 0.0,
        roll_deg: 0.0,
        image: None,
    }
}

/// A ground of `surface` at the bottom edge of the canvas, seen level by the framing
/// camera, lit by the sky alone.
fn ground(surface: GroundSurface) -> GroundDraw<'static> {
    GroundDraw {
        surface,
        height_px: HEIGHT as f32,
        scale_px: 40.0,
        fade_px: 20_000.0,
        tint: Color::WHITE,
        opacity: 1.0,
        time_s: 0.0,
        hazes: false,
        camera: SceneCamera::framing(canvas()),
        lights: &[],
        shadows: &[],
        environment: Some(sky()),
        mirror: None,
    }
}

/// Draws `draw` into a layer, places it over a red background and reads the scene back.
fn shot(compositor: &mut Compositor, draw: &GroundDraw<'_>) -> Snapshot {
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_ground(draw, &layer)
        .expect("the ground draws");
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

const RED: [u8; 3] = [255, 0, 0];

fn luma(p: [u8; 3]) -> u32 {
    p.iter().map(|&c| u32::from(c)).sum()
}

/// A level camera sees the ground below the horizon and nothing of it above: every
/// surface covers the bottom of the picture and leaves the top to the background.
#[test]
fn golden_ground_covers_below_the_horizon_only() {
    let Some(mut opened) = open() else {
        return;
    };
    let mut bottoms = [[0u8; 3]; SURFACES.len()];
    // A grey sky, so each surface shows its own colour.
    let grey = Environment {
        sky: Color::rgb(0.8, 0.8, 0.8),
        horizon: Color::rgb(0.8, 0.8, 0.8),
        ..sky()
    };
    for surface in SURFACES {
        let draw = GroundDraw {
            environment: Some(grey),
            ..ground(surface)
        };
        let got = shot(&mut opened.compositor, &draw);
        for x in [0, 80, 159] {
            assert_eq!(rgb(&got, x, 10), RED, "{surface:?}: nothing above at {x}");
        }
        let bottom = rgb(&got, 80, 97);
        assert_ne!(bottom, RED, "{surface:?}: the ground covers the bottom");
        assert!(luma(bottom) > 0, "{surface:?}: and is lit: {bottom:?}");
        bottoms[SURFACES.iter().position(|s| *s == surface).expect("listed")] = bottom;
    }
    // Each surface looks like itself.
    let [grass, sand, water, _, snow, studio, _] = bottoms;
    assert!(
        grass[1] > grass[0] && grass[1] > grass[2],
        "grass is green: {grass:?}"
    );
    assert!(sand[0] > sand[2] + 20, "sand is warm: {sand:?}");
    assert!(snow.iter().all(|&c| c > 150), "snow is bright: {snow:?}");
    assert!(
        luma(studio) < luma(snow),
        "the studio floor is darker: {studio:?}"
    );
    assert!(
        luma(water) < luma(snow),
        "water is darker than snow: {water:?}"
    );
}

/// A camera below the ground sees none of it, and an opacity of 0 draws nothing.
#[test]
fn golden_ground_hides_from_below_and_at_no_opacity() {
    let Some(mut opened) = open() else {
        return;
    };
    let below = GroundDraw {
        height_px: 10.0,
        ..ground(GroundSurface::Grass)
    };
    let faded = GroundDraw {
        opacity: 0.0,
        ..ground(GroundSurface::Grass)
    };
    for draw in [below, faded] {
        let got = shot(&mut opened.compositor, &draw);
        for (x, y) in [(80, 10), (80, 60), (5, 99), (155, 99)] {
            assert_eq!(rgb(&got, x, y), RED, "nothing at ({x}, {y})");
        }
    }
}

/// Far away the ground fades out: a short fade leaves the background showing just under
/// the horizon, while the near ground stays opaque.
#[test]
fn golden_ground_fades_out_far_away() {
    let Some(mut opened) = open() else {
        return;
    };
    let near = GroundDraw {
        fade_px: 400.0,
        ..ground(GroundSurface::Studio)
    };
    let got = shot(&mut opened.compositor, &near);
    // Just under the horizon is thousands of pixels away.
    let far = rgb(&got, 80, 52);
    assert_eq!(far, RED, "faded out far away: {far:?}");
    let close = rgb(&got, 80, 98);
    assert!(close[0] < 200, "opaque near the camera: {close:?}");
}

/// Hazing into the sky: the far ground takes the sky's horizon colour.
#[test]
fn golden_ground_hazes_into_the_horizon() {
    let Some(mut opened) = open() else {
        return;
    };
    let plain = shot(&mut opened.compositor, &ground(GroundSurface::Grass));
    let hazed = shot(
        &mut opened.compositor,
        &GroundDraw {
            hazes: true,
            fade_px: 3000.0,
            ..ground(GroundSurface::Grass)
        },
    );
    let (p, h) = (rgb(&plain, 80, 54), rgb(&hazed, 80, 54));
    assert!(
        h[2] > p[2] + 30,
        "the far grass takes the pale horizon: {h:?} against {p:?}"
    );
}

/// Water moves with time; the other surfaces hold still.
#[test]
fn golden_ground_water_moves_with_time() {
    let Some(mut opened) = open() else {
        return;
    };
    let at = |surface, time_s| GroundDraw {
        time_s,
        ..ground(surface)
    };
    let water = [0.0, 0.7].map(|t| shot(&mut opened.compositor, &at(GroundSurface::Water, t)));
    assert_ne!(water[0].rgba(), water[1].rgba(), "the waves roll");
    let rock = [0.0, 0.7].map(|t| shot(&mut opened.compositor, &at(GroundSurface::Rock, t)));
    assert_eq!(rock[0].rgba(), rock[1].rgba(), "rock holds still");
}

/// A light shining down onto the ground lights it, and its shadow map shadows it: a
/// card standing on the ground, between it and a light behind the camera, casts a
/// shadow onto the ground behind it.
#[test]
fn golden_ground_is_lit_and_shadowed_by_scene_lights() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    // Down and away from the camera at 45 degrees.
    let aim = [0.0f64, 1.0, -1.0].map(|c| c / 2f64.sqrt());
    let lights = [SceneLight {
        kind: LightKind::Directional,
        position: [0.0; 3],
        aim,
        color: Color::rgb(1.0, 1.0, 1.0),
        intensity: 3.0,
        range_px: 0.0,
        cone_deg: 45.0,
        softness: 0.0,
    }];
    let dark = GroundDraw {
        environment: Some(Environment {
            intensity: 0.1,
            ..sky()
        }),
        ..ground(GroundSurface::Studio)
    };
    let unlit = shot(compositor, &dark);
    let lit = shot(
        compositor,
        &GroundDraw {
            lights: &lights,
            ..dark
        },
    );
    assert!(
        luma(rgb(&lit, 80, 84)) > luma(rgb(&unlit, 80, 84)) + 20,
        "the light lights the ground: {:?} against {:?}",
        rgb(&lit, 80, 84),
        rgb(&unlit, 80, 84)
    );
    // A card standing on the canvas plane, x 40 to 120, y 0 to 80, as the light sees it.
    let centre = [80.0f32, 50.0, -50.0];
    let from = [0, 1, 2].map(|i| centre[i] - aim[i] as f32 * 600.0);
    let light_camera = SceneCamera {
        position: Vec3::new(from[0], from[1], from[2]).expect("finite"),
        target: Vec3::new(centre[0], centre[1], centre[2]).expect("finite"),
        fov_deg: finite(40.0),
        roll_deg: Finite32::ZERO,
        depth_sort: false,
        focus_px: None,
        blur_px: Finite32::ZERO,
        autofocus: false,
        fixed_aperture: false,
    };
    let card = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let map = compositor.depth_layer(256, 256).expect("a map");
    let mut card_at = ItemGeometry::try_new(
        Vec2::new(80.0, 40.0).expect("finite"),
        Size::try_new(80.0, 80.0).expect("positive"),
    )
    .expect("a box");
    card_at.fit_mode = FitMode::Stretch;
    let cards = [Item {
        camera: Some(light_camera),
        ..crate::tests::item(&card, Placement::Geometry(card_at), Crop::NONE, 1.0)
    }];
    compositor
        .render_view_depth(
            &Scene {
                canvas: FrameSize::new(256, 256).expect("non-zero"),
                background: Color::rgb(0.0, 0.0, 0.0),
                items: &cards,
            },
            &map,
        )
        .expect("the card casts");
    let shadows = [ShadowMap {
        light: 0,
        image: &map,
        camera: light_camera,
        softness: 0.0,
    }];
    let shadowed = shot(
        compositor,
        &GroundDraw {
            lights: &lights,
            shadows: &shadows,
            ..dark
        },
    );
    // Behind the card, 20 to 100 px back, the ground is in its shadow; in front of it
    // and off to the side it is lit as before.
    let under = luma(rgb(&shadowed, 80, 84));
    let under_lit = luma(rgb(&lit, 80, 84));
    assert!(
        under + 20 < under_lit,
        "the card's shadow darkens the ground: {under} against {under_lit}"
    );
    for (x, y) in [(80, 97), (4, 84)] {
        let (a, b) = (luma(rgb(&shadowed, x, y)), luma(rgb(&lit, x, y)));
        assert!(a.abs_diff(b) <= 6, "lit at ({x}, {y}): {a} against {b}");
    }
}

/// A glossy ground mirrors the scene's items: with a mirrored picture all green, water,
/// the studio floor and the grid's floor turn greener where they reflect it, by its
/// strength, while a matte ground and a strength of 0 mirror nothing; and a picture
/// that changes draws the ground again.
#[test]
fn golden_ground_mirrors_the_scene_on_glossy_surfaces() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let green = compositor
        .upload_rgba8(
            WIDTH,
            HEIGHT,
            &[0, 255, 0, 255].repeat((WIDTH * HEIGHT) as usize),
        )
        .expect("the mirror uploads");
    for surface in SURFACES {
        let plain = shot(compositor, &ground(surface));
        let mirrored = shot(
            compositor,
            &GroundDraw {
                mirror: Some((&green, 1.0)),
                ..ground(surface)
            },
        );
        let none = shot(
            compositor,
            &GroundDraw {
                mirror: Some((&green, 0.0)),
                ..ground(surface)
            },
        );
        assert_eq!(plain.rgba(), none.rgba(), "{surface:?}: 0 mirrors nothing");
        let (p, m) = (rgb(&plain, 80, 90), rgb(&mirrored, 80, 90));
        if surface.mirrors() {
            assert!(
                m[1] > p[1] + 8 && m[2] < p[2],
                "{surface:?} mirrors the green: {m:?} against {p:?}"
            );
        } else {
            assert_eq!(plain.rgba(), mirrored.rgba(), "{surface:?} is matte");
        }
    }
    // The kept layer goes by the mirror's picture too.
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let studio = GroundDraw {
        mirror: Some((&green, 1.0)),
        ..ground(GroundSurface::Studio)
    };
    let before = compositor.ground_draws();
    for _ in 0..2 {
        compositor
            .draw_ground(&studio, &layer)
            .expect("the ground draws");
    }
    assert_eq!(
        compositor.ground_draws(),
        before + 1,
        "a still mirror draws once"
    );
    green.mark_changed();
    compositor
        .draw_ground(&studio, &layer)
        .expect("the ground draws");
    assert_eq!(
        compositor.ground_draws(),
        before + 2,
        "a new mirror draws again"
    );
}

/// Through a camera with depth of field (ADR-0313) the ground is blurred by its own
/// distance: focused near the camera, the far grid's lines lose their edges, and its
/// blur spreads above the horizon only as far as its radius.
#[test]
fn golden_ground_is_blurred_by_the_cameras_depth_of_field() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let sharp = shot(compositor, &ground(GroundSurface::Grid));
    let framing = SceneCamera::framing(canvas());
    let focal = framing.view(canvas()).expect("a view").focal_px();
    let focused = GroundDraw {
        camera: SceneCamera {
            focus_px: Finite32::new(focal),
            blur_px: finite(40.0),
            ..framing
        },
        ..ground(GroundSurface::Grid)
    };
    let soft = shot(compositor, &focused);
    // How much the row changes from pixel to pixel: the edges of the lines.
    let edges = |snapshot: &Snapshot, y: u32| -> u32 {
        (1..WIDTH)
            .map(|x| {
                let (a, b) = (rgb(snapshot, x - 1, y), rgb(snapshot, x, y));
                (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum::<u32>()
            })
            .sum()
    };
    let (before, after) = (edges(&sharp, 62), edges(&soft, 62));
    assert!(
        after * 2 < before,
        "the far grid is soft: {after} against {before}"
    );
    // The far ground's blur spreads above the horizon by its radius, under 40 px, as a
    // lens spreads it, and no farther.
    for x in [0, 80, 159] {
        assert_eq!(rgb(&soft, x, 2), RED, "nothing at the top at {x}");
    }
    assert_ne!(
        rgb(&soft, 80, 97),
        RED,
        "the ground still covers the bottom"
    );
}

/// A turned and tilted camera, a sky picture and every surface draw without error or a
/// non-finite colour.
#[test]
fn golden_ground_every_surface_draws_from_any_angle() {
    let Some(mut opened) = open() else {
        return;
    };
    let picture = opened
        .compositor
        .upload_rgba8(2, 2, &[90, 140, 230, 255].repeat(4))
        .expect("the panorama uploads");
    let camera = SceneCamera {
        position: Vec3::new(4000.0, -300.0, 9000.0).expect("finite"),
        target: Vec3::new(4300.0, 100.0, 8500.0).expect("finite"),
        ..SceneCamera::framing(canvas())
    };
    for surface in SURFACES {
        let draw = GroundDraw {
            camera,
            hazes: true,
            environment: Some(Environment {
                image: Some(&picture),
                ..sky()
            }),
            ..ground(surface)
        };
        let got = shot(&mut opened.compositor, &draw);
        let bottom = rgb(&got, 80, 99);
        assert_ne!(bottom, RED, "{surface:?} covers the bottom");
    }
    assert_eq!(opened.compositor.ground_draws(), SURFACES.len() as u64);
}

/// Renders each surface at 1280 by 720 to `target/ground-previews/<surface>.ppm`, for
/// reviewing how they look. Not run by default: `cargo test -p jstream-render
/// ground_previews -- --ignored`.
#[test]
#[ignore = "writes preview pictures"]
fn ground_previews() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let (w, h) = (1280u32, 720u32);
    let view = Canvas {
        width: w,
        height: h,
    };
    let camera = SceneCamera {
        position: Vec3::new(640.0, 360.0, 900.0).expect("finite"),
        target: Vec3::new(640.0, 560.0, -400.0).expect("finite"),
        fov_deg: finite(55.0),
        ..SceneCamera::framing(view)
    };
    let aim = [-0.5f64, 0.6, -0.62];
    let lights = [SceneLight {
        kind: LightKind::Directional,
        position: [0.0; 3],
        aim,
        color: Color::rgb(1.0, 0.95, 0.85),
        intensity: 2.6,
        range_px: 0.0,
        cone_deg: 45.0,
        softness: 0.0,
    }];
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ground-previews");
    std::fs::create_dir_all(&out).expect("the folder");
    for (i, surface) in SURFACES.into_iter().enumerate() {
        let layer = compositor.layer(w, h).expect("a layer");
        compositor
            .draw_ground(
                &GroundDraw {
                    surface,
                    height_px: 1080.0,
                    scale_px: 300.0,
                    fade_px: 60_000.0,
                    tint: Color::WHITE,
                    opacity: 1.0,
                    time_s: 2.0,
                    hazes: true,
                    camera,
                    lights: &lights,
                    shadows: &[],
                    environment: Some(sky()),
                    mirror: None,
                },
                &layer,
            )
            .expect("the ground draws");
        let items = [crate::tests::item(
            &layer,
            Placement::Legacy(LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        let scene = Scene {
            canvas: FrameSize::new(w, h).expect("non-zero"),
            background: Color::rgb(0.75, 0.8, 0.9),
            items: &items,
        };
        let shot = compositor
            .render(&scene, true)
            .expect("renders")
            .pixels()
            .expect("readback")
            .clone();
        // A binary PPM: no image crate is needed to write one.
        let path = out.join(format!("{i}-{surface:?}.ppm").to_lowercase());
        let mut bytes = format!("P6\n{w} {h}\n255\n").into_bytes();
        for pixel in shot.rgba().chunks_exact(4) {
            bytes.extend_from_slice(&pixel[..3]);
        }
        std::fs::write(&path, bytes).expect("the picture writes");
    }
}

/// A still ground drawn again through a still camera into the layer that holds it is not
/// drawn again; water, which moves, is.
#[test]
fn golden_ground_a_still_ground_is_drawn_once() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let rock = ground(GroundSurface::Rock);
    for time_s in [0.0, 0.5, 1.0] {
        compositor
            .draw_ground(&GroundDraw { time_s, ..rock }, &layer)
            .expect("the ground draws");
    }
    assert_eq!(compositor.ground_draws(), 1, "rock is drawn once");
    let water = ground(GroundSurface::Water);
    for time_s in [0.0, 0.5, 1.0] {
        compositor
            .draw_ground(&GroundDraw { time_s, ..water }, &layer)
            .expect("the ground draws");
    }
    assert_eq!(compositor.ground_draws(), 4, "water is drawn every time");
}
