//! `volumetric_fog` (ADR-0151 decision 6): its settings, and its fog against depth images
//! of known distances seen through the framing camera: even fog, the height falloff,
//! the drift, and a scene light lighting it.

use std::sync::Arc;

use jstream_protocol::{Canvas, SceneCamera};
use serde_json::{Value, json};

use super::{KIND, Values};
use crate::filter::testing::{filter, read, settings};
use crate::filter::{FilterClock, ViewDepth};
use crate::image;
use crate::tests::{Opened, near, open, solid};
use crate::{Color, Image, LightKind, SceneLight, Snapshot};

const W: u32 = 32;
const H: u32 = 16;
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
fn settings_map_to_values() {
    let v = super::values(&settings(KIND, json!({})));
    assert_eq!(
        v,
        Values {
            color: v.color,
            density: 0.5,
            base_y: 1080.0,
            falloff: 400.0,
            start: 0.0,
            farthest: 8000.0,
            noise: 0.3,
            noise_scale: 300.0,
            wind: [20.0, 0.0, 0.0],
            scattering: 1.0,
            steps: 48,
            half: true,
        }
    );
    let v = super::values(&settings(
        KIND,
        json!({"density": 99.0, "noise": -1.0, "noise_scale_px": 0.0, "quality": "high",
               "scattering": 50.0}),
    ));
    assert_eq!(
        (v.density, v.noise, v.noise_scale, v.scattering),
        (20.0, 0.0, 1.0, 8.0)
    );
    assert_eq!((v.steps, v.half), (96, false));
    let low = super::values(&settings(KIND, json!({"quality": "low"})));
    assert_eq!((low.steps, low.half), (24, true));
}

/// ADR-0151 decision 6: the drift is wind times time in noise features, wrapped so a
/// long run keeps its precision.
#[test]
fn the_drift_wraps_to_the_noise_period() {
    let v = super::values(&settings(
        KIND,
        json!({"wind_x_px": 30.0, "noise_scale_px": 10.0}),
    ));
    let at = |seconds| {
        super::drift(
            &v,
            FilterClock {
                seconds,
                beat: 0.0,
                ..FilterClock::default()
            },
        )
    };
    assert_eq!(at(0.0), [0.0; 3]);
    assert!((at(2.0)[0] - 6.0).abs() < 1e-6);
    // 64 features later it is where it was.
    let later = at(2.0 + 64.0 * 10.0 / 30.0);
    assert!((later[0] - 6.0).abs() < 1e-3, "{later:?}");
    assert!(at(1e12)[0] < 64.0);
}

fn canvas() -> Canvas {
    Canvas {
        width: W,
        height: H,
    }
}

fn view() -> jstream_protocol::CameraView {
    SceneCamera::framing(canvas())
        .view(canvas())
        .expect("a view")
}

/// A view depth with every pixel at distance `d` (0 for nothing drawn) through the
/// framing camera, lit by `lights`.
fn depth(opened: &Opened, d: f32, lights: &[SceneLight]) -> ViewDepth {
    let view = view();
    let f = view.focal_px();
    let texel = if d > 0.0 {
        [f / d, 0.0, 0.0, 1.0]
    } else {
        [0.0; 4]
    };
    let texels = vec![texel; (W * H) as usize];
    let image = image::upload_unit_f16(&opened.compositor.maker(), W, H, &texels)
        .expect("the depth uploads");
    ViewDepth {
        view: Some(view),
        lights: Arc::from(lights),
        ..ViewDepth::new(Arc::new(image), f)
    }
}

/// Even, still, unlit fog: only density and start, as `extra` changes them.
fn even(extra: Value) -> crate::VideoFilter {
    let mut all = json!({
        "color": "#ffffff", "falloff_px": 0.0, "noise": 0.0, "scattering": 0.0,
        "quality": "high"
    });
    if let (Value::Object(all), Value::Object(more)) = (&mut all, extra) {
        all.extend(more);
    }
    filter(KIND, all)
}

