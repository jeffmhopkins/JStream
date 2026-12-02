//! `depth_bloom` (ADR-0151 decision 8): its settings, and its glow against depth images
//! of known distances: a glow spreads where nothing stands in front of it and stops at
//! something nearer.

use std::sync::Arc;

use serde_json::json;

use super::{KIND, Values};
use crate::filter::testing::{filter, read, settings};
use crate::filter::{FilterClock, ViewDepth};
use crate::image;
use crate::tests::{Opened, open};
use crate::{Image, Snapshot};

const W: u32 = 32;
const H: u32 = 8;

#[test]
fn settings_map_to_values() {
    assert_eq!(
        super::values(&settings(KIND, json!({}))),
        Values {
            threshold: 0.8,
            strength: 1.0,
            radius: 24.0,
            depth: 200.0,
            far: 0.0,
            steady: 0.0,
        }
    );
    let v = super::values(&settings(
        KIND,
        json!({"threshold": 9.0, "strength": -1.0, "radius_px": 500.0, "depth_px": 0.0}),
    ));
    assert_eq!(
        (v.threshold, v.strength, v.radius, v.depth),
        (4.0, 0.0, 100.0, 1.0)
    );
    assert_eq!(
        crate::filter::outset(KIND, &settings(KIND, json!({"radius_px": 30.0}))),
        Some(30.0)
    );
    // At most 16 taps a side, at least a pixel apart.
    assert_eq!(super::taps(100.0), (50.0, 150.0 / 16.0, 16));
    assert_eq!(super::taps(4.0), (2.0, 1.0, 6));
}

/// The blur's kernel is the Gaussian `blur.wgsl` used to work out per tap: the weight
/// of each tap at its distance, its offset in whole texels, and 1 over the weight of
/// the pixel's own tap and both sides.
#[test]
fn the_kernel_holds_each_taps_weight_and_whole_offset() {
    for radius in [0.0, 1.5, 4.0, 12.0, 50.0] {
        let (sigma, step, count) = super::taps(radius);
        let (kernel, taps, norm) = super::kernel(radius);
        assert_eq!(taps, count, "{radius}");
        assert!((taps as usize) < kernel.len(), "{radius}");
        assert_eq!(kernel[0], [1.0, 0.0], "{radius}");
        let mut total = 1.0;
        for (i, &[weight, offset]) in kernel.iter().enumerate().skip(1) {
            if i > taps as usize {
                assert_eq!([weight, offset], [0.0, 0.0], "{radius}: tap {i}");
                continue;
            }
            let at = i as f32 * step;
            assert_eq!(weight, (-at * at / (2.0 * sigma * sigma)).exp(), "{radius}");
            assert_eq!(offset, at.round_ties_even(), "{radius}: tap {i}");
            assert!(offset >= 1.0 && offset.fract() == 0.0, "{radius}: tap {i}");
            total += 2.0 * weight;
        }
        assert!((norm * total - 1.0).abs() < 1e-6, "{radius}: {norm}");
    }
}

/// A picture black but for a white column at x = 8, its pixels at `left` px for x below
/// 16 and `right` px from 16 on.
fn scene(opened: &Opened, (left, right): (f32, f32)) -> (Image, ViewDepth) {
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for _ in 0..H {
        for x in 0..W {
            rgba.extend_from_slice(if x == 8 {
                &[255, 255, 255, 255]
            } else {
                &[0, 0, 0, 255]
            });
        }
    }
    let picture = opened
        .compositor
        .upload_rgba8(W, H, &rgba)
        .expect("the picture uploads");
    let f = 100.0;
    let texels: Vec<[f32; 4]> = (0..H)
        .flat_map(|_| {
            (0..W).map(|x| {
                let d = if x < 16 { left } else { right };
                [f / d, 0.0, 0.0, 1.0]
            })
        })
        .collect();
    let depth = image::upload_unit_f16(&opened.compositor.maker(), W, H, &texels)
        .expect("the depth uploads");
    (picture, ViewDepth::new(Arc::new(depth), f))
}

fn apply(opened: &mut Opened, bloom: &mut crate::VideoFilter, input: &Image) -> Snapshot {
    apply_at(opened, bloom, input, 0.0)
}

