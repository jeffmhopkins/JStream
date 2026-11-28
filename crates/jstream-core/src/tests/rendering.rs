//! The 3D rendering switches (ADR-0170 decision 1): `studio.set_rendering` changes the
//! switches it names, `studio.get` reports them, and the host's file keeps them.

use super::{block_on, connected};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Action, Call, CallResult, Query, QueryResult, RenderFeatures, RenderFeaturesChange,
};

fn rendering(control: &dyn Control) -> Option<RenderFeatures> {
    let response = block_on(control.call(Call::Query {
        query: Query::StudioGet,
    }))
    .expect("studio.get answers");
    match response.result {
        CallResult::Query {
            result: QueryResult::StudioGet { rendering, .. },
        } => rendering,
        other => panic!("studio.get answered {other:?}"),
    }
}

fn set(control: &dyn Control, change: RenderFeaturesChange) {
    block_on(control.call(Call::Action {
        action: Action::StudioSetRendering { change },
    }))
    .expect("studio.set_rendering applies");
}

#[test]
fn the_switches_are_set_one_at_a_time_and_kept_in_their_file() {
    let dir = std::env::temp_dir().join(format!("jstream-rendering-engine-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("rendering.json");
    let _ = std::fs::remove_file(&file);

    let engine = Engine::new()
        .with_cpu_compositor()
        .with_rendering_file(&file);
    let control = connected(&engine);
    assert_eq!(
        rendering(&control),
        Some(RenderFeatures::DEFAULT),
        "the defaults"
    );
    set(
        &control,
        RenderFeaturesChange {
            shadows: Some(false),
            ..RenderFeaturesChange::default()
        },
    );
    set(
        &control,
        RenderFeaturesChange {
            floor_reflections: Some(false),
            ..RenderFeaturesChange::default()
        },
    );
    let off = RenderFeatures {
        shadows: false,
        floor_reflections: false,
        ..RenderFeatures::DEFAULT
    };
    assert_eq!(rendering(&control), Some(off), "each change keeps the rest");
    drop(control);
    drop(engine);

    let engine = Engine::new()
        .with_cpu_compositor()
        .with_rendering_file(&file);
    let control = connected(&engine);
    assert_eq!(rendering(&control), Some(off), "the file kept them");
    drop(control);
    drop(engine);
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

/// The probes' resolution cap (ADR-0170 decision 3) is one of the face sizes: another is
/// refused and changes nothing.
#[test]
fn a_probe_resolution_cap_is_one_of_the_face_sizes() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    set(
        &control,
        RenderFeaturesChange {
            max_probe_resolution: Some(256),
            ..RenderFeaturesChange::default()
        },
    );
    let capped = RenderFeatures {
        max_probe_resolution: 256,
        ..RenderFeatures::DEFAULT
    };
    assert_eq!(rendering(&control), Some(capped));
    let refused = block_on(control.call(Call::Action {
        action: Action::StudioSetRendering {
            change: RenderFeaturesChange {
                max_probe_resolution: Some(300),
                reflection_probes: Some(false),
                ..RenderFeaturesChange::default()
            },
        },
    }));
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("max_probe_resolution")),
        "{refused:?}"
    );
    assert_eq!(rendering(&control), Some(capped), "nothing changed");
}

/// The steps a screen-space reflection's ray takes (ADR-0170 decision 4) are one of
/// the counts: another is refused and changes nothing.
#[test]
fn the_reflection_steps_are_one_of_the_counts() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    set(
        &control,
        RenderFeaturesChange {
            screen_space_steps: Some(64),
            screen_space_reflections: Some(false),
            ..RenderFeaturesChange::default()
        },
    );
    let set_to = RenderFeatures {
        screen_space_steps: 64,
        screen_space_reflections: false,
        ..RenderFeatures::ALL
    };
    assert_eq!(rendering(&control), Some(set_to));
    let refused = block_on(control.call(Call::Action {
        action: Action::StudioSetRendering {
            change: RenderFeaturesChange {
                screen_space_steps: Some(20),
                screen_space_reflections: Some(true),
                ..RenderFeaturesChange::default()
            },
        },
    }));
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("screen_space_steps")),
        "{refused:?}"
    );
    assert_eq!(rendering(&control), Some(set_to), "nothing changed");
}

/// How many pixels 3D models are drawn with (ADR-0197) is the engine's choice, 0, or a
/// whole percentage from 50 to 100 (since 0.194): another is refused and changes nothing.
#[test]
fn the_model_resolution_is_the_engines_choice_or_a_percentage() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    assert_eq!(
        rendering(&control).map(|now| now.model_resolution),
        Some(0),
        "the engine chooses until it is set"
    );
    set(
        &control,
        RenderFeaturesChange {
            model_resolution: Some(75),
            ..RenderFeaturesChange::default()
        },
    );
    assert_eq!(
        rendering(&control).map(|now| now.model_resolution),
        Some(75)
    );
    set(
        &control,
        RenderFeaturesChange {
            model_resolution: Some(92),
            ..RenderFeaturesChange::default()
        },
    );
    let set_to = rendering(&control).expect("reported");
    assert_eq!(set_to.model_resolution, 92, "any whole percentage");
    let refused = block_on(control.call(Call::Action {
        action: Action::StudioSetRendering {
            change: RenderFeaturesChange {
                model_resolution: Some(40),
                shadows: Some(false),
                ..RenderFeaturesChange::default()
            },
        },
    }));
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("model_resolution")),
        "{refused:?}"
    );
    assert_eq!(rendering(&control), Some(set_to), "nothing changed");
}