fn apply(opened: &mut Opened, fog: &mut crate::VideoFilter, input: &Image) -> Snapshot {
    let output = opened
        .compositor
        .apply_filter(
            fog,
            input,
            FilterClock {
                seconds: 0.0,
                beat: 0.0,
                ..FilterClock::default()
            },
        )
        .expect("apply_filter");
    read(opened, &output)
}

/// sRGB of a linear grey.
fn grey(linear: f32) -> [u8; 4] {
    let v = (crate::color::linear_channel_to_srgb(linear) * 255.0).round() as u8;
    [v, v, v, 255]
}

/// ADR-0151 decision 6: with no view depth, or one without its camera, it changes
/// nothing.
#[test]
fn without_a_scene_view_it_passes_through() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, [40, 90, 200, 255]);
    let mut fog = even(json!({}));
    let shot = apply(&mut opened, &mut fog, &input);
    near(&shot, 0, 0, [40, 90, 200, 255], 1);
    let mut no_camera = depth(&opened, 2000.0, &[]);
    no_camera.view = None;
    fog.set_depth(Some(no_camera));
    let shot = apply(&mut opened, &mut fog, &input);
    near(&shot, W / 2, H / 2, [40, 90, 200, 255], 1);
}

/// ADR-0151 decision 6: even fog lets through exp(−density · ray length / 1000), from
/// its start to the depth, or to its farthest where nothing was drawn.
#[test]
fn even_fog_follows_the_ray_length() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, BLACK);
    let mut fog = even(json!({"density": 0.5}));
    fog.set_depth(Some(depth(&opened, 2000.0, &[])));
    let shot = apply(&mut opened, &mut fog, &input);
    // Through the centre the ray runs along the view: 2000 px.
    near(&shot, W / 2, H / 2, grey(1.0 - (-1.0f32).exp()), 2);
    let mut started = even(json!({"density": 0.5, "start_px": 1000.0}));
    started.set_depth(Some(depth(&opened, 2000.0, &[])));
    let shot = apply(&mut opened, &mut started, &input);
    near(&shot, W / 2, H / 2, grey(1.0 - (-0.5f32).exp()), 2);
    // Where nothing was drawn it marches to its farthest.
    let mut empty = even(json!({"density": 0.5, "max_px": 4000.0}));
    empty.set_depth(Some(depth(&opened, 0.0, &[])));
    let shot = apply(&mut opened, &mut empty, &input);
    near(&shot, W / 2, H / 2, grey(1.0 - (-2.0f32).exp()), 2);
    // Nearer than its start nothing is fogged.
    let mut late = even(json!({"start_px": 3000.0}));
    late.set_depth(Some(depth(&opened, 2000.0, &[])));
    let shot = apply(&mut opened, &mut late, &input);
    near(&shot, W / 2, H / 2, BLACK, 1);
}

/// ADR-0151 decision 6: fog thins above its base by the falloff, so a sharp falloff far
/// below the camera's rays leaves them nearly clear.
#[test]
fn the_falloff_thins_fog_above_its_base() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, BLACK);
    let mut low = even(json!({"density": 2.0, "base_y_px": 5000.0, "falloff_px": 50.0}));
    low.set_depth(Some(depth(&opened, 2000.0, &[])));
    let shot = apply(&mut opened, &mut low, &input);
    near(&shot, W / 2, H / 2, BLACK, 2);
    // A base above everything makes it as dense everywhere.
    let mut high = even(json!({"density": 2.0, "base_y_px": -5000.0, "falloff_px": 50.0}));
    high.set_depth(Some(depth(&opened, 2000.0, &[])));
    let shot = apply(&mut opened, &mut high, &input);
    near(&shot, W / 2, H / 2, grey(1.0 - (-4.0f32).exp()), 2);
}