/// [`apply`] at the clock's `seconds`.
fn apply_at(
    opened: &mut Opened,
    bloom: &mut crate::VideoFilter,
    input: &Image,
    seconds: f64,
) -> Snapshot {
    let output = opened
        .compositor
        .apply_filter(
            bloom,
            input,
            FilterClock {
                seconds,
                beat: 0.0,
                ..FilterClock::default()
            },
        )
        .expect("apply_filter");
    read(opened, &output)
}

/// ADR-0151 decision 8: the white column glows onto pixels as far as it is, and onto
/// none in front of it by more than twice `depth_px`; without a depth it blooms evenly.
#[test]
fn a_glow_stops_at_something_in_front_of_it() {
    let Some(mut opened) = open() else {
        return;
    };
    let glow = |shot: &Snapshot, x| shot.pixel(x, H / 2).expect("inside")[0];
    let settings = json!({"threshold": 0.5, "radius_px": 16.0, "depth_px": 100.0});
    // Everything 1000 px away: the glow reaches both sides alike.
    let (picture, depth) = scene(&opened, (1000.0, 1000.0));
    let mut even = filter(KIND, settings.clone());
    even.set_depth(Some(depth));
    let shot = apply(&mut opened, &mut even, &picture);
    let (near_left, near_right) = (glow(&shot, 4), glow(&shot, 12));
    assert!(near_left > 10, "the glow spreads: {near_left}");
    assert!(
        near_left.abs_diff(near_right) <= 2,
        "{near_left} against {near_right}"
    );
    // The right half 500 px nearer: the glow stops at it.
    let (picture, depth) = scene(&opened, (1000.0, 500.0));
    let mut blocked = filter(KIND, settings.clone());
    blocked.set_depth(Some(depth));
    let shot = apply(&mut opened, &mut blocked, &picture);
    assert!(glow(&shot, 4) > 10, "it still glows on its own side");
    assert!(glow(&shot, 20) <= 1, "none crosses: {}", glow(&shot, 20));
    // No depth: plain bloom crosses.
    let mut plain = filter(KIND, settings);
    let shot = apply(&mut opened, &mut plain, &picture);
    assert!(
        glow(&shot, 20) > 2,
        "plain bloom reaches it: {}",
        glow(&shot, 20)
    );
}

/// A `W` x `H` picture of linear `level`, opaque, but for the texel at (8, `H` / 2),
/// which is `odd`.
fn one_odd_texel(opened: &Opened, level: f32, odd: f32) -> Image {
    let texels: Vec<[f32; 4]> = (0..H)
        .flat_map(|y| {
            (0..W).map(move |x| {
                let v = if (x, y) == (8, H / 2) { odd } else { level };
                [v, v, v, 1.0]
            })
        })
        .collect();
    image::upload_raw_f16(&opened.compositor.maker(), W, H, &texels).expect("the picture uploads")
}

/// A texel that isn't a finite number (a highlight a GPU shaded as NaN or overflowed)
/// gives no glow. Blurred, it turned the glow over a square around it to NaN, which
/// showed as black over a bright picture.
#[test]
fn a_texel_that_isnt_finite_gives_no_black_square() {
    let Some(mut opened) = open() else {
        return;
    };
    let settings = json!({"threshold": 0.5, "radius_px": 8.0});
    for odd in [f32::NAN, f32::INFINITY] {
        let picture = one_odd_texel(&opened, 0.8, odd);
        let mut bloom = filter(KIND, settings.clone());
        let shot = apply(&mut opened, &mut bloom, &picture);
        for x in [4, 12, 14] {
            let p = shot.pixel(x, H / 2).expect("inside")[0];
            assert!(p > 200, "{odd}: x {x} is {p}");
        }
    }
}

