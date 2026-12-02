use super::*;

const ID: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn trs(translation: [f64; 3]) -> Rest {
    Rest::Trs {
        translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    }
}

fn root() -> RigNode {
    RigNode {
        parent: None,
        rest: trs([0.0; 3]),
    }
}

fn slot(node: usize) -> Slot {
    Slot {
        node,
        inverse_bind: ID,
    }
}

fn clip(channels: Vec<Channel>) -> Clip {
    Clip {
        name: "walk".into(),
        channels,
        duration: 0.0,
    }
}

fn channel(path: Path, interpolation: Interpolation, times: &[f32], values: &[f32]) -> Channel {
    Channel {
        node: 0,
        path,
        interpolation,
        times: times.to_vec(),
        values: values.to_vec(),
    }
}

fn close(a: [f32; 3], b: [f32; 3]) {
    for i in 0..3 {
        assert!((a[i] - b[i]).abs() < 1e-5, "{a:?} != {b:?}");
    }
}

/// Where the origin goes under a slot's matrix.
fn origin(m: &Mat4) -> [f32; 3] {
    skin(
        std::slice::from_ref(m),
        [0; 4],
        [1.0, 0.0, 0.0, 0.0],
        [0.0; 3],
    )
}

#[test]
fn a_linear_translation_is_halfway_at_half_time_and_flipped_to_y_down() {
    let move_up = channel(
        Path::Translation,
        Interpolation::Linear,
        &[0.0, 2.0],
        &[0.0, 0.0, 0.0, 4.0, 2.0, 0.0],
    );
    let rig = Rig::new(vec![root()], vec![slot(0)], vec![clip(vec![move_up])]).unwrap();
    assert_eq!(rig.clips()[0].duration, 2.0);
    // glTF's y up is the scene's y down.
    close(origin(&rig.pose(0, 1.0)[0]), [2.0, -1.0, 0.0]);
    // Before the first key and after the last, the ends hold.
    close(origin(&rig.pose(0, -1.0)[0]), [0.0, 0.0, 0.0]);
    close(origin(&rig.pose(0, 9.0)[0]), [4.0, -2.0, 0.0]);
    close(origin(&rig.rest()[0]), [0.0, 0.0, 0.0]);
}

#[test]
fn a_step_holds_each_key_until_the_next() {
    let jump = channel(
        Path::Translation,
        Interpolation::Step,
        &[0.0, 1.0],
        &[0.0, 0.0, 0.0, 3.0, 0.0, 0.0],
    );
    let rig = Rig::new(vec![root()], vec![slot(0)], vec![clip(vec![jump])]).unwrap();
    close(origin(&rig.pose(0, 0.99)[0]), [0.0, 0.0, 0.0]);
    close(origin(&rig.pose(0, 1.0)[0]), [3.0, 0.0, 0.0]);
}