/// ADR-0151 decision 6: a scene light lights the fog, black on its own, that its light
/// reaches; one out of reach doesn't.
#[test]
fn a_scene_light_lights_the_fog() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, BLACK);
    let camera = view().position();
    // On the centre ray, halfway to the depth.
    let f = f64::from(view().focal_px());
    let light = |range_px| SceneLight {
        kind: LightKind::Point,
        position: [camera[0], camera[1], camera[2] - f - 500.0],
        aim: [0.0, 0.0, -1.0],
        color: Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        intensity: 4.0,
        range_px,
        cone_deg: 60.0,
        softness: 0.3,
    };
    let black = json!({"color": "#000000ff", "density": 0.5, "scattering": 1.0});
    let mut lit = even(black.clone());
    lit.set_depth(Some(depth(&opened, (f + 1000.0) as f32, &[light(0.0)])));
    let shot = apply(&mut opened, &mut lit, &input);
    let pixel = shot.pixel(W / 2, H / 2).expect("inside");
    assert!(pixel[0] > 40, "the light reaches the fog: {pixel:?}");
    let mut dark = even(black);
    dark.set_depth(Some(depth(&opened, (f + 1000.0) as f32, &[])));
    let shot = apply(&mut opened, &mut dark, &input);
    near(&shot, W / 2, H / 2, BLACK, 1);
}

/// A point light with a range lights the rays that come within it and no other: a ray
/// that never does skips the light at every step, and loses nothing by it.
#[test]
fn a_light_with_a_range_lights_only_the_rays_that_come_near_it() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, BLACK);
    let camera = view().position();
    let f = f64::from(view().focal_px());
    // On the centre ray, 500 px into the scene: the rays through the frame's left and
    // right edges, half the canvas from the centre at the canvas plane, are well over
    // 120 px from it wherever they pass.
    let light = |range_px| SceneLight {
        kind: LightKind::Point,
        position: [camera[0], camera[1], camera[2] - f - 500.0],
        aim: [0.0, 0.0, -1.0],
        color: Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        intensity: 4.0,
        range_px,
        cone_deg: 60.0,
        softness: 0.3,
    };
    let black = json!({"color": "#000000ff", "density": 0.5, "scattering": 1.0});
    let shot = |opened: &mut Opened, range_px| {
        let mut fog = even(black.clone());
        fog.set_depth(Some(depth(opened, (f + 1000.0) as f32, &[light(range_px)])));
        apply(opened, &mut fog, &input)
    };
    // A range that takes in every ray: all of them are lit, the centre's most.
    let wide = shot(&mut opened, 400.0);
    let (centre, edge) = (
        wide.pixel(W / 2, H / 2).expect("inside")[0],
        wide.pixel(0, H / 2).expect("inside")[0],
    );
    assert!(centre > 40 && edge > 10, "{centre} and {edge}");
    // A range the edge rays stay outside of: the centre is still lit, they are not.
    let narrow = shot(&mut opened, 120.0);
    let centre = narrow.pixel(W / 2, H / 2).expect("inside")[0];
    assert!(
        centre > 10,
        "the centre ray passes through the light: {centre}"
    );
    near(&narrow, 0, H / 2, BLACK, 0);
    near(&narrow, W - 1, H / 2, BLACK, 0);
}

/// A directional light with no shadow map gives every step of a ray the same light,
/// taken once for the ray: even fog of optical depth 1 scatters `1 - 1 / e` of it,
/// times the phase toward the viewer.
#[test]
fn a_directional_light_lights_every_step_alike() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, BLACK);
    let f = f64::from(view().focal_px());
    // Shining away from the viewer, along the centre ray: its light scatters straight
    // back, where the phase of g = 0.4 is (1 - g^2) / (1 + g^2 + 2 g)^1.5.
    let light = SceneLight {
        kind: LightKind::Directional,
        position: [0.0; 3],
        aim: [0.0, 0.0, -1.0],
        color: Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        intensity: 2.0,
        range_px: 0.0,
        cone_deg: 60.0,
        softness: 0.0,
    };
    let black = json!({"color": "#000000ff", "density": 1.0, "scattering": 1.0});
    let mut fog = even(black);
    fog.set_depth(Some(depth(&opened, (f + 1000.0) as f32, &[light])));
    let shot = apply(&mut opened, &mut fog, &input);
    let phase = (1.0 - 0.16) / 1.96f32.powf(1.5);
    let through = (-(f as f32 + 1000.0) / 1000.0).exp();
    near(&shot, W / 2, H / 2, grey(2.0 * phase * (1.0 - through)), 2);
}