/// A lone texel far brighter than its neighbours (a sub-pixel highlight that lands on a
/// pixel one frame and misses it the next) glows about as much as a few ordinary bright
/// texels, not hundreds of times as much, so the glow doesn't flash with it.
#[test]
fn a_lone_very_bright_texel_glows_softly() {
    let Some(mut opened) = open() else {
        return;
    };
    let settings = json!({"threshold": 0.5, "radius_px": 8.0});
    let glow = |shot: &Snapshot| shot.pixel(12, H / 2).expect("inside")[0];
    let (lone_picture, plain_picture) = (
        one_odd_texel(&opened, 0.0, 1000.0),
        one_odd_texel(&opened, 0.0, 1.0),
    );
    let mut bloom = filter(KIND, settings.clone());
    let lone = apply(&mut opened, &mut bloom, &lone_picture);
    let mut bloom = filter(KIND, settings);
    let plain = apply(&mut opened, &mut bloom, &plain_picture);
    assert!(
        glow(&lone) > glow(&plain),
        "it still glows: {} against {}",
        glow(&lone),
        glow(&plain)
    );
    assert!(glow(&lone) < 160, "{}", glow(&lone));
}

/// `steady` lets the glow rise only part of the way each frame and fall at once: a
/// glint that lights for one frame glows far less than without it, glow that stays
/// builds to the same light within a few frames, and when it goes its glow goes with it.
#[test]
fn a_steady_glow_rises_slowly_and_falls_at_once() {
    let Some(mut opened) = open() else {
        return;
    };
    let glow = |shot: &Snapshot| shot.pixel(12, H / 2).expect("inside")[0];
    let (column, _) = scene(&opened, (1000.0, 1000.0));
    let dark = one_odd_texel(&opened, 0.0, 0.0);
    let settings = json!({"threshold": 0.5, "radius_px": 8.0, "strength": 2.0});
    let mut plain = filter(KIND, settings.clone());
    let full = glow(&apply(&mut opened, &mut plain, &column));
    let mut steady = filter(
        KIND,
        json!({"threshold": 0.5, "radius_px": 8.0, "strength": 2.0, "steady": 1.0}),
    );
    assert_eq!(glow(&apply(&mut opened, &mut steady, &dark)), 0);
    let first = glow(&apply(&mut opened, &mut steady, &column));
    assert!(full > 40, "the column glows: {full}");
    assert!(
        first < full / 2,
        "a one-frame glint glows less: {first} of {full}"
    );
    assert_eq!(
        glow(&apply(&mut opened, &mut steady, &dark)),
        0,
        "and its glow goes at once"
    );
    let mut last = 0;
    for _ in 0..20 {
        last = glow(&apply(&mut opened, &mut steady, &column));
    }
    assert!(
        last.abs_diff(full) <= 3,
        "glow that stays builds up: {last} of {full}"
    );
}

/// A steadied glow with no frame just before it (its first, as a snapshot draws, or one
/// after a gap longer than a few frames) has nothing to rise from: it glows in full at
/// once, rather than at a fifth.
#[test]
fn a_steady_glow_drawn_afresh_glows_in_full() {
    let Some(mut opened) = open() else {
        return;
    };
    let glow = |shot: &Snapshot| shot.pixel(12, H / 2).expect("inside")[0];
    let (column, _) = scene(&opened, (1000.0, 1000.0));
    let dark = one_odd_texel(&opened, 0.0, 0.0);
    let settings = json!({"threshold": 0.5, "radius_px": 8.0, "strength": 2.0});
    let mut plain = filter(KIND, settings);
    let full = glow(&apply(&mut opened, &mut plain, &column));
    let steadied = json!({"threshold": 0.5, "radius_px": 8.0, "strength": 2.0, "steady": 1.0});
    let mut first = filter(KIND, steadied.clone());
    let at_once = glow(&apply_at(&mut opened, &mut first, &column, 10.0));
    assert!(
        at_once.abs_diff(full) <= 2,
        "its first frame: {at_once} of {full}"
    );
    let mut gapped = filter(KIND, steadied);
    apply_at(&mut opened, &mut gapped, &dark, 10.0);
    let next = glow(&apply_at(&mut opened, &mut gapped, &column, 10.04));
    let later = glow(&apply_at(&mut opened, &mut gapped, &dark, 10.08));
    assert!(
        next < full / 2,
        "the next frame still rises: {next} of {full}"
    );
    assert_eq!(later, 0);
    let after_gap = glow(&apply_at(&mut opened, &mut gapped, &column, 12.0));
    assert!(
        after_gap.abs_diff(full) <= 2,
        "after a gap: {after_gap} of {full}"
    );
}