#[test]
fn the_smallest_model_resolution_is_a_percentage_from_50_to_100() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    assert_eq!(
        rendering(&control).map(|now| now.min_model_resolution),
        Some(50),
        "every size until it is set"
    );
    set(
        &control,
        RenderFeaturesChange {
            min_model_resolution: Some(90),
            ..RenderFeaturesChange::default()
        },
    );
    let set_to = rendering(&control).expect("reported");
    assert_eq!(set_to.min_model_resolution, 90);
    for refused in [49, 101] {
        let refused = block_on(control.call(Call::Action {
            action: Action::StudioSetRendering {
                change: RenderFeaturesChange {
                    min_model_resolution: Some(refused),
                    shadows: Some(false),
                    ..RenderFeaturesChange::default()
                },
            },
        }));
        assert!(
            matches!(&refused, Err(error) if error.to_string().contains("min_model_resolution")),
            "{refused:?}"
        );
    }
    assert_eq!(rendering(&control), Some(set_to), "nothing changed");
}

/// ADR-0242 decision 2: models are drawn with 4 samples until it is set, and only a count
/// of `MODEL_ANTIALIASING` is taken.
#[test]
fn the_model_antialiasing_is_one_of_the_counts() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    assert_eq!(
        rendering(&control).map(|now| now.model_antialiasing),
        Some(4),
        "4x until it is set"
    );
    set(
        &control,
        RenderFeaturesChange {
            model_antialiasing: Some(1),
            ..RenderFeaturesChange::default()
        },
    );
    let set_to = rendering(&control).expect("reported");
    assert_eq!(set_to.model_antialiasing, 1);
    for refused in [0, 3, 16] {
        let refused = block_on(control.call(Call::Action {
            action: Action::StudioSetRendering {
                change: RenderFeaturesChange {
                    model_antialiasing: Some(refused),
                    shadows: Some(false),
                    ..RenderFeaturesChange::default()
                },
            },
        }));
        assert!(
            matches!(&refused, Err(error) if error.to_string().contains("model_antialiasing")),
            "{refused:?}"
        );
    }
    assert_eq!(rendering(&control), Some(set_to), "nothing changed");
}

/// The 3D model limits read as the limits fixed before them until set, take any of their
/// choices, refuse anything else naming the field, and become the limits the model
/// sources load files under.
#[test]
fn the_model_limits_are_one_of_their_choices() {
    let engine = Engine::new().with_cpu_compositor();
    let control = connected(&engine);
    let before = rendering(&control).expect("reported");
    assert_eq!(
        crate::live::model_limits(before),
        jstream_media::model::ModelLimits::DEFAULT,
        "the limits a loader had before they were settings"
    );
    set(
        &control,
        RenderFeaturesChange {
            model_max_mib: Some(8192),
            model_max_triangles: Some(20_000_000),
            model_max_textures: Some(512),
            model_max_texture_side: Some(16_384),
            ..RenderFeaturesChange::default()
        },
    );
    let set_to = rendering(&control).expect("reported");
    let limits = crate::live::model_limits(set_to);
    assert_eq!(limits.bytes, 8 << 30);
    assert_eq!(limits.triangles, 20_000_000);
    assert_eq!(limits.textures, 512);
    assert_eq!(limits.texture_side, 16_384);
    assert_eq!(
        limits,
        limits.capped(),
        "every choice is within the ceilings"
    );
    for (field, change) in [
        (
            "model_max_mib",
            RenderFeaturesChange {
                model_max_mib: Some(100),
                ..RenderFeaturesChange::default()
            },
        ),
        (
            "model_max_triangles",
            RenderFeaturesChange {
                model_max_triangles: Some(0),
                ..RenderFeaturesChange::default()
            },
        ),
        (
            "model_max_textures",
            RenderFeaturesChange {
                model_max_textures: Some(1000),
                ..RenderFeaturesChange::default()
            },
        ),
        (
            "model_max_texture_side",
            RenderFeaturesChange {
                model_max_texture_side: Some(32_768),
                ..RenderFeaturesChange::default()
            },
        ),
    ] {
        let refused = block_on(control.call(Call::Action {
            action: Action::StudioSetRendering {
                change: RenderFeaturesChange {
                    shadows: Some(false),
                    ..change
                },
            },
        }));
        assert!(
            matches!(&refused, Err(error) if error.to_string().contains(field)),
            "{refused:?}"
        );
    }
    assert_eq!(rendering(&control), Some(set_to), "nothing changed");
}