/// ADR-0151 decisions 3 and 6: a light that casts shadows lights only the fog its map
/// sees. A map holding a caster just past the light leaves the fog beyond it dark,
/// where an empty map leaves it as lit as no map does.
#[test]
fn a_shadow_map_cuts_the_light_through_the_fog() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, BLACK);
    let camera = view().position();
    let f = f64::from(view().focal_px());
    let at = [camera[0], camera[1], camera[2] - f - 500.0];
    let light = SceneLight {
        kind: LightKind::Spot,
        position: at,
        aim: [0.0, 0.0, -1.0],
        color: Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        intensity: 4.0,
        range_px: 0.0,
        cone_deg: 120.0,
        softness: 0.0,
    };
    let point = |v: f64| jstream_protocol::Finite32::new(v as f32).expect("finite");
    let from = SceneCamera {
        position: jstream_protocol::Vec3 {
            x: point(at[0]),
            y: point(at[1]),
            z: point(at[2]),
        },
        target: jstream_protocol::Vec3 {
            x: point(at[0]),
            y: point(at[1]),
            z: point(at[2] - 100.0),
        },
        fov_deg: jstream_protocol::Finite32::new(90.0).expect("finite"),
        ..SceneCamera::framing(canvas())
    };
    let map = |opened: &Opened, inverse_w: f32| {
        let texels = vec![[inverse_w, 0.0, 0.0, 1.0]; 16 * 16];
        image::upload_unit_f16(&opened.compositor.maker(), 16, 16, &texels)
            .expect("the map uploads")
    };
    let black = json!({"color": "#000000ff", "density": 0.5, "scattering": 1.0});
    let mut fog = even(black);
    let mut shot = |opened: &mut Opened, shadow: Option<Image>| {
        let mut depth = depth(opened, (f + 1000.0) as f32, &[light]);
        depth.shadows = shadow
            .map(|image| {
                vec![crate::DepthShadow {
                    light: 0,
                    image,
                    camera: from,
                }]
            })
            .unwrap_or_default()
            .into();
        fog.set_depth(Some(depth));
        apply(opened, &mut fog, &input)
            .pixel(W / 2, H / 2)
            .expect("inside")[0]
    };
    let unshadowed = shot(&mut opened, None);
    assert!(unshadowed > 40, "the light reaches the fog: {unshadowed}");
    // A focal length of 8 over 16 pixels at 90°: 8 / 1 is a caster 1 px from the light.
    let blocked = map(&opened, 8.0);
    let empty = map(&opened, 0.0);
    let shadowed = shot(&mut opened, Some(blocked));
    assert!(
        f32::from(shadowed) < f32::from(unshadowed) * 0.5,
        "the caster shadows the beam: {shadowed} against {unshadowed}"
    );
    let clear = shot(&mut opened, Some(empty));
    assert!(
        clear.abs_diff(unshadowed) <= 1,
        "an empty map shadows nothing: {clear} against {unshadowed}"
    );
}

/// A view depth whose columns left of `split` are at `near_d` and the rest at `far_d`
/// (0 for nothing drawn), through the framing camera.
fn split_depth(opened: &Opened, split: u32, near_d: f32, far_d: f32) -> ViewDepth {
    let view = view();
    let f = view.focal_px();
    let texel = |d: f32| {
        if d > 0.0 {
            [f / d, 0.0, 0.0, 1.0]
        } else {
            [0.0; 4]
        }
    };
    let texels: Vec<[f32; 4]> = (0..W * H)
        .map(|i| texel(if i % W < split { near_d } else { far_d }))
        .collect();
    let image = image::upload_unit_f16(&opened.compositor.maker(), W, H, &texels)
        .expect("the depth uploads");
    ViewDepth {
        view: Some(view),
        ..ViewDepth::new(Arc::new(image), f)
    }
}