#[test]
fn a_rotation_slerps_the_short_way() {
    // A quarter turn about z, from none.
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let turn = channel(
        Path::Rotation,
        Interpolation::Linear,
        &[0.0, 1.0],
        &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, h, h],
    );
    let rig = Rig::new(vec![root()], vec![slot(0)], vec![clip(vec![turn])]).unwrap();
    let m = rig.pose(0, 0.5)[0];
    let x = skin(&[m], [0; 4], [1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
    // An eighth of a turn about z takes x to (cos 45°, sin 45°) in glTF, y flipped.
    close(x, [h, -h, 0.0]);
}

#[test]
fn a_cubic_spline_with_flat_tangents_eases_through_the_middle() {
    let ease = channel(
        Path::Translation,
        Interpolation::CubicSpline,
        &[0.0, 1.0],
        // in-tangent, value, out-tangent for each key.
        &[
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0,
            0.0,
        ],
    );
    let rig = Rig::new(vec![root()], vec![slot(0)], vec![clip(vec![ease])]).unwrap();
    close(origin(&rig.pose(0, 0.5)[0]), [1.0, 0.0, 0.0]);
    // Slower than linear near the start.
    assert!(origin(&rig.pose(0, 0.25)[0])[0] < 0.5);
}

#[test]
fn a_child_moves_with_its_parent_and_a_skin_slot_is_its_bind_offset() {
    let nodes = vec![
        root(),
        RigNode {
            parent: Some(0),
            rest: trs([0.0, 1.0, 0.0]),
        },
    ];
    // The joint's inverse bind undoes its rest place, so at rest its slot is the identity.
    let mut undo = ID;
    undo[13] = -1.0;
    let slots = vec![
        slot(1),
        Slot {
            node: 1,
            inverse_bind: undo,
        },
    ];
    let slide = channel(
        Path::Translation,
        Interpolation::Linear,
        &[0.0, 1.0],
        &[0.0, 0.0, 0.0, 5.0, 0.0, 0.0],
    );
    let rig = Rig::new(nodes, slots, vec![clip(vec![slide])]).unwrap();
    let rest = rig.rest();
    close(origin(&rest[0]), [0.0, -1.0, 0.0]);
    close(origin(&rest[1]), [0.0, 0.0, 0.0]);
    let posed = rig.pose(0, 1.0);
    close(origin(&posed[0]), [5.0, -1.0, 0.0]);
    close(origin(&posed[1]), [5.0, 0.0, 0.0]);
    // Two joints half each land halfway.
    let half = skin(&posed, [0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0], [0.0; 3]);
    close(half, [5.0, -0.5, 0.0]);
    // No weight leaves a vertex where it is.
    close(
        skin(&posed, [0; 4], [0.0; 4], [1.0, 2.0, 3.0]),
        [1.0, 2.0, 3.0],
    );
}

#[test]
fn a_rig_refuses_a_parent_after_its_child_and_keys_that_do_not_match() {
    let late = vec![
        RigNode {
            parent: Some(1),
            rest: trs([0.0; 3]),
        },
        root(),
    ];
    assert_eq!(
        Rig::new(late, vec![], vec![]),
        Err(RigError::Parent { node: 0, parent: 1 })
    );
    let short = channel(
        Path::Translation,
        Interpolation::Linear,
        &[0.0, 1.0],
        &[0.0; 3],
    );
    assert!(matches!(
        Rig::new(vec![root()], vec![slot(0)], vec![clip(vec![short])]),
        Err(RigError::Keys { channel: 0, .. })
    ));
    let backwards = channel(Path::Scale, Interpolation::Step, &[1.0, 0.0], &[1.0; 6]);
    assert!(Rig::new(vec![root()], vec![slot(0)], vec![clip(vec![backwards])]).is_err());
    assert!(matches!(
        Rig::new(vec![root()], vec![slot(3)], vec![]),
        Err(RigError::Node { node: 3, .. })
    ));
}

fn weights_on(node: usize, rest: &[f32]) -> MorphWeights {
    MorphWeights {
        node,
        rest: rest.to_vec(),
    }
}

/// ADR-0278: a rig's morph weights follow its slots in the palette, sixteen to a
/// matrix, at their rest values until a clip's weights channel moves them, one value a
/// target each key.
#[test]
fn morph_weights_follow_the_slots_and_a_clip_moves_them() {
    let blink = Channel {
        node: 0,
        path: Path::Weights,
        interpolation: Interpolation::Linear,
        times: vec![0.0, 2.0],
        values: vec![0.0, 1.0, 1.0, 0.0],
    };
    let rig = Rig::with_morphs(
        vec![root()],
        vec![slot(0)],
        vec![weights_on(0, &[0.25, 0.5])],
        vec![clip(vec![blink])],
    )
    .unwrap();
    assert_eq!(rig.slots(), 1);
    assert_eq!(rig.palette_len(), 2);
    assert_eq!(rig.weight_count(), 2);
    assert_eq!(rig.weight_base(0), Some(16));
    assert_eq!(rig.weight_base(1), None);
    assert_eq!(rig.clips()[0].duration, 2.0);
    let rest = rig.rest();
    assert_eq!(rest.len(), 2);
    assert_eq!((weight(&rest, 16), weight(&rest, 17)), (0.25, 0.5));
    let mid = rig.pose(0, 1.0);
    assert_eq!((weight(&mid, 16), weight(&mid, 17)), (0.5, 0.5));
    let end = rig.pose(0, 2.0);
    assert_eq!((weight(&end, 16), weight(&end, 17)), (1.0, 0.0));
    // The slot itself is untouched, and past the palette a weight is 0.
    close(origin(&end[0]), [0.0; 3]);
    assert_eq!(weight(&end, 99), 0.0);
}

/// A cubic spline of weights holds a tangent, a value and a tangent a target each key,
/// and a step holds each key.
#[test]
fn morph_weights_step_and_spline_like_any_channel() {
    let step = Channel {
        node: 0,
        path: Path::Weights,
        interpolation: Interpolation::Step,
        times: vec![0.0, 1.0],
        values: vec![0.2, 0.8],
    };
    let spline = Channel {
        node: 0,
        path: Path::Weights,
        interpolation: Interpolation::CubicSpline,
        times: vec![0.0, 1.0],
        values: vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    };
    let rig = Rig::with_morphs(
        vec![root()],
        vec![slot(0)],
        vec![weights_on(0, &[0.0])],
        vec![clip(vec![step]), clip(vec![spline])],
    )
    .unwrap();
    assert_eq!(weight(&rig.pose(0, 0.9), 16), 0.2);
    // Flat tangents: the smoothstep, a half at half time.
    assert!((weight(&rig.pose(1, 0.5), 16) - 0.5).abs() < 1e-6);
}

/// A weights channel on a node with no weights, keys of another width, a second set on
/// one node, a weight that isn't finite and too many targets are each refused.
#[test]
fn morph_weights_that_dont_fit_are_refused() {
    let channel = |values: Vec<f32>| Channel {
        node: 0,
        path: Path::Weights,
        interpolation: Interpolation::Linear,
        times: vec![0.0],
        values,
    };
    let build = |morphs: Vec<MorphWeights>, values: Vec<f32>| {
        Rig::with_morphs(
            vec![root()],
            vec![slot(0)],
            morphs,
            vec![clip(vec![channel(values)])],
        )
    };
    assert!(matches!(
        build(vec![], vec![1.0]),
        Err(RigError::Weights { node: 0, .. })
    ));
    assert!(matches!(
        build(vec![weights_on(0, &[0.0, 0.0])], vec![1.0]),
        Err(RigError::Keys { .. })
    ));
    assert!(matches!(
        build(
            vec![weights_on(0, &[0.0]), weights_on(0, &[0.0])],
            vec![1.0]
        ),
        Err(RigError::Weights { node: 0, .. })
    ));
    assert!(matches!(
        build(vec![weights_on(0, &[f32::NAN])], vec![1.0]),
        Err(RigError::Weights { node: 0, .. })
    ));
    assert!(matches!(
        build(
            vec![weights_on(0, &[0.0; MAX_MORPH_TARGETS + 1])],
            vec![0.0; MAX_MORPH_TARGETS + 1]
        ),
        Err(RigError::TooLarge { .. })
    ));
}

/// #2054: posing into kept buffers gives what a fresh pose gives, for every kind of
/// channel and a clip out of range, and once they have grown to the rig a pose writes
/// into the same palette without growing it again.
#[test]
fn a_pose_into_kept_buffers_is_a_fresh_pose_and_grows_nothing() {
    let (s, c) = (0.5f32).sin_cos();
    let turn = Channel {
        node: 1,
        ..channel(
            Path::Rotation,
            Interpolation::Linear,
            &[0.0, 2.0],
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, s, c],
        )
    };
    let slide = channel(
        Path::Translation,
        Interpolation::CubicSpline,
        &[0.0, 2.0],
        &[
            0.0, 0.0, 0.0, 1.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0,
            0.0,
        ],
    );
    let swell = Channel {
        node: 1,
        ..channel(
            Path::Weights,
            Interpolation::Linear,
            &[0.0, 2.0],
            &[0.0, 1.0, 1.0, 0.0],
        )
    };
    let rig = Rig::with_morphs(
        vec![
            root(),
            RigNode {
                parent: Some(0),
                rest: trs([0.0, 1.0, 0.0]),
            },
        ],
        vec![slot(0), slot(1)],
        vec![weights_on(1, &[0.0, 0.0])],
        vec![clip(vec![turn, slide, swell]), clip(vec![])],
    )
    .unwrap();
    let (mut posing, mut out) = (Posing::default(), Vec::new());
    for (clip, seconds) in [(0, 0.5), (0, 1.5), (1, 0.0), (7, 1.0), (0, 3.0)] {
        rig.pose_into(clip, seconds, &mut posing, &mut out);
        assert_eq!(out, rig.pose(clip, seconds), "clip {clip} at {seconds}");
    }
    let at = out.as_ptr();
    for seconds in [0.1, 0.7, 1.9] {
        rig.pose_into(0, seconds, &mut posing, &mut out);
        assert_eq!(out.as_ptr(), at);
    }
}