/// Marching one pixel of each block of two by two (quality Medium) gives what marching
/// every pixel (High) does, for even unlit fog, which the step count doesn't change: over
/// an even depth, and on both sides of
/// an edge between a near model and the far sky that cuts through blocks, where each
/// pixel takes only the marched texels at its own distance, so neither side's fog
/// spreads onto the other.
#[test]
fn fog_marched_at_half_size_matches_every_pixel_marched_and_keeps_to_its_edges() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, [40, 90, 200, 255]);
    for (split, near_d, far_d) in [(0, 2000.0, 2000.0), (13, 300.0, 0.0), (14, 300.0, 6000.0)] {
        let shots = ["high", "medium"].map(|quality| {
            let mut fog = even(json!({"density": 0.5, "max_px": 6000.0, "quality": quality}));
            fog.set_depth(Some(split_depth(&opened, split, near_d, far_d)));
            apply(&mut opened, &mut fog, &input)
        });
        for y in 0..H {
            for x in 0..W {
                let every = shots[0].pixel(x, y).expect("inside");
                near(&shots[1], x, y, every, 3);
            }
        }
    }
}

/// While the GPU is short of time (`ViewDepth::economy`) it marches as quality Low
/// does, whatever its quality: High draws what Low draws.
#[test]
fn economy_marches_at_quality_low() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, [40, 90, 200, 255]);
    let noisy = |quality: &str| {
        filter(
            KIND,
            json!({"density": 2.0, "noise": 0.8, "noise_scale_px": 40.0,
                   "falloff_px": 0.0, "quality": quality}),
        )
    };
    let shot = |opened: &mut Opened, quality: &str, economy: bool| {
        let mut fog = noisy(quality);
        let mut depth = split_depth(opened, 13, 300.0, 3000.0);
        depth.economy = economy;
        fog.set_depth(Some(depth));
        apply(opened, &mut fog, &input)
    };
    let low = shot(&mut opened, "low", false);
    let high = shot(&mut opened, "high", false);
    let saving = shot(&mut opened, "high", true);
    assert_ne!(high.rgba(), low.rgba(), "the quality shows");
    assert_eq!(saving.rgba(), low.rgba());
}

/// #1869: the noise read from the baked lattice draws what hashing it at every step does
/// (the hash it replaced, at the lattice's period of 64 features), at every quality,
/// within a level of rounding: over a near model and the farther fog beside it, with
/// noise strong enough to show (it differs from no noise at all).
#[test]
fn baked_noise_draws_what_hashed_noise_did() {
    let Some(mut opened) = open() else {
        return;
    };
    let input = solid(&opened.compositor, W, H, [40, 90, 200, 255]);
    for quality in ["high", "medium", "low"] {
        let noisy = |noise: f64| {
            settings(
                KIND,
                json!({"color": "#ffffff", "density": 3.0, "noise": noise,
                       "noise_scale_px": 100.0, "falloff_px": 0.0, "scattering": 0.0,
                       "max_px": 1500.0, "quality": quality}),
            )
        };
        let mut shot = |mut fog: crate::VideoFilter| {
            fog.set_depth(Some(split_depth(&opened, 13, 300.0, 0.0)));
            apply(&mut opened, &mut fog, &input)
        };
        let baked = shot(crate::VideoFilter::new(KIND, &noisy(0.9)).expect("the kind"));
        let hashed = shot(crate::VideoFilter::of(
            KIND,
            Box::new(super::VolumetricFog::analytic(&noisy(0.9))),
        ));
        let plain = shot(crate::VideoFilter::new(KIND, &noisy(0.0)).expect("the kind"));
        assert_ne!(plain.rgba(), hashed.rgba(), "{quality}: the noise shows");
        for y in 0..H {
            for x in 0..W {
                let want = hashed.pixel(x, y).expect("inside");
                near(&baked, x, y, want, 1);
            }
        }
    }
}
