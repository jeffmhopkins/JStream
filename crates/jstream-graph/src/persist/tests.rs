//! The collection file: the v1 fixture, round trips, migrations and refused files.

use super::{LoadError, Migration, SCHEMA_VERSION, migrate_with};
use crate::Graph;
use jstream_protocol::{
    Action, BlendMode, Blending, BusId, Chord, Edit, EncoderProfile, EncoderProfileId, FilterChain,
    FilterId, FilterOwner, FolderId, ItemId, KindCategory, KindDescriptor, LabelId, OutputId,
    OutputKind, ParamDescriptor, ParamType, ProtocolError, RecordContainer, Rev, SceneId,
    SceneMeta, SceneOptions, SceneRole, SourceId, SourceKind, SourceMeta, parity,
};
use serde_json::{Value, json};

/// A collection file at schema version 1. It must keep loading for as long as version 1
/// is supported (R-API-003): when the schema changes, this file stays as it is, a
/// migration upgrades it, and a fixture of the new version is added beside it.
const V1: &str = include_str!("fixtures/v1.json");

/// A collection file at schema version 2: version 1 with scene filters and item effects
/// (ADR-0065). It must keep loading as version 1 must.
const V2: &str = include_str!("fixtures/v2.json");

/// A collection file at schema version 3: version 2 with a keyframe scene that
/// overrides an item's effects (ADR-0088). It must keep loading as version 1 must.
const V3: &str = include_str!("fixtures/v3.json");

/// A collection file at schema version 4: version 3 with an item's motion modifiers and
/// a keyframe scene's override of them (ADR-0099). It must keep loading as version 1
/// must.
const V4: &str = include_str!("fixtures/v4.json");

/// A collection file at schema version 5: version 4 with a camera on scene `a`, its
/// camera motion and a follow camera on a display capture (ADR-0113). It must keep
/// loading as version 1 must.
const V5: &str = include_str!("fixtures/v5.json");

/// A collection file at schema version 6: version 5 with a timeline in scene `a` and a
/// hotkey that plays it (ADR-0115). It must keep loading as version 1 must.
const V6: &str = include_str!("fixtures/v6.json");

/// A collection file at schema version 7: version 6 with its follow camera saved as a
/// `follow_pointer` effect on the screen item (ADR-0120). It must keep loading as version
/// 1 must.
const V7: &str = include_str!("fixtures/v7.json");

/// A collection file at schema version 8: version 7, whose `browser` sources (it has
/// none) would carry a checkbox per kind of page data (ADR-0124). It must keep loading
/// as version 1 must.
const V8: &str = include_str!("fixtures/v8.json");

/// A collection file at schema version 9: version 8 with two controller bindings
/// (ADR-0122). It must keep loading as version 1 must.
const V9: &str = include_str!("fixtures/v9.json");

/// A collection file at schema version 10: version 9 with keyframe scene
/// `k`'s timing for item `i3` in transitions into it (ADR-0129). It must keep loading as
/// version 1 must.
const V10: &str = include_str!("fixtures/v10.json");

/// A collection file at schema version 11: version 10 with a label on its hotkey `F6`
/// and its timeline `t_intro` (ADR-0133). It must keep loading as version 1 must.
const V11: &str = include_str!("fixtures/v11.json");

/// A collection file at schema version 12: version 11 with the project's blending
/// space, `linear` because its items use the linear modes (ADR-0126). It must keep
/// loading as version 1 must.
const V12: &str = include_str!("fixtures/v12.json");

/// A collection file at schema version 13: version 12 with a motion modifier on `i4`
/// that drives its `edge` effect's `width` (ADR-0138). It must keep loading as version 1
/// must.
const V13: &str = include_str!("fixtures/v13.json");

/// A collection file at schema version 14: version 13 with PTZ shots on scene `a` and
/// its keyframe scene `k` (ADR-0146). It must keep loading as version 1 must.
const V14: &str = include_str!("fixtures/v14.json");

/// A collection file at schema version 15: version 14 with scene `b` kept warm (ADR-0117
/// §7). It must keep loading as version 1 must.
const V15: &str = include_str!("fixtures/v15.json");

/// A collection file at schema version 16: version 15 with group `b` sharing scene `a`'s
/// 3D space and `a`'s camera riding with it (ADR-0164). It must keep loading as version
/// 1 must.
const V16: &str = include_str!("fixtures/v16.json");

/// A collection file at schema version 17: version 16 with a motion modifier on `i4`
/// that drives a material's glow on its source (ADR-0171). It must keep loading as
/// version 1 must.
const V17: &str = include_str!("fixtures/v17.json");

/// A collection file at schema version 18: version 17 with scene `a`'s surfaces
/// reflecting each other (ADR-0170 decision 2). It must keep loading as version 1 must.
const V18: &str = include_str!("fixtures/v18.json");

/// A collection file at schema version 19: version 18 with a value binding of a
/// controller to the master's fader (ADR-0178). It must keep loading as version 1 must.
const V19: &str = include_str!("fixtures/v19.json");

/// A collection file at schema version 20: version 19 with a channel a controller drives
/// and the master fader's binding scaled by it (ADR-0183). It must keep loading as
/// version 1 must.
const V20: &str = include_str!("fixtures/v20.json");

/// A collection file at schema version 21: version 20 with a sequence on scene `a`, a
/// timeline with a lane on `power` that scene `a` going on program starts and `power`
/// falling stops (ADR-0184). It must keep loading as version 1 must.
const V21: &str = include_str!("fixtures/v21.json");

/// A collection file at schema version 22: version 21 with a show that plays scene `a`
/// then `b` with a pausing bookmark and a cue playing the sequence, a hotkey bound to
/// its `show.go_to`, and scene `b` marked as the show scene (ADR-0210). It must keep
/// loading as version 1 must.
const V22: &str = include_str!("fixtures/v22.json");

/// A collection file at schema version 23: version 22 with scene `a`'s own folders
/// (ADR-0222), `looks` and `intro` inside it, keyframe `k` filed in `intro` and the
/// sequence `power_up` in `looks`, and a scene-list folder `shows` after them in folder
/// order. It must keep loading as version 1 must.
const V23: &str = include_str!("fixtures/v23.json");

/// A collection file at schema version 24: version 23 with the recording output `rec`
/// recording into its file's folder, `/home/me/Videos` (ADR-0262), as every older
/// fixture's `rec` loads. It must keep loading as version 1 must.
const V24: &str = include_str!("fixtures/v24.json");

/// A collection file at schema version 25: version 24, whose audio-only sources
/// (`desk`, `mic`) keep it from gaining the default audio (ADR-0276). It must keep
/// loading as version 1 must.
const V25: &str = include_str!("fixtures/v25.json");

/// A collection file at schema version 26: version 25, with no scene drawn at a
/// resolution of its own (ADR-0298). It must keep loading as version 1 must.
const V26: &str = include_str!("fixtures/v26.json");

/// A collection file at schema version 27, the current one: version 26, with no scene
/// of a size of its own (ADR-0306).
const V27: &str = include_str!("fixtures/v27.json");

/// The parity fixture's `webcam`, the follow camera's `follow_pointer` (ADR-0120),
/// `audio_input`, the default microphone's kind (ADR-0276), and `color`, whose `follow`
/// parameter refers to another source.
fn kinds() -> Vec<KindDescriptor> {
    let mut kinds = parity::kinds();
    kinds.push(jstream_protocol::follow_pointer_descriptor());
    kinds.push(KindDescriptor {
        kind_id: "audio_input".into(),
        category: KindCategory::Source,
        name: "Audio input".into(),
        version: 1,
        video: false,
        audio: true,
        max_outset_px: None,
        params: vec![],
    });
    kinds.push(KindDescriptor {
        kind_id: "color".into(),
        category: KindCategory::Source,
        name: "Colour".into(),
        version: 2,
        video: true,
        audio: false,
        max_outset_px: None,
        params: vec![
            ParamDescriptor {
                warning: None,
                id: "color".into(),
                ty: ParamType::Color { alpha: true },
                default: json!("#000000ff"),
                label: "Colour".into(),
                description: None,
                group: None,
                advanced: false,
                visible_if: None,
                live: true,
            },
            ParamDescriptor {
                warning: None,
                id: "follow".into(),
                ty: ParamType::Source { media: None },
                default: Value::Null,
                label: "Follow".into(),
                description: None,
                group: None,
                advanced: false,
                visible_if: None,
                live: true,
            },
        ],
    });
    kinds.push(KindDescriptor {
        kind_id: "scope".into(),
        category: KindCategory::Source,
        name: "Scope".into(),
        version: 1,
        video: true,
        audio: false,
        max_outset_px: None,
        params: vec![ParamDescriptor {
            warning: None,
            id: "audio".into(),
            ty: ParamType::Bus,
            default: Value::Null,
            label: "Audio".into(),
            description: None,
            group: None,
            advanced: false,
            visible_if: None,
            live: false,
        }],
    });
    kinds.push(KindDescriptor {
        kind_id: "frame".into(),
        category: KindCategory::VideoFilter,
        name: "Frame".into(),
        version: 1,
        video: true,
        audio: false,
        max_outset_px: Some(4),
        params: vec![ParamDescriptor {
            warning: None,
            id: "tint".into(),
            ty: ParamType::Source { media: None },
            default: Value::Null,
            label: "Tint".into(),
            description: None,
            group: None,
            advanced: false,
            visible_if: None,
            live: false,
        }],
    });
    kinds
}

/// A `frame` filter tinted by source `z_base`, which sorts after every scene and item
/// that holds one, so a load must add filters after every source.
fn frame(owner: FilterOwner, id: &str, enabled: Option<bool>) -> Edit {
    Edit::FilterAdd {
        owner,
        chain: FilterChain::Video,
        filter_id: FilterId::new(id),
        kind: "frame".into(),
        settings: [("tint", json!({"type": "source", "source_id": "z_base"}))]
            .into_iter()
            .collect(),
        enabled,
        index: None,
    }
}

/// The v1 fixture's collection, plus a disabled scene filter on scene `a` and an effect
/// on item `i4` (ADR-0065), in one more batch: rev 3.
fn v2_graph() -> Graph {
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[
            frame(
                FilterOwner::Scene {
                    scene_id: SceneId::new("a"),
                },
                "grade",
                Some(false),
            ),
            frame(
                FilterOwner::Item {
                    item_id: ItemId::new("i4"),
                },
                "edge",
                None,
            ),
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v2 fixture's collection, plus keyframe scene `k` of `a`, which overrides item
/// `i3`'s opacity and its effects with a `frame` tinted by `z_base` (ADR-0088), in one
/// more batch: rev 4.
fn v3_graph() -> Graph {
    let mut graph = v2_graph();
    let applied = graph.apply(
        &[
            Edit::SceneCreateVariant {
                scene_id: SceneId::new("k"),
                variant_of: SceneId::new("a"),
                name: "A, close".into(),
            },
            Edit::ItemSetOpacity {
                item_id: ItemId::new("i3"),
                scene_id: Some(SceneId::new("k")),
                opacity: jstream_protocol::Finite32::new(0.75).expect("finite"),
            },
            Edit::ItemSetEffects {
                scene_id: SceneId::new("k"),
                item_id: ItemId::new("i3"),
                effects: vec![jstream_protocol::FilterInfo {
                    filter_id: FilterId::new("close"),
                    kind: "frame".into(),
                    enabled: false,
                    settings: [("tint", json!({"type": "source", "source_id": "z_base"}))]
                        .into_iter()
                        .collect(),
                }],
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v3 fixture's collection, plus a sway on group item `i4` and keyframe scene `k`'s
/// own motion for item `i3` (ADR-0099), in one more batch: rev 5.
fn v4_graph() -> Graph {
    use jstream_protocol::{
        Finite32, MotionClock, MotionKind, MotionModifier, MotionProperty, MotionShape,
    };
    let f = |v: f32| Finite32::new(v).expect("finite");
    let mut graph = v3_graph();
    let applied = graph.apply(
        &[
            Edit::ItemSetMotion {
                item_id: ItemId::new("i4"),
                scene_id: None,
                motion: vec![
                    MotionModifier {
                        mode: jstream_protocol::MappingMode::Add,
                        modifier_id: "sway".into(),
                        property: MotionProperty::X,
                        effect: None,
                        source: None,
                        kind: MotionKind::Wiggle {
                            amplitude: f(3.0),
                            frequency_hz: f(0.5),
                            seed: 4,
                            octaves: 2,
                        },
                        clock: MotionClock::Engine,
                        enabled: true,
                        amount: None,
                    },
                    MotionModifier {
                        mode: jstream_protocol::MappingMode::Add,
                        modifier_id: "roll".into(),
                        property: MotionProperty::Rotation,
                        effect: None,
                        source: None,
                        kind: MotionKind::Oscillate {
                            shape: MotionShape::Sine,
                            amplitude: f(0.1),
                            period_ms: 4000,
                            phase: f(0.0),
                        },
                        clock: MotionClock::Shown,
                        enabled: false,
                        amount: None,
                    },
                ],
            },
            Edit::ItemSetMotion {
                item_id: ItemId::new("i3"),
                scene_id: Some(SceneId::new("k")),
                motion: vec![MotionModifier {
                    mode: jstream_protocol::MappingMode::Add,
                    modifier_id: "scroll".into(),
                    property: MotionProperty::CropLeft,
                    effect: None,
                    source: None,
                    kind: MotionKind::Drift {
                        rate_per_s: f(-8.0),
                        wrap: Some(f(64.0)),
                    },
                    clock: MotionClock::Engine,
                    enabled: true,
                    amount: None,
                }],
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v4 fixture's collection, plus display capture `screen` placed in scene `a` as
/// item `i_screen`, a framing camera on `a`, a handheld sway on that camera and a follow
/// camera on `i_screen` (ADR-0113), in one more batch: rev 6.
fn v5_graph() -> Graph {
    use jstream_protocol::{
        CameraFollow, CameraMotionModifier, CameraProperty, Finite32, MotionClock, MotionKind,
        SceneCamera,
    };
    let f = |v: f32| Finite32::new(v).expect("finite");
    let mut graph = v4_graph();
    let canvas = graph.state().canvas();
    let applied = graph.apply(
        &[
            Edit::ItemAdd {
                scene_id: SceneId::new("a"),
                item_id: ItemId::new("i_screen"),
                source_id: SourceId::new("screen"),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
            Edit::SceneSetCamera {
                scene_id: SceneId::new("a"),
                camera: Some(SceneCamera::framing(canvas)),
            },
            Edit::SceneSetCameraMotion {
                scene_id: SceneId::new("a"),
                motion: vec![CameraMotionModifier {
                    mode: jstream_protocol::MappingMode::Add,
                    modifier_id: "handheld".into(),
                    property: CameraProperty::PositionX,
                    kind: MotionKind::Wiggle {
                        amplitude: f(4.0),
                        frequency_hz: f(0.3),
                        seed: 7,
                        octaves: 2,
                    },
                    clock: MotionClock::Engine,
                    enabled: true,
                    amount: None,
                }],
            },
            Edit::SceneSetCameraFollow {
                scene_id: SceneId::new("a"),
                follow: Some(CameraFollow {
                    zoom: f(1.5),
                    ..CameraFollow::of(ItemId::new("i_screen"))
                }),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v5 fixture's collection, plus timeline `t_intro` in scene `a`, which switches to
/// scene `b`, shows an item and plays itself from a range, and hotkey `F6` that plays it
/// (ADR-0115), in one more batch: rev 7.
fn v6_graph() -> Graph {
    use jstream_protocol::{Action, Chord, TimelineCue, TimelineId, TimelineInfo, TimelineLoop};
    let mut graph = v5_graph();
    let applied = graph.apply(
        &[
            Edit::TimelineSet {
                scene_id: SceneId::new("a"),
                timeline: TimelineInfo {
                    folder: None,
                    lanes: Vec::new(),
                    starts: Vec::new(),
                    stops: Vec::new(),
                    labels: Vec::new(),
                    timeline_id: TimelineId::new("t_intro"),
                    name: "Intro".into(),
                    duration_ms: 3000,
                    looping: TimelineLoop::Range {
                        from_ms: 1000,
                        to_ms: 3000,
                    },
                    cues: vec![
                        TimelineCue::new(
                            0,
                            &Action::SceneSwitch {
                                scene_id: SceneId::new("b"),
                                preset_id: None,
                                via: Vec::new(),
                            },
                        ),
                        TimelineCue::new(
                            1500,
                            &Action::ItemShow {
                                item_id: ItemId::new("i_screen"),
                                scene_id: None,
                            },
                        ),
                    ],
                },
            },
            Edit::HotkeySet {
                chord: Chord::new("F6"),
                action: Action::TimelinePlay {
                    delay_ms: None,
                    timeline_id: TimelineId::new("t_intro"),
                },
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v6 collection plus two controller bindings (ADR-0122): what version 9 saves.
fn v9_graph() -> Graph {
    use jstream_protocol::{Action, Trigger};
    let mut graph = v6_graph();
    let applied = graph.apply(
        &[
            Edit::BindingSet {
                trigger: Trigger::MidiNote {
                    note: 36,
                    channel: Some(10),
                    input: Some("Pads".into()),
                },
                action: Action::SceneSwitch {
                    scene_id: SceneId::new("b"),
                    preset_id: None,
                    via: Vec::new(),
                },
            },
            Edit::BindingSet {
                trigger: Trigger::MidiCc {
                    controller: 64,
                    channel: None,
                    input: None,
                },
                action: Action::ItemToggle {
                    item_id: ItemId::new("i_screen"),
                    scene_id: None,
                },
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v9 collection plus keyframe scene `k`'s timing for item `i3`: a 120 ms delay, a
/// cubic-bezier easing and a 900 ms duration (ADR-0129), in one more batch: what
/// version 10 saves.
fn v10_graph() -> Graph {
    use jstream_protocol::{Bezier, Finite32, ItemEasing, KeyframeTiming};
    let f = |v: f32| Finite32::new(v).expect("finite");
    let mut graph = v9_graph();
    let applied = graph.apply(
        &[Edit::ItemSetTiming {
            scene_id: SceneId::new("k"),
            item_id: ItemId::new("i3"),
            timing: KeyframeTiming {
                delay_ms: Some(120),
                easing: Some(ItemEasing::CubicBezier(Bezier {
                    x1: f(0.2),
                    y1: f(-0.4),
                    x2: f(0.3),
                    y2: f(1.4),
                })),
                duration_ms: Some(900),
            },
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// The v10 collection, plus label `l_show` on hotkey `F6` and timeline `t_intro`
/// (ADR-0133), in one more batch: what version 11 saves.
fn v11_graph() -> Graph {
    use jstream_protocol::{Chord, LabelId, TimelineId};
    let mut graph = v10_graph();
    let mut timeline = graph
        .state()
        .timeline(&TimelineId::new("t_intro"))
        .map(|(_, t)| t.clone())
        .expect("v6 has t_intro");
    timeline.labels = vec![LabelId::new("l_show")];
    let applied = graph.apply(
        &[
            Edit::LabelCreate {
                label_id: LabelId::new("l_show"),
                name: "Show".into(),
                color: "#3366ff".into(),
                icon: None,
            },
            Edit::HotkeySetLabels {
                chord: Chord::new("F6"),
                labels: vec![LabelId::new("l_show")],
            },
            Edit::TimelineSet {
                scene_id: SceneId::new("a"),
                timeline,
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

fn color(id: &str, follow: Option<&str>) -> Edit {
    let follow = follow.map_or(Value::Null, |id| json!({"type": "source", "source_id": id}));
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: [("follow", follow)].into_iter().collect(),
        duplicated_from: None,
    }
}

/// The parity collection, plus `a_tint`, whose settings refer to `z_base`, which sorts
/// after it, and scene `b` made a group, in one more batch: rev 2. That batch also
/// deletes the virtual camera `vcam`, clears the hotkeys and the controller bindings
/// (ADR-0122) and moves output `rec` back to
/// the master bus, which the parity collection gained after the fixture was written;
/// `a_virtual_camera_round_trips`, `hotkeys_round_trip` and
/// `an_outputs_audio_bus_round_trips` cover them. The batch also sets the blending space
/// to `linear`, which every older fixture loads as, since their items use the linear
/// modes (ADR-0126).
fn fixture_graph() -> Graph {
    let mut graph = Graph::new().with_kinds(kinds());
    let applied = graph.apply_batch(&parity::collection());
    assert!(applied.is_ok(), "{applied:?}");
    let applied = graph.apply(
        &[
            color("z_base", None),
            color("a_tint", Some("z_base")),
            Edit::SceneSetRole {
                scene_id: SceneId::new("b"),
                role: SceneRole::Group,
            },
            Edit::OutputDelete {
                output_id: OutputId::new("vcam"),
            },
            Edit::OutputSetAudioBuses {
                output_id: OutputId::new("rec"),
                audio_buses: vec![BusId::master()],
            },
            Edit::HotkeyClear {
                action: None,
                chord: Chord::new("F1"),
            },
            Edit::HotkeyClear {
                action: None,
                chord: Chord::new("Ctrl+Digit1"),
            },
            Edit::CanvasSetBlending {
                blending: Blending::Linear,
            },
            // The fixtures before version 22 hold no show (ADR-0210).
            Edit::ShowDelete {
                show_id: jstream_protocol::ShowId::new("evening"),
            },
        ]
        .into_iter()
        .chain(parity::bindings().into_iter().map(|b| Edit::BindingClear {
            action: None,
            trigger: b.trigger,
        }))
        .collect::<Vec<_>>(),
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    record_into_its_folder(&mut graph);
    graph
}

/// Output `rec` as a file from before version 24 loads it: recording into its file's
/// folder (ADR-0262). No edit turns a file output into a folder output, so the state is
/// changed directly.
fn record_into_its_folder(graph: &mut Graph) {
    let Some(rec) = graph.state.outputs.get_mut(&OutputId::new("rec")) else {
        panic!("the parity collection has `rec`");
    };
    rec.kind = OutputKind::Record {
        path: "/home/me/Videos".into(),
        container: RecordContainer::Mp4,
        folder: true,
    };
}

fn load(json: &str) -> Result<Graph, LoadError> {
    Graph::new().with_kinds(kinds()).with_collection_json(json)
}

fn edit_file(edit: impl FnOnce(&mut Value)) -> String {
    let mut value: Value = serde_json::from_str(V1).unwrap_or_default();
    edit(&mut value);
    value.to_string()
}

/// Version 12, with a modifier on `i4` that pulses its `edge` effect's `width`
/// (ADR-0138).
fn v12_graph() -> Graph {
    use jstream_protocol::{
        FilterId, MotionClock, MotionEffect, MotionKind, MotionModifier, MotionProperty,
        MotionShape,
    };
    let mut graph = v11_graph();
    let mut motion = graph
        .state()
        .scenes()
        .iter()
        .flat_map(|s| s.items())
        .find(|i| i.id().as_str() == "i4")
        .map(|i| i.motion().to_vec())
        .expect("i4 is in the fixture");
    motion.push(MotionModifier {
        mode: jstream_protocol::MappingMode::Add,
        modifier_id: "pulse".into(),
        property: MotionProperty::Effect,
        effect: Some(MotionEffect {
            filter_id: FilterId::new("edge"),
            param: "width".into(),
        }),
        source: None,
        kind: MotionKind::Oscillate {
            shape: MotionShape::Sine,
            amplitude: jstream_protocol::Finite32::new(2.0).expect("finite"),
            period_ms: 500,
            phase: jstream_protocol::Finite32::ZERO,
        },
        clock: MotionClock::Engine,
        enabled: true,
        amount: None,
    });
    let applied = graph.apply(
        &[Edit::ItemSetMotion {
            item_id: ItemId::new("i4"),
            scene_id: None,
            motion,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v12_graph`] (the version 13 collection) with PTZ shots on scene `a` (a preset and a pose) and on its keyframe
/// scene `k`, which replaces `a`'s shot of `close` (ADR-0146 §6).
fn v14_graph() -> Graph {
    use jstream_protocol::{PtzPose, PtzShot};
    let mut graph = v12_graph();
    let applied = graph.apply(
        &[
            Edit::SceneSetPtzShots {
                scene_id: SceneId::new("a"),
                shots: vec![
                    PtzShot {
                        camera: "wide".into(),
                        preset: Some(1),
                        pose: PtzPose::default(),
                    },
                    PtzShot {
                        camera: "close".into(),
                        preset: None,
                        pose: PtzPose {
                            pan: Some(-1200),
                            tilt: Some(300),
                            zoom: Some(0x2000),
                            focus: None,
                        },
                    },
                ],
            },
            Edit::SceneSetPtzShots {
                scene_id: SceneId::new("k"),
                shots: vec![PtzShot {
                    camera: "close".into(),
                    preset: Some(4),
                    pose: PtzPose::default(),
                }],
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v14_graph`] with scene `b` kept warm (ADR-0117 §7).
fn v15_graph() -> Graph {
    let mut graph = v14_graph();
    let b = SceneId::new("b");
    let mut options = graph
        .state()
        .scene(&b)
        .map(|scene| scene.options().clone())
        .unwrap_or_default();
    options.keep_warm = true;
    let applied = graph.apply(
        &[Edit::SceneSetOptions {
            scene_id: b,
            options,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v15_graph`] with group `b` sharing scene `a`'s 3D space and `a`'s camera riding
/// with it, through item `i2` (ADR-0164).
fn v16_graph() -> Graph {
    let mut graph = v15_graph();
    let b = SceneId::new("b");
    let mut options = graph
        .state()
        .scene(&b)
        .map(|scene| scene.options().clone())
        .unwrap_or_default();
    options.share_space = true;
    let applied = graph.apply(
        &[
            Edit::SceneSetOptions {
                scene_id: b,
                options,
            },
            Edit::SceneSetCameraAnchor {
                scene_id: SceneId::new("a"),
                anchor: Some(ItemId::new("i2")),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v16_graph`] with a modifier on `i4` that drives a material's glow on its source
/// (ADR-0171 decision 4).
fn v17_graph() -> Graph {
    use jstream_protocol::{
        MotionClock, MotionKind, MotionModifier, MotionProperty, MotionSetting, MotionShape,
    };
    let mut graph = v16_graph();
    let mut motion = graph
        .state()
        .scenes()
        .iter()
        .flat_map(|s| s.items())
        .find(|i| i.id().as_str() == "i4")
        .map(|i| i.motion().to_vec())
        .expect("i4 is in the fixture");
    motion.push(MotionModifier {
        mode: jstream_protocol::MappingMode::Add,
        modifier_id: "glow".into(),
        property: MotionProperty::Source,
        effect: None,
        source: Some(MotionSetting {
            param: "emissive_strength".into(),
            material: Some("led".into()),
        }),
        kind: MotionKind::Oscillate {
            shape: MotionShape::Square,
            amplitude: jstream_protocol::Finite32::new(1.0).expect("finite"),
            period_ms: 1000,
            phase: jstream_protocol::Finite32::ZERO,
        },
        clock: MotionClock::Engine,
        enabled: true,
        amount: None,
    });
    let applied = graph.apply(
        &[Edit::ItemSetMotion {
            item_id: ItemId::new("i4"),
            scene_id: None,
            motion,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v17_graph`] with scene `a`'s surfaces reflecting each other (ADR-0170 decision 2).
fn v18_graph() -> Graph {
    let mut graph = v17_graph();
    let a = SceneId::new("a");
    let mut options = graph
        .state()
        .scene(&a)
        .map(|scene| scene.options().clone())
        .unwrap_or_default();
    options.reflections = true;
    let applied = graph.apply(
        &[Edit::SceneSetOptions {
            scene_id: a,
            options,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v18_graph`] with a controller bound to the master's fader (ADR-0178).
fn v19_graph() -> Graph {
    use jstream_protocol::{
        Finite32, MotionCurve, MotionKind, MotionMidiControl, ValueBinding, ValueTarget,
    };
    let mut graph = v18_graph();
    let applied = graph.apply(
        &[Edit::BindingSetValue {
            binding: ValueBinding {
                enabled: true,
                mode: jstream_protocol::MappingMode::Replace,
                binding_id: "master_fader".into(),
                input: MotionKind::Midi {
                    control: MotionMidiControl::Cc,
                    controller: Some(7),
                    channel: Some(1),
                    input: None,
                    smoothing_ms: 50,
                    curve: MotionCurve::Linear,
                    from: Finite32::new(-60.0).expect("finite"),
                    to: Finite32::ZERO,
                },
                target: ValueTarget::BusGain {
                    bus_id: BusId::master(),
                },
                amount: None,
            },
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v19_graph`] with a channel `power` that a controller drives, and the master fader's
/// binding scaled by it (ADR-0183).
fn v20_graph() -> Graph {
    use jstream_protocol::{
        ChannelInfo, Finite32, MotionCurve, MotionKind, MotionMidiControl, ValueBinding,
    };
    let mut graph = v19_graph();
    let mut power = ChannelInfo::new("power");
    power.name = "Power".into();
    power.inputs = vec![MotionKind::Midi {
        control: MotionMidiControl::Note,
        controller: Some(36),
        channel: Some(10),
        input: None,
        smoothing_ms: 0,
        curve: MotionCurve::Linear,
        from: Finite32::ZERO,
        to: Finite32::ONE,
    }];
    power.rise_ms = 500;
    let mut binding: ValueBinding = graph
        .value_bindings()
        .next()
        .cloned()
        .expect("the v19 binding");
    binding.amount = Some("power".into());
    let applied = graph.apply(
        &[
            Edit::ChannelSet { channel: power },
            Edit::BindingSetValue { binding },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v20_graph`] with a sequence on scene `a` (ADR-0184).
fn v21_graph() -> Graph {
    use jstream_protocol::{
        ChannelEdge, Finite32, LaneCurve, LanePoint, LaneTarget, SceneEdge, TimelineId,
        TimelineInfo, TimelineLane, TimelineLoop, TimelineTrigger,
    };
    let mut graph = v20_graph();
    let applied = graph.apply(
        &[Edit::TimelineSet {
            scene_id: SceneId::new("a"),
            timeline: TimelineInfo {
                folder: None,
                timeline_id: TimelineId::new("power_up"),
                name: "Power up".into(),
                duration_ms: 3000,
                looping: TimelineLoop::Once,
                cues: Vec::new(),
                labels: Vec::new(),
                lanes: vec![TimelineLane {
                    target: LaneTarget {
                        channel: "power".into(),
                    },
                    points: vec![
                        LanePoint {
                            at_ms: 1000,
                            value: Finite32::ONE,
                            curve: LaneCurve::EaseOut,
                        },
                        LanePoint {
                            at_ms: 2000,
                            value: Finite32::ZERO,
                            curve: LaneCurve::Hold,
                        },
                    ],
                    on: true,
                }],
                starts: vec![TimelineTrigger::Scene {
                    scene_id: SceneId::new("a"),
                    edge: SceneEdge::Shown,
                    delay_ms: 500,
                }],
                stops: vec![TimelineTrigger::Channel {
                    channel_id: "power".into(),
                    edge: ChannelEdge::Falls,
                    level: None,
                    delay_ms: 0,
                }],
            },
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

/// [`v21_graph`] with a show, a hotkey that jumps to its bookmark, and the show scene
/// marker (ADR-0210).
fn v22_graph() -> Graph {
    use jstream_protocol::{
        Action, Chord, ProgramClip, SequenceTrack, ShowBookmark, ShowCue, ShowId, ShowInfo,
        TimelineId,
    };
    let mut graph = v21_graph();
    let clip = |id: &str, scene: &str| ProgramClip {
        clip_id: id.into(),
        scene_id: SceneId::new(scene),
        length_ms: 10_000,
        preset_id: None,
    };
    let applied = graph.apply(
        &[
            Edit::ShowSet {
                show: ShowInfo {
                    name: "Evening".into(),
                    program: vec![clip("open", "a"), clip("close", "b")],
                    sequences: vec![SequenceTrack {
                        track_id: "s1".into(),
                        name: String::new(),
                        cues: vec![ShowCue::new(
                            "power",
                            0,
                            &Action::TimelinePlay {
                                timeline_id: TimelineId::new("power_up"),
                                delay_ms: None,
                            },
                        )],
                    }],
                    bookmarks: vec![ShowBookmark {
                        bookmark_id: "break".into(),
                        name: "Break".into(),
                        at_ms: 10_000,
                        pausing: true,
                        preset_id: None,
                        continue_after_ms: None,
                        note: String::new(),
                    }],
                    ..ShowInfo::new("evening")
                },
            },
            // The scene the engine would make to draw overlays over program.
            Edit::SceneCreate {
                scene_id: SceneId::new("show"),
                name: "Show".into(),
                role: None,
            },
            Edit::HotkeySet {
                chord: Chord::new("F8"),
                action: Action::ShowGoTo {
                    show_id: ShowId::new("evening"),
                    bookmark_id: "break".into(),
                },
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    assert!(graph.set_show_scene(Some(SceneId::new("show"))));
    graph
}

/// Version 22 with scene `a`'s folders (see [`V23`]).
fn v23_graph() -> Graph {
    let mut graph = v22_graph();
    let folder = |id: &str, scene: Option<&str>, parent: Option<&str>| Edit::FolderCreate {
        folder_id: FolderId::new(id),
        name: id.to_uppercase(),
        parent: parent.map(FolderId::new),
        scene_id: scene.map(SceneId::new),
    };
    let Some((_, timeline)) = graph
        .state()
        .timeline(&jstream_protocol::TimelineId::new("power_up"))
    else {
        panic!("v22 has the sequence");
    };
    let timeline = jstream_protocol::TimelineInfo {
        folder: Some(FolderId::new("looks")),
        ..timeline.clone()
    };
    let applied = graph.apply(
        &[
            folder("looks", Some("a"), None),
            folder("intro", Some("a"), Some("looks")),
            folder("shows", None, None),
            Edit::SceneSetFolder {
                scene_id: SceneId::new("k"),
                folder_id: Some(FolderId::new("intro")),
            },
            Edit::TimelineSet {
                scene_id: SceneId::new("a"),
                timeline,
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    graph
}

#[test]
fn the_fixture_is_what_the_collection_saves() {
    assert_eq!(v23_graph().to_collection_json(), V27);
}

#[test]
fn the_v27_fixture_loads_exactly() {
    let expected = v23_graph();
    let loaded = load(V27);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(21)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 27 adds a scene's own size (ADR-0306): one in a version 26 file is refused,
/// as version 26 refused it, and one saved loads back.
#[test]
fn a_scene_size_is_saved_from_version_27() {
    let mut value: Value = serde_json::from_str(V27).expect("the v27 fixture");
    let scene = value["scenes"]
        .as_array_mut()
        .and_then(|scenes| scenes.iter_mut().find(|s| s.get("variant_of").is_none()))
        .expect("a scene");
    scene["size"] = json!({"width": 1024, "height": 1024});
    let id = SceneId::new(scene["id"].as_str().expect("an id"));
    let loaded = load(&value.to_string()).expect("version 27 loads it");
    assert_eq!(
        loaded.state().scene(&id).and_then(|s| s.options().size),
        Some(jstream_protocol::PixelSize {
            width: 1024,
            height: 1024
        })
    );
    assert_eq!(
        load(&loaded.to_collection_json()).map(|g| g.state().clone()),
        Ok(loaded.state().clone())
    );
    value["schema_version"] = json!(26);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 26, .. })
    ));
}

#[test]
fn the_v26_fixture_loads_exactly() {
    let expected = v23_graph();
    let loaded = load(V26);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(21)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 26 adds a scene's own resolution (ADR-0298): one in a version 25 file is
/// refused, as version 25 refused it, and one saved loads back.
#[test]
fn a_scene_resolution_is_saved_from_version_26() {
    let mut value: Value = serde_json::from_str(V26).expect("the v26 fixture");
    value["schema_version"] = json!(27);
    let scene = value["scenes"]
        .as_array_mut()
        .and_then(|scenes| scenes.iter_mut().find(|s| s.get("variant_of").is_none()))
        .expect("a scene");
    scene["resolution"] = json!({"width": 512, "height": 512});
    let id = SceneId::new(scene["id"].as_str().expect("an id"));
    let loaded = load(&value.to_string()).expect("version 27 loads it");
    assert_eq!(
        loaded
            .state()
            .scene(&id)
            .and_then(|s| s.options().resolution),
        Some(jstream_protocol::PixelSize {
            width: 512,
            height: 512
        })
    );
    assert_eq!(
        load(&loaded.to_collection_json()).map(|g| g.state().clone()),
        Ok(loaded.state().clone())
    );
    value["schema_version"] = json!(25);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 25, .. })
    ));
}

#[test]
fn the_v25_fixture_loads_exactly() {
    let expected = v23_graph();
    let loaded = load(V25);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(21)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 25 holds the default audio as sources (ADR-0276): a version 24 file with no
/// audio-only source gains the default microphone and desktop audio, each following
/// its default device, heard always and sent to the master at 0 dB, so it sounds as it
/// did; one with an audio-only source gains nothing.
#[test]
fn a_version_24_collection_without_audio_gains_the_default_audio() {
    let audio_only = ["desk", "mic", "mic_copy"];
    let mut file: Value = serde_json::from_str(V24).expect("the v24 fixture");
    let removed: Vec<String> = file["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| crate::AUDIO_ONLY_KINDS.contains(&s["kind"]["kind"].as_str().unwrap_or("")))
        .filter_map(|s| s["id"].as_str().map(str::to_owned))
        .collect();
    assert!(!removed.is_empty());
    for id in &removed {
        assert!(audio_only.contains(&id.as_str()), "{id}");
    }
    let sources = file["sources"].as_array_mut().expect("sources");
    sources.retain(|s| !removed.iter().any(|id| s["id"] == json!(id)));
    for scene in file["scenes"].as_array_mut().into_iter().flatten() {
        if let Some(items) = scene["items"].as_array_mut() {
            items.retain(|i| !removed.iter().any(|id| i["source_id"] == json!(id)));
        }
    }
    if let Some(sends) = file["sends"].as_array_mut() {
        sends.retain(|s| !removed.iter().any(|id| s["source_id"] == json!(id)));
    }
    let loaded = load(&file.to_string());
    let graph = loaded
        .as_ref()
        .expect("a version 24 file without audio loads");
    for (id, name, kind) in crate::DEFAULT_AUDIO {
        let id = SourceId::new(id);
        let source = graph.state().source(&id).expect("a default audio source");
        assert_eq!(source.name(), name);
        assert_eq!(source.kind(), &SourceKind::Builtin { kind: kind.into() });
        assert_eq!(
            source.audio().map(|a| a.follow),
            Some(jstream_protocol::AudioFollow::Always)
        );
        assert_eq!(
            graph.state().sends.get(&(BusId::master(), id.clone())),
            Some(&jstream_protocol::Finite32::ZERO),
            "{id}"
        );
    }
    // With its audio-only sources, it gains none.
    let kept = load(V24).expect("the v24 fixture");
    for (id, ..) in crate::DEFAULT_AUDIO {
        assert!(kept.state().source(&SourceId::new(id)).is_none(), "{id}");
    }
}

#[test]
fn the_v24_fixture_loads_exactly() {
    let expected = v23_graph();
    let loaded = load(V24);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(21)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 24 records into folders (ADR-0262): a version 23 recording output records
/// into its file's folder, a root's included, a file with no recording output gains the
/// default one, and a version 23 `folder` is refused, as version 23 refused it.
#[test]
fn a_version_23_recording_records_into_its_folder() {
    let older = |edit: &dyn Fn(&mut Value)| {
        let mut file: Value = serde_json::from_str(V23).expect("the v23 fixture");
        edit(&mut file);
        load(&file.to_string())
    };
    let rec = |graph: &Graph| {
        graph
            .state()
            .output(&OutputId::new("rec"))
            .map(|o| o.kind().clone())
    };
    let folder = |path: &str| OutputKind::Record {
        path: path.into(),
        container: RecordContainer::Mp4,
        folder: true,
    };
    for (file, expected) in [
        ("/show.mp4", "/"),
        ("C:\\show.mp4", "C:\\"),
        ("C:/Videos/show.mp4", "C:/Videos"),
        ("D:\\Videos\\Shows\\show.mp4", "D:\\Videos\\Shows"),
    ] {
        let loaded = older(&|file_json| {
            for output in file_json["outputs"].as_array_mut().into_iter().flatten() {
                if output["id"] == "rec" {
                    output["kind"]["path"] = json!(file);
                }
            }
        });
        assert_eq!(
            loaded.as_ref().ok().and_then(rec),
            Some(folder(expected)),
            "{file}"
        );
    }
    let none = older(&|file| {
        let outputs = file["outputs"].as_array_mut().expect("outputs");
        outputs.retain(|o| o["id"] != "rec");
    });
    let default = none.as_ref().ok().and_then(|graph| {
        graph
            .state()
            .output(&OutputId::new(crate::DEFAULT_RECORDING))
            .map(|o| o.kind().clone())
    });
    assert_eq!(default, Some(crate::default_recording_kind()));
    let refused = older(&|file| {
        for output in file["outputs"].as_array_mut().into_iter().flatten() {
            if output["id"] == "rec" {
                output["kind"]["folder"] = json!(true);
            }
        }
    });
    assert!(
        matches!(refused, Err(LoadError::Migration { from: 23, .. })),
        "{refused:?}"
    );
}

#[test]
fn the_v23_fixture_loads_exactly() {
    let expected = v23_graph();
    let loaded = load(V23);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(21)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 23 adds a scene's own folders (ADR-0222): a folder's `scene`, a keyframe
/// scene's `folder` and a timeline's `folder` in a version 22 file are each refused,
/// as version 22 refused them.
#[test]
fn a_version_22_scene_folder_is_refused() {
    let current: Value = serde_json::from_str(V23).expect("the v23 fixture");
    let older = |edit: &dyn Fn(&mut Value)| {
        let mut file: Value = serde_json::from_str(V22).expect("the v22 fixture");
        edit(&mut file);
        load(&file.to_string())
    };
    let folders = older(&|file| file["folders"] = current["folders"].clone());
    assert!(
        matches!(folders, Err(LoadError::Migration { from: 22, .. })),
        "{folders:?}"
    );
    let keyframe = older(&|file| {
        for scene in file["scenes"].as_array_mut().into_iter().flatten() {
            if scene["id"] == "k" {
                scene["folder"] = json!("intro");
            }
        }
    });
    assert!(
        matches!(keyframe, Err(LoadError::Migration { from: 22, .. })),
        "{keyframe:?}"
    );
    let timeline = older(&|file| {
        for scene in file["scenes"].as_array_mut().into_iter().flatten() {
            for t in scene["timelines"].as_array_mut().into_iter().flatten() {
                t["folder"] = json!("looks");
            }
        }
    });
    assert!(
        matches!(timeline, Err(LoadError::Migration { from: 22, .. })),
        "{timeline:?}"
    );
}

#[test]
fn the_v22_fixture_loads_exactly() {
    let expected = v22_graph();
    let loaded = load(V22);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(20)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
    assert_eq!(
        loaded.as_ref().ok().and_then(|g| g.state().show_scene()),
        Some(&SceneId::new("show"))
    );
}

/// Version 22 adds shows and the show scene marker (ADR-0210): either in a version 21
/// file is refused, as version 21 refused it.
#[test]
fn a_version_21_show_or_show_scene_is_refused() {
    let current: Value = serde_json::from_str(V22).expect("the v22 fixture");
    for key in ["shows", "show_scene"] {
        let mut file: Value = serde_json::from_str(V21).expect("the v21 fixture");
        file[key] = current[key].clone();
        assert!(
            matches!(
                load(&file.to_string()),
                Err(LoadError::Migration { from: 21, .. })
            ),
            "a version 21 {key} loaded"
        );
    }
    let mut hotkey: Value = serde_json::from_str(V21).expect("the v21 fixture");
    hotkey["hotkeys"] = json!([{"chord": "F8", "action": {"type": "show.continue"}}]);
    assert!(matches!(
        load(&hotkey.to_string()),
        Err(LoadError::Migration { from: 21, .. })
    ));
}

/// A show scene marker naming a scene the file doesn't hold is dropped, not refused.
#[test]
fn a_show_scene_marker_naming_no_scene_is_dropped() {
    let mut file: Value = serde_json::from_str(V22).expect("the v22 fixture");
    file["show_scene"] = json!("gone");
    let loaded = load(&file.to_string()).expect("loads");
    assert_eq!(loaded.state().show_scene(), None);
}

/// A show scene marker naming a scene something shows (here `b`, which `b_src` places
/// in `a`) is dropped too, as `Graph::set_show_scene` refuses it.
#[test]
fn a_show_scene_marker_naming_a_shown_scene_is_dropped() {
    let mut file: Value = serde_json::from_str(V22).expect("the v22 fixture");
    file["show_scene"] = json!("b");
    let loaded = load(&file.to_string()).expect("loads");
    assert_eq!(loaded.state().show_scene(), None);
}

#[test]
fn the_v21_fixture_loads_exactly() {
    let expected = v21_graph();
    let loaded = load(V21);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(19)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 21 adds a timeline's lanes and triggers and `timeline.play`'s delay
/// (ADR-0184): each in a version 20 file is refused, as version 20 refused it.
#[test]
fn a_version_20_lane_trigger_or_delay_is_refused() {
    let mut sequence: Value = serde_json::from_str(V21).expect("the v21 fixture");
    sequence["schema_version"] = json!(20);
    assert!(matches!(
        load(&sequence.to_string()),
        Err(LoadError::Migration { from: 20, .. })
    ));
    let mut delay: Value = serde_json::from_str(V20).expect("the v20 fixture");
    delay["hotkeys"] = json!([{
        "chord": "F9",
        "action": {"type": "timeline.play", "timeline_id": "t", "delay_ms": 500}
    }]);
    assert!(matches!(
        load(&delay.to_string()),
        Err(LoadError::Migration { from: 20, .. })
    ));
}

#[test]
fn the_v20_fixture_loads_exactly() {
    let expected = v20_graph();
    let loaded = load(V20);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(18)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 20 adds channels, `amount` and the `note` control (ADR-0183): each in a
/// version 19 file is refused, as version 19 refused it.
#[test]
fn a_version_19_channel_amount_or_note_is_refused() {
    let current: Value = serde_json::from_str(V20).expect("the v20 fixture");
    let mut channels = current.clone();
    channels["schema_version"] = json!(19);
    if let Some(bindings) = channels["value_bindings"].as_array_mut() {
        for binding in bindings {
            binding.as_object_mut().map(|b| b.remove("amount"));
        }
    }
    let mut amount = current.clone();
    amount["schema_version"] = json!(19);
    amount.as_object_mut().map(|f| f.remove("channels"));
    let mut note: Value = serde_json::from_str(V19).expect("the v19 fixture");
    note["value_bindings"][0]["input"]["control"] = json!("note");
    for (what, file) in [("channels", channels), ("amount", amount), ("note", note)] {
        assert!(
            matches!(
                load(&file.to_string()),
                Err(LoadError::Migration { from: 19, .. })
            ),
            "a version 19 {what} loaded"
        );
    }
}

#[test]
fn the_v19_fixture_loads_exactly() {
    let expected = v19_graph();
    let loaded = load(V19);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(17)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

#[test]
fn the_v18_fixture_loads_exactly() {
    let expected = v18_graph();
    let loaded = load(V18);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(16)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Versions before 18 have no scene reflections, so a scene's `reflections` there is
/// refused.
#[test]
fn an_older_file_refuses_reflections() {
    let mut value: Value = serde_json::from_str(V17).unwrap_or_default();
    value["scenes"][0]["reflections"] = json!(true);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 17, .. })
    ));
}

/// Version 19 adds value bindings (ADR-0178): one in a version 18 file is refused, as
/// version 18 refused it.
#[test]
fn a_version_18_value_binding_is_refused() {
    let mut value: Value = serde_json::from_str(V19).expect("the v19 fixture");
    value["schema_version"] = json!(18);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 18, .. })
    ));
}

#[test]
fn the_v17_fixture_loads_exactly() {
    let expected = v17_graph();
    let loaded = load(V17);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(15)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 17 adds motion that drives a source setting (ADR-0171): such a modifier in a
/// version 16 file is refused, as version 16 refused it.
#[test]
fn a_version_16_source_modifier_is_refused() {
    let mut value: Value = serde_json::from_str(V17).expect("the v17 fixture");
    value["schema_version"] = json!(16);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 16, .. })
    ));
}

#[test]
fn the_v16_fixture_loads_exactly() {
    let expected = v16_graph();
    let loaded = load(V16);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(14)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Versions before 16 have no 3D groups or camera anchors, so either field there is
/// refused.
#[test]
fn an_older_file_refuses_share_space_and_an_anchor() {
    for (scene, field, value) in [
        (0, "share_space", json!(true)),
        (1, "camera_anchor", json!("i2")),
    ] {
        let mut value_file: Value = serde_json::from_str(V15).unwrap_or_default();
        value_file["scenes"][scene][field] = value;
        assert!(
            matches!(
                load(&value_file.to_string()),
                Err(LoadError::Migration { from: 15, .. })
            ),
            "{field}"
        );
    }
}

#[test]
fn the_v15_fixture_loads_exactly() {
    let expected = v15_graph();
    let loaded = load(V15);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(13)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Versions before 15 keep no scene warm, so a scene's `keep_warm` there is refused.
#[test]
fn an_older_file_refuses_keep_warm() {
    let mut value: Value = serde_json::from_str(V14).unwrap_or_default();
    value["scenes"][0]["keep_warm"] = json!(true);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 14, .. })
    ));
}

#[test]
fn the_v14_fixture_loads_exactly() {
    let expected = v14_graph();
    let loaded = load(V14);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(12)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

#[test]
fn the_v13_fixture_loads_exactly() {
    let expected = v12_graph();
    let loaded = load(V13);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(11)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 13 adds motion that drives an effect setting (ADR-0138): such a modifier in
/// a version 12 file is refused, as version 12 refused it.
#[test]
fn a_version_12_effect_modifier_is_refused() {
    let v13: Value = serde_json::from_str(V13).expect("the v13 fixture");
    let mut value = v13.clone();
    value["schema_version"] = json!(12);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 12, .. })
    ));
}

#[test]
fn the_v12_fixture_loads_exactly() {
    let expected = v11_graph();
    let loaded = load(V12);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(10)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// A keyframe scene sends its own shot for a camera and its parent's for the others
/// (ADR-0146 §6).
#[test]
fn a_keyframe_scene_overrides_its_parents_shots_per_camera() {
    let graph = v14_graph();
    let state = graph.state();
    let k = state.scene(&SceneId::new("k")).expect("k");
    let shots = state.effective_ptz_shots(k);
    let named: Vec<_> = shots
        .iter()
        .map(|s| (s.camera.as_str(), s.preset))
        .collect();
    assert_eq!(named, [("close", Some(4)), ("wide", Some(1))]);
}

/// Versions before 14 have no PTZ shots, so a scene's shots there are refused.
#[test]
fn an_older_file_refuses_ptz_shots() {
    let mut value: Value = serde_json::from_str(V13).unwrap_or_default();
    value["scenes"][0]["ptz_shots"] = json!([{"camera": "wide", "preset": 1}]);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 13, .. })
    ));
}

/// Version 11 upgrades to the `linear` space, since its items use the linear modes, and a
/// `blending` there is refused.
#[test]
fn the_v11_fixture_loads_as_linear_and_refuses_blending() {
    let mut value: Value = serde_json::from_str(V11).unwrap_or_default();
    value["blending"] = json!("srgb");
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 11, .. })
    ));
}

/// A version 11 file whose items all used the `_srgb` modes loads as `srgb`, with those
/// items `normal` and `additive`, so it keeps its browser look (ADR-0126 §5).
#[test]
fn a_v11_file_of_srgb_modes_only_loads_browser_style() {
    let mut value: Value = serde_json::from_str(V11).unwrap_or_default();
    let mut modes = ["normal_srgb", "additive_srgb"].into_iter().cycle();
    for scene in value["scenes"].as_array_mut().into_iter().flatten() {
        for item in scene["items"].as_array_mut().into_iter().flatten() {
            item["blend"] = json!(modes.next());
        }
    }
    let loaded = load(&value.to_string());
    assert_eq!(
        loaded.as_ref().map(|g| g.state().blending()),
        Ok(Blending::Srgb)
    );
    let blends: Vec<BlendMode> = loaded
        .as_ref()
        .map(|g| {
            g.state()
                .scenes()
                .iter()
                .flat_map(|s| s.items().iter().map(|i| i.blend))
                .collect()
        })
        .unwrap_or_default();
    assert!(blends.contains(&BlendMode::Normal), "{blends:?}");
    assert!(blends.contains(&BlendMode::Additive), "{blends:?}");
    assert!(
        blends
            .iter()
            .all(|b| matches!(b, BlendMode::Normal | BlendMode::Additive)),
        "{blends:?}"
    );
}

/// A version 11 file that mixed `_srgb` and linear modes keeps the linear look: the
/// project is `linear` and the `_srgb` items are plain.
#[test]
fn a_v11_file_that_mixed_both_loads_linear() {
    let mut value: Value = serde_json::from_str(V11).unwrap_or_default();
    value["scenes"][0]["items"][0]["blend"] = json!("additive_srgb");
    let loaded = load(&value.to_string());
    assert_eq!(
        loaded.as_ref().map(|g| g.state().blending()),
        Ok(Blending::Linear)
    );
    let first = loaded.as_ref().ok().and_then(|g| {
        g.state()
            .scenes()
            .first()
            .and_then(|s| s.items().first())
            .map(|i| i.blend)
    });
    assert_eq!(first, Some(BlendMode::Additive));
}

#[test]
fn the_v9_fixture_loads_exactly() {
    let expected = v9_graph();
    let loaded = load(V9);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(8)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

#[test]
fn the_v11_fixture_loads_exactly() {
    let expected = v11_graph();
    let loaded = load(V11);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(10)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 11 adds hotkey and timeline labels (ADR-0133). A version 10 hotkey's labels
/// are refused, as version 10 refused them; a version 10 timeline's are dropped, as
/// version 10 ignored them.
#[test]
fn a_version_10_hotkey_label_is_refused_and_a_timeline_label_dropped() {
    let mut value: Value = serde_json::from_str(V10).unwrap_or_default();
    value["hotkeys"][0]["labels"] = json!(["l_show"]);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 10, .. })
    ));
    let mut value: Value = serde_json::from_str(V10).unwrap_or_default();
    value["scenes"][1]["timelines"][0]["labels"] = json!(["l_missing"]);
    let loaded = load(&value.to_string());
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(v10_graph().state()));
}

#[test]
fn the_v10_fixture_loads_exactly() {
    let expected = v10_graph();
    let loaded = load(V10);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(9)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// A version 9 file has no keyframe timing (ADR-0129): one there is refused, and without
/// it the file loads.
#[test]
fn a_version_9_keyframe_timing_is_refused() {
    let mut value: Value = serde_json::from_str(V10).expect("the v10 fixture");
    value["schema_version"] = json!(9);
    assert_eq!(
        load(&value.to_string()).map(|g| g.rev()),
        Err(LoadError::Migration {
            from: 9,
            reason: "a version 9 keyframe override has no `timing`".into()
        })
    );
    let k = value["scenes"]
        .as_array()
        .and_then(|scenes| scenes.iter().position(|s| s["id"] == "k"))
        .expect("the v10 fixture has scene `k`");
    let overrides = value["scenes"][k]["overrides"]
        .as_array_mut()
        .expect("overrides");
    for o in overrides.iter_mut() {
        o.as_object_mut().map(|o| o.remove("timing"));
    }
    assert_eq!(load(&value.to_string()).map(|g| g.rev()), Ok(Rev(9)));
}

/// Version 8 upgrades unchanged: it has no controller bindings, and one there is
/// refused.
#[test]
fn the_v8_fixture_loads_with_no_bindings() {
    let mut file: Value = serde_json::from_str(V8).unwrap_or_default();
    file["bindings"] = json!([]);
    assert_eq!(
        load(&file.to_string()).map(|_| ()),
        Err(LoadError::Migration {
            from: 8,
            reason: "a version 8 file has no `bindings`".into(),
        })
    );
}

#[test]
fn the_v8_fixture_loads_exactly() {
    let expected = v6_graph();
    let loaded = load(V8);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(7)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 8 turns on a `browser` source's page API checkbox for names or a bus it
/// already grants (ADR-0124), and leaves every other source and setting as it was.
#[test]
fn the_v7_migration_keeps_a_page_api_grant() {
    let browser = json!({"type": "builtin", "kind": "browser"});
    let bus = json!({"type": "bus", "bus_id": "mic"});
    let mut file = json!({
        "schema_version": 7,
        "sources": [
            {"id": "both", "kind": browser, "settings": {
                "page_api": true, "page_api_values": "status.*", "page_api_bus": bus}},
            {"id": "none", "kind": browser, "settings": {
                "page_api": true, "page_api_values": "  ", "page_api_bus": null}},
            {"id": "other", "kind": {"type": "builtin", "kind": "color"}, "settings": {
                "page_api_values": "status.*"}},
        ],
    });
    assert_eq!(super::migrate(&mut file), Ok(()));
    assert_eq!(file["schema_version"], json!(super::SCHEMA_VERSION));
    let settings = |n: usize| file["sources"][n]["settings"].clone();
    assert_eq!(settings(0)["page_api_shared_values"], json!(true));
    assert_eq!(settings(0)["page_api_audio"], json!(true));
    assert_eq!(settings(0)["page_api_values"], json!("status.*"));
    assert!(settings(1).get("page_api_shared_values").is_none());
    assert!(settings(1).get("page_api_audio").is_none());
    assert!(settings(2).get("page_api_shared_values").is_none());
}

/// A `browser` kind with the page API's settings (ADR-0124), as `jstream-sources`
/// declares them, for loading a granted version-7 page through the graph.
fn browser_kind() -> KindDescriptor {
    let param = |id: &str, ty: ParamType, default: Value| ParamDescriptor {
        warning: None,
        id: id.into(),
        ty,
        default,
        label: id.into(),
        description: None,
        group: None,
        advanced: false,
        visible_if: None,
        live: true,
    };
    KindDescriptor {
        kind_id: "browser".into(),
        category: KindCategory::Source,
        name: "Browser".into(),
        version: 1,
        video: true,
        audio: false,
        max_outset_px: None,
        params: vec![
            param("page_api", ParamType::Bool, json!(false)),
            param("page_api_shared_values", ParamType::Bool, json!(false)),
            param(
                "page_api_values",
                ParamType::String {
                    multiline: false,
                    max_len: 1024,
                },
                json!(""),
            ),
            param("page_api_audio", ParamType::Bool, json!(false)),
            param("page_api_bus", ParamType::Bus, Value::Null),
        ],
    }
}

/// A granted version-7 `browser` source loads through the graph with both checkboxes
/// on, its names and bus kept, where the kind's defaults alone would turn them off.
#[test]
fn a_v7_page_api_grant_loads_with_its_checkboxes_on() {
    let mut file: Value = serde_json::from_str(V7).expect("the v7 fixture");
    file["sources"]
        .as_array_mut()
        .expect("sources")
        .push(json!({
            "id": "page",
            "name": "Page",
            "kind": {"type": "builtin", "kind": "browser"},
            "kind_version": 1,
            "settings": {
                "page_api": true,
                "page_api_values": "status.*",
                "page_api_bus": {"type": "bus", "bus_id": "vod"},
            },
        }));
    let mut kinds = kinds();
    kinds.push(browser_kind());
    let loaded = Graph::new()
        .with_kinds(kinds)
        .with_collection_json(&file.to_string())
        .expect("loads");
    let page = loaded
        .state()
        .source(&SourceId::new("page"))
        .expect("the page");
    let setting = |id: &str| page.settings().get(id).cloned();
    assert_eq!(setting("page_api_shared_values"), Some(json!(true)));
    assert_eq!(setting("page_api_audio"), Some(json!(true)));
    assert_eq!(setting("page_api_values"), Some(json!("status.*")));
    assert_eq!(
        setting("page_api_bus"),
        Some(json!({"type": "bus", "bus_id": "vod"}))
    );
}

#[test]
fn the_v7_fixture_loads_exactly() {
    let expected = v6_graph();
    let loaded = load(V7);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(7)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 6 moves its follow camera onto its item as a `follow_pointer` effect
/// (ADR-0120): it loads as the same collection, whose follow is that effect.
#[test]
fn the_v6_fixture_loads_its_follow_as_an_effect() {
    let expected = v6_graph();
    let loaded = load(V6);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(7)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
    let loaded = loaded.expect("loads");
    let (_, screen) = loaded
        .state()
        .item(&ItemId::new("i_screen"))
        .expect("the screen item");
    let kinds: Vec<&str> = screen.effects().iter().map(|f| f.kind()).collect();
    assert_eq!(kinds, [jstream_protocol::FOLLOW_POINTER_KIND]);
    assert_eq!(
        loaded
            .state()
            .scene(&SceneId::new("a"))
            .and_then(|a| a.camera_follow())
            .map(|f| f.zoom.get()),
        Some(1.5)
    );
}

/// Version 5 upgrades unchanged: it has no timelines, and one there is refused.
#[test]
fn the_v5_fixture_loads_and_refuses_timelines() {
    let expected = v5_graph();
    let loaded = load(V5);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(6)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
    let mut value: Value = serde_json::from_str(V5).unwrap_or_default();
    value["scenes"][0]["timelines"] = json!([]);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 5, .. })
    ));
}

/// Version 4 upgrades unchanged: it has no camera motion or follow camera, and one there
/// is refused.
#[test]
fn the_v4_fixture_loads_and_refuses_camera_motion() {
    let expected = v4_graph();
    let loaded = load(V4);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(5)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
    let mut value: Value = serde_json::from_str(V4).unwrap_or_default();
    value["scenes"][0]["camera_motion"] = json!([]);
    assert!(matches!(
        load(&value.to_string()),
        Err(LoadError::Migration { from: 4, .. })
    ));
}

/// A follow camera goes with its item (ADR-0120): once the item is removed, the scene
/// saves no follow camera.
#[test]
fn a_removed_items_follow_camera_is_not_saved() {
    let mut graph = v5_graph();
    let applied = graph.apply(
        &[Edit::ItemRemove {
            item_id: ItemId::new("i_screen"),
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let saved: Value = serde_json::from_str(&graph.to_collection_json()).unwrap_or_default();
    let a = saved["scenes"]
        .as_array()
        .and_then(|s| s.iter().find(|s| s["id"] == "a"))
        .cloned()
        .unwrap_or_default();
    assert!(a.get("camera_follow").is_none(), "{a}");
    assert!(a.get("camera_motion").is_some(), "{a}");
}

/// Version 3 upgrades unchanged: it has no motion.
#[test]
fn the_v3_fixture_loads_exactly() {
    let expected = v3_graph();
    let loaded = load(V3);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(4)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 2 upgrades unchanged: it has no overridden effects.
#[test]
fn the_v2_fixture_loads_exactly() {
    let expected = v2_graph();
    let loaded = load(V2);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(3)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
}

/// Version 1 upgrades unchanged: it has no scene filters, and its items' `effects`
/// could only be empty.
#[test]
fn the_v1_fixture_loads_exactly() {
    let expected = fixture_graph();
    let loaded = load(V1);
    assert_eq!(loaded.as_ref().map(Graph::rev), Ok(Rev(2)));
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(expected.state()));
    assert_eq!(loaded.map(|g| g.kinds), Ok(expected.kinds));
}

/// A file saved while `webcam` had no settings loads with the `device` default, so it
/// matches the fixture saved since.
#[test]
fn a_webcam_saved_without_settings_loads_with_its_default() {
    let older = edit_file(|file| {
        for source in file["sources"].as_array_mut().into_iter().flatten() {
            if source["kind"]["kind"] == "webcam" {
                source.as_object_mut().map(|s| s.remove("settings"));
            }
        }
    });
    // The webcam's `device` setting is gone; the bus monitor's `device` is not a setting.
    assert!(!older.contains("\"device\":\"\""));
    let loaded = load(&older);
    assert_eq!(
        loaded.as_ref().map(Graph::state),
        Ok(fixture_graph().state())
    );
}

/// A file saved while `display` had no `show_cursor` (before protocol 0.36) loads with
/// its default, on, so it matches the fixture saved since.
#[test]
fn a_display_saved_without_show_cursor_loads_with_its_default() {
    let older = edit_file(|file| {
        for source in file["sources"].as_array_mut().into_iter().flatten() {
            if source["kind"]["kind"] == "display" {
                source["settings"]
                    .as_object_mut()
                    .map(|s| s.remove("show_cursor"));
            }
        }
    });
    assert!(!older.contains("\"show_cursor\""));
    let loaded = load(&older);
    assert_eq!(
        loaded.as_ref().map(Graph::state),
        Ok(fixture_graph().state())
    );
}

#[test]
fn an_empty_collection_round_trips() {
    let graph = Graph::new().with_kinds(kinds());
    let json = graph.to_collection_json();
    assert_eq!(
        serde_json::from_str::<Value>(&json).ok(),
        Some(json!({
            "schema_version": SCHEMA_VERSION,
            "rev": 0,
            "canvas": {"width": 1920, "height": 1080},
            "scenes": [],
            "sources": [],
            "outputs": []
        }))
    );
    assert_eq!(load(&json), Ok(graph));
}

/// A virtual camera output saves as its bare kind and loads back the same.
#[test]
fn a_virtual_camera_round_trips() {
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[Edit::OutputCreate {
            output_id: OutputId::new("cam"),
            kind: OutputKind::VirtualCam,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let saved: Value = serde_json::from_str(&json).unwrap_or_default();
    assert!(
        saved["outputs"].as_array().is_some_and(
            |outputs| outputs.contains(&json!({"id": "cam", "kind": {"type": "virtual_cam"}}))
        ),
        "{json}"
    );
    assert_eq!(load(&json), Ok(graph));
}

/// A locked item saves `locked` (ADR-0096) and loads locked; an unlocked one saves
/// nothing, so the fixture needs no new version.
#[test]
fn a_locked_item_round_trips() {
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[Edit::ItemSetLocked {
            item_id: ItemId::new("i4"),
            locked: true,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    assert_eq!(json.matches("\"locked\": true").count(), 1, "{json}");
    assert!(!json.contains("\"locked\": false"));
    let loaded = load(&json);
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(graph.state()));
    let locked = loaded.ok().and_then(|g| {
        g.state()
            .scenes
            .iter()
            .flat_map(|s| s.items())
            .find(|i| i.id().as_str() == "i4")
            .map(|i| i.to_info().locked)
    });
    assert_eq!(locked, Some(true));
}

/// A canvas-space item saves `effects_space` (ADR-0106) and loads in canvas space; a
/// box-space one saves nothing, so the fixture needs no new version.
#[test]
fn a_canvas_space_item_round_trips() {
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[Edit::ItemSetEffectsSpace {
            item_id: ItemId::new("i4"),
            space: jstream_protocol::EffectsSpace::Canvas,
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    assert_eq!(
        json.matches("\"effects_space\": \"canvas\"").count(),
        1,
        "{json}"
    );
    assert!(!json.contains("\"effects_space\": \"box\""));
    let loaded = load(&json);
    assert_eq!(loaded.as_ref().map(Graph::state), Ok(graph.state()));
}

/// An output's bus other than the master is saved as `audio_bus`, after the buses
/// on load, and the master is left out.
#[test]
fn an_outputs_audio_bus_round_trips() {
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[Edit::OutputSetAudioBuses {
            output_id: OutputId::new("rec"),
            audio_buses: vec![BusId::new("vod")],
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let saved: Value = serde_json::from_str(&json).unwrap_or_default();
    let outputs = saved["outputs"].as_array().cloned().unwrap_or_default();
    let bus_of = |id: &str| {
        outputs
            .iter()
            .find(|o| o["id"] == id)
            .map(|o| o.get("audio_bus").cloned())
    };
    assert_eq!(bus_of("rec"), Some(Some(json!("vod"))), "{json}");
    assert_eq!(bus_of("yt"), Some(None), "{json}");
    assert_eq!(load(&json), Ok(graph));
}

/// A copy's `duplicated_from` survives a save and load, also once its original is gone,
/// and a source saved without one loads with none.
#[test]
fn clone_links_round_trip() {
    let mut graph = Graph::new().with_kinds(kinds());
    let duplicate = Edit::SourceDuplicate {
        source_id: SourceId::new("orig"),
        new_source_id: SourceId::new("copy"),
        name: "copy".into(),
    };
    let delete = Edit::SourceDelete {
        source_id: SourceId::new("orig"),
    };
    let applied = graph.apply(
        &[color("orig", None), color("plain", None), duplicate],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let applied = graph.apply(&[delete], None);
    assert!(applied.is_ok(), "{applied:?}");
    let loaded = load(&graph.to_collection_json());
    assert_eq!(loaded.as_ref(), Ok(&graph));
    let link = |id: &str| {
        loaded
            .as_ref()
            .ok()
            .and_then(|g| g.state().source(&SourceId::new(id)))
            .map(|s| s.duplicated_from().cloned())
    };
    assert_eq!(link("copy"), Some(Some(SourceId::new("orig"))));
    assert_eq!(link("plain"), Some(None));
}

/// Hotkey bindings save ordered by chord, with their actions as `hotkey.set` takes them,
/// and load back the same. A file without them (every v1 file written before they
/// existed, such as the fixture) loads with none.
#[test]
fn hotkeys_round_trip() {
    let mut graph = fixture_graph();
    assert_eq!(graph.state().hotkeys().count(), 0);
    let applied = graph.apply(
        &[
            Edit::HotkeySet {
                chord: Chord::new("Shift+F2"),
                action: Action::OutputStop {
                    output_id: OutputId::new("yt"),
                },
            },
            Edit::HotkeySet {
                chord: Chord::new("F1"),
                action: Action::SceneSwitch {
                    scene_id: SceneId::new("a"),
                    preset_id: None,
                    via: Vec::new(),
                },
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let saved: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(
        saved["hotkeys"],
        json!([
            {"chord": "F1", "action": {"type": "scene.switch", "scene_id": "a"}},
            {"chord": "Shift+F2", "action": {"type": "output.stop", "output_id": "yt"}}
        ])
    );
    assert_eq!(load(&json), Ok(graph));
}

/// A hotkey and a controller binding that set a channel save and load back (#1671): the
/// channels load before the replayed hotkeys and bindings, whose check needs them.
#[test]
fn a_hotkey_and_a_binding_that_set_a_channel_round_trip() {
    use jstream_protocol::{ChannelInfo, Finite32, Trigger};
    let mut graph = fixture_graph();
    let set = |value| Action::ChannelSetValue {
        channel_id: "holo".into(),
        value,
        fade_ms: None,
    };
    let applied = graph.apply(
        &[
            Edit::ChannelSet {
                channel: ChannelInfo::new("holo"),
            },
            Edit::HotkeySet {
                chord: Chord::new("Ctrl+Alt+KeyJ"),
                action: set(Finite32::ONE),
            },
            Edit::BindingSet {
                trigger: Trigger::MidiNote {
                    note: 40,
                    channel: None,
                    input: None,
                },
                action: set(Finite32::ZERO),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    assert_eq!(load(&graph.to_collection_json()), Ok(graph));
}

/// A chord and a trigger running several actions (ADR-0208) save one entry per action, in
/// bind order, and load back the same, the chord's labels on each of its entries.
#[test]
fn a_chord_and_a_trigger_with_several_actions_round_trip() {
    use jstream_protocol::Trigger;
    let mut graph = fixture_graph();
    let switch = Action::SceneSwitch {
        scene_id: SceneId::new("a"),
        preset_id: None,
        via: Vec::new(),
    };
    let toggle = Action::OutputToggle {
        output_id: OutputId::new("yt"),
    };
    let pad = Trigger::MidiNote {
        note: 36,
        channel: Some(10),
        input: None,
    };
    let applied = graph.apply(
        &[
            Edit::HotkeySet {
                chord: Chord::new("F9"),
                action: toggle.clone(),
            },
            Edit::HotkeySet {
                chord: Chord::new("F9"),
                action: switch.clone(),
            },
            Edit::BindingSet {
                trigger: pad.clone(),
                action: switch,
            },
            Edit::BindingSet {
                trigger: pad,
                action: toggle,
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let saved: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(
        saved["hotkeys"],
        json!([
            {"chord": "F9", "action": {"type": "output.toggle", "output_id": "yt"}},
            {"chord": "F9", "action": {"type": "scene.switch", "scene_id": "a"}}
        ])
    );
    assert_eq!(saved["bindings"].as_array().map(Vec::len), Some(2));
    assert_eq!(load(&json), Ok(graph));
}

/// A binding is checked on load as `hotkey.set` checks it: here its scene is missing.
#[test]
fn a_hotkey_naming_a_missing_scene_is_refused() {
    let file = edit_file(|v| {
        v["hotkeys"] =
            json!([{"chord": "F1", "action": {"type": "scene.switch", "scene_id": "gone"}}]);
    });
    assert_eq!(
        load(&file),
        Err(LoadError::Invalid {
            object: "hotkey `F1`".into(),
            error: Box::new(ProtocolError::NotFound {
                entity: jstream_protocol::EntityKind::Scene,
                id: "gone".into(),
            }),
        })
    );
}

#[test]
fn encoder_profiles_and_an_outputs_profile_round_trip() {
    let mut graph = fixture_graph();
    let mut profile = EncoderProfile::DEFAULT;
    profile.video.keyframe_interval_s = 4;
    let applied = graph.apply(
        &[
            Edit::EncoderCreate {
                profile_id: EncoderProfileId::new("mid"),
                name: "Middle".into(),
                profile,
            },
            Edit::OutputSetEncoder {
                output_id: OutputId::new("tw"),
                profile_id: Some(EncoderProfileId::new("mid")),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let value: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(
        // Ordered by ID, after the fixture's `hq` and `low`.
        value["encoders"][2],
        json!({"id": "mid", "name": "Middle", "profile": serde_json::to_value(profile).ok()})
    );
    assert_eq!(value["outputs"][1]["encoder_profile"], json!("mid"));
    assert_eq!(load(&json), Ok(graph));
}

/// A file saved before encoder profiles existed has neither `encoders` nor any
/// output's `encoder_profile`. It loads with no profiles, every output on the default.
#[test]
fn a_file_without_encoder_profiles_loads() {
    let file = edit_file(|v| {
        v.as_object_mut().map(|o| o.remove("encoders"));
        for output in v["outputs"].as_array_mut().into_iter().flatten() {
            output.as_object_mut().map(|o| o.remove("encoder_profile"));
        }
    });
    let Ok(graph) = load(&file) else {
        panic!("the file did not load");
    };
    assert_eq!(graph.state().encoders().len(), 0);
    assert!(
        graph
            .state()
            .outputs()
            .all(|o| o.encoder_profile().is_none())
    );
}

/// A file written before the master stage and outputs had chains (no `master`, no
/// `outputs[].filters`) loads with those chains empty and the sources' filters intact.
#[test]
fn a_file_without_master_or_output_filters_loads() {
    use jstream_protocol::FilterChain;
    let file = edit_file(|v| {
        v.as_object_mut().map(|o| o.remove("master"));
        for output in v["outputs"].as_array_mut().into_iter().flatten() {
            output.as_object_mut().map(|o| o.remove("filters"));
        }
    });
    let Ok(graph) = load(&file) else {
        panic!("the file did not load");
    };
    let state = graph.state();
    assert!(state.master().chain(FilterChain::Audio).is_empty());
    assert!(
        state
            .outputs()
            .all(|o| o.filters().chain(FilterChain::Audio).is_empty())
    );
    let Ok(full) = load(&edit_file(|_| {})) else {
        panic!("the fixture did not load");
    };
    for source in full.state().sources() {
        let Some(loaded) = state.source(source.id()) else {
            panic!("a source was lost");
        };
        assert_eq!(loaded.filters(), source.filters());
    }
}

/// A file written before sends existed (no `sends`, `buses` or `audio`): each audio
/// source keeps the master send its creation gives it, at 0 dB, rather than losing it.
#[test]
fn a_file_from_before_audio_keeps_the_master_sends() {
    let file = edit_file(|v| {
        if let Some(o) = v.as_object_mut() {
            o.remove("sends");
            o.remove("buses");
        }
        for source in v["sources"].as_array_mut().into_iter().flatten() {
            source.as_object_mut().map(|o| o.remove("audio"));
        }
    });
    let Ok(graph) = load(&file) else {
        panic!("the file did not load");
    };
    let sends: Vec<_> = graph
        .state()
        .sends()
        .map(|(source, bus, gain)| (source.as_str().to_owned(), bus.clone(), gain.get()))
        .collect();
    assert_eq!(
        sends,
        [
            ("aux".to_owned(), BusId::master(), 0.0),
            ("cam".to_owned(), BusId::master(), 0.0),
            ("cam_copy".to_owned(), BusId::master(), 0.0),
            ("desk".to_owned(), BusId::master(), 0.0),
            ("mic".to_owned(), BusId::master(), 0.0),
            ("mic_copy".to_owned(), BusId::master(), 0.0),
        ]
    );
}

/// #716: a file saved before webcams had audio gives a `webcam` no audio settings and
/// no send. It loads with the master send a new webcam gets, and its audio off, so
/// opening it never starts recording the webcam's microphone. A webcam the file gives
/// audio settings (every current file does) loads as saved.
#[test]
fn a_webcam_from_before_webcam_audio_loads_with_its_audio_off() {
    let older = edit_file(|file| {
        if let Some(sends) = file["sends"].as_array_mut() {
            sends.retain(|send| !matches!(send["source_id"].as_str(), Some("cam" | "aux")));
        }
        for source in file["sources"].as_array_mut().into_iter().flatten() {
            if matches!(source["id"].as_str(), Some("cam" | "aux")) {
                source.as_object_mut().map(|s| s.remove("audio"));
            }
        }
    });
    let Ok(graph) = load(&older) else {
        panic!("the older file did not load");
    };
    let state = graph.state();
    for id in ["cam", "aux"] {
        let source = state.source(&SourceId::new(id));
        assert_eq!(
            source.and_then(|s| s.audio()).map(|a| a.enabled),
            Some(false),
            "{id}"
        );
        assert!(
            state
                .sends()
                .any(|(source, bus, _)| source.as_str() == id && bus.is_master()),
            "{id}"
        );
    }
    // `cam_copy` kept its send in the file: as saved, its audio on.
    let copy = state.source(&SourceId::new("cam_copy"));
    assert_eq!(copy.and_then(|s| s.audio()).map(|a| a.enabled), Some(true));
    // Saved again, the webcams' audio off is written down.
    let saved = graph.to_collection_json();
    let Ok(reloaded) = load(&saved) else {
        panic!("the saved file did not load");
    };
    assert_eq!(reloaded.state(), graph.state());
}

/// A source whose master send was removed saves an empty `sends`, which tells the load
/// to remove it again.
#[test]
fn a_removed_master_send_round_trips() {
    let mut graph = Graph::new().with_kinds(kinds());
    let applied = graph.apply(
        &[
            Edit::SourceCreate {
                source_id: SourceId::new("mic"),
                name: "mic".into(),
                kind: SourceKind::Builtin { kind: "mic".into() },
                settings: jstream_protocol::Settings::default(),
                duplicated_from: None,
            },
            Edit::SendRemove {
                source_id: SourceId::new("mic"),
                bus_id: BusId::master(),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let value: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(value["sends"], json!([]));
    let loaded = load(&json);
    assert_eq!(loaded.as_ref().map(|g| g.state().sends().count()), Ok(0));
    assert_eq!(loaded.as_ref(), Ok(&graph));
}

/// #716: a webcam's audio settings are written even at their defaults, so a current
/// webcam whose master send was removed doesn't read back as one saved before webcams
/// had audio: it keeps its audio on and gets no send back.
#[test]
fn a_webcam_with_its_master_send_removed_round_trips() {
    let mut graph = Graph::new().with_kinds(kinds());
    let applied = graph.apply(
        &[
            Edit::SourceCreate {
                source_id: SourceId::new("cam"),
                name: "cam".into(),
                kind: SourceKind::Builtin {
                    kind: "webcam".into(),
                },
                settings: jstream_protocol::Settings::default(),
                duplicated_from: None,
            },
            Edit::SendRemove {
                source_id: SourceId::new("cam"),
                bus_id: BusId::master(),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let value: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(value["sends"], json!([]));
    assert_eq!(value["sources"][0]["audio"]["enabled"], json!(true));
    let loaded = load(&json);
    assert_eq!(loaded.as_ref().map(|g| g.state().sends().count()), Ok(0));
    assert_eq!(
        loaded
            .as_ref()
            .ok()
            .and_then(|g| g.state().source(&SourceId::new("cam")))
            .and_then(|s| s.audio())
            .map(|a| a.enabled),
        Some(true)
    );
    assert_eq!(loaded.as_ref(), Ok(&graph));
}

/// A file saved before video mixes existed has neither `video_mixes` nor any output's
/// `video_mix`. It loads with no mixes, every output showing none.
#[test]
fn a_file_without_video_mixes_loads() {
    let file = edit_file(|v| {
        v.as_object_mut().map(|o| o.remove("video_mixes"));
        for output in v["outputs"].as_array_mut().into_iter().flatten() {
            output.as_object_mut().map(|o| o.remove("video_mix"));
        }
    });
    let Ok(graph) = load(&file) else {
        panic!("the file did not load");
    };
    assert_eq!(graph.state().video_mixes().len(), 0);
    assert!(graph.state().outputs().all(|o| o.video_mix().is_none()));
}

/// A mix is rebuilt with `video_mix.create`, so one showing a scene the file lacks is
/// refused, and so is an output naming a mix the file lacks.
#[test]
fn mixes_and_outputs_naming_missing_objects_are_refused() {
    let file = edit_file(|v| v["video_mixes"][1]["mix"]["input"]["scene_id"] = json!("gone"));
    assert!(
        matches!(load(&file), Err(LoadError::Invalid { ref object, .. }) if object == "video mix `side`"),
        "{:?}",
        load(&file)
    );
    let file = edit_file(|v| v["outputs"][0]["video_mix"] = json!("gone"));
    assert!(
        matches!(load(&file), Err(LoadError::Invalid { ref object, .. }) if object == "output `rec`"),
        "{:?}",
        load(&file)
    );
}

/// #362: a source whose settings draw a bus loads: the buses are made before the
/// sources, so the reference finds its bus.
#[test]
fn a_source_drawing_a_bus_round_trips() {
    let mut graph = Graph::new().with_kinds(kinds());
    let applied = graph.apply(
        &[
            Edit::BusCreate {
                bus_id: BusId::new("vod"),
                name: "VOD".into(),
            },
            Edit::SourceCreate {
                source_id: SourceId::new("wave"),
                name: "wave".into(),
                kind: SourceKind::Builtin {
                    kind: "scope".into(),
                },
                settings: [("audio", json!({"type": "bus", "bus_id": "vod"}))]
                    .into_iter()
                    .collect(),
                duplicated_from: None,
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let loaded = load(&graph.to_collection_json());
    assert_eq!(loaded.as_ref(), Ok(&graph));
}

#[test]
fn an_output_naming_a_missing_profile_is_refused() {
    let file = edit_file(|v| v["outputs"][0]["encoder_profile"] = json!("gone"));
    assert!(
        matches!(load(&file), Err(LoadError::Invalid { ref object, .. }) if object == "output `rec`"),
        "{:?}",
        load(&file)
    );
}

#[test]
fn a_loaded_collection_keeps_editing_from_its_rev() {
    let Ok(mut graph) = load(V1) else {
        panic!("the fixture did not load");
    };
    let applied = graph.apply(
        &[Edit::SourceDelete {
            source_id: SourceId::new("a_tint"),
        }],
        Some(Rev(2)),
    );
    assert_eq!(applied.map(|a| a.rev), Ok(Rev(3)));
}

#[test]
fn unsupported_versions_are_refused() {
    for (version, found) in [
        (Value::Null, 0),
        (json!(0), 0),
        (json!("1"), 0),
        (json!(SCHEMA_VERSION + 1), u64::from(SCHEMA_VERSION) + 1),
        (json!(u64::MAX), u64::MAX),
    ] {
        let file = edit_file(|v| v["schema_version"] = version.clone());
        assert_eq!(load(&file), Err(LoadError::Version { found }), "{version}");
    }
    let file = edit_file(|v| {
        v.as_object_mut().map(|o| o.remove("schema_version"));
    });
    assert_eq!(load(&file), Err(LoadError::Version { found: 0 }));
}

#[test]
fn malformed_files_are_refused() {
    let unknown = edit_file(|v| v["scenes"][0]["opacity"] = json!(1));
    let missing = edit_file(|v| {
        v["scenes"][0].as_object_mut().map(|o| o.remove("items"));
    });
    for file in ["", "{", "[]", "null", unknown.as_str(), missing.as_str()] {
        assert!(
            matches!(
                load(file),
                Err(LoadError::Parse(_) | LoadError::Version { .. })
            ),
            "{file}"
        );
    }
}

#[test]
fn a_collection_an_edit_would_refuse_is_refused() {
    let dangling = edit_file(|v| v["scenes"][1]["items"][0]["source_id"] = json!("gone"));
    assert!(
        matches!(
            load(&dangling),
            Err(LoadError::Invalid { ref object, ref error })
                if object.starts_with("item `")
                    && matches!(**error, ProtocolError::NotFound { .. })
        ),
        "{:?}",
        load(&dangling)
    );

    // `z_base` follows `a_tint`, which follows `z_base`.
    let cycle = edit_file(|v| {
        v["sources"][3]["settings"]["follow"] = json!({"type": "source", "source_id": "a_tint"});
    });
    assert!(
        matches!(load(&cycle), Err(LoadError::Invalid { .. })),
        "{:?}",
        load(&cycle)
    );

    // A source of a kind this graph doesn't describe is kept as saved (#1412), as a
    // filter of one is: a shader source loads before its pack.
    let unknown_kind = edit_file(|v| v["sources"][0]["kind"]["kind"] = json!("hologram"));
    let kept = load(&unknown_kind).expect("a missing kind's source loads");
    let source = kept
        .state()
        .source(&SourceId::new("a_tint"))
        .expect("a_tint");
    assert_eq!(
        source.kind(),
        &SourceKind::Builtin {
            kind: "hologram".into()
        }
    );

    // Output `tw`.
    let bad_url = edit_file(|v| {
        v["outputs"][1]["kind"]["target"]["url"] = json!("rtmp://user:key@host/live");
    });
    assert!(
        matches!(load(&bad_url), Err(LoadError::Invalid { ref object, .. }) if object.starts_with("output `")),
        "{:?}",
        load(&bad_url)
    );
}

/// Scene filters and item effects load through `filter.add`'s checks: a video chain of
/// `video_filter` kinds whose references exist.
#[test]
fn scene_filters_and_item_effects_are_checked() {
    let edit_v2 = |edit: &dyn Fn(&mut Value)| {
        let mut value: Value = serde_json::from_str(V2).unwrap_or_default();
        edit(&mut value);
        value.to_string()
    };
    assert_eq!(load(&edit_v2(&|_| {})).map(|g| g.rev()), Ok(Rev(3)));
    // Scene `a` is second in the file and holds `grade`; item `i4` in scene `b` holds
    // `edge`.
    let audio = edit_v2(&|v| {
        let filters = v["scenes"][1]["filters"]
            .as_object_mut()
            .and_then(|f| f.remove("video"));
        v["scenes"][1]["filters"]["audio"] = filters.unwrap_or_default();
    });
    let missing = edit_v2(&|v| {
        v["scenes"][0]["items"][0]["effects"][0]["settings"]["tint"]["source_id"] = json!("gone");
    });
    let not_a_filter =
        edit_v2(&|v| v["scenes"][0]["items"][0]["effects"][0]["kind"] = json!("gain"));
    for (file, of) in [
        (audio, "filter `grade` of scene `a`"),
        (missing, "filter `edge` of item `i4`"),
        (not_a_filter, "filter `edge` of item `i4`"),
    ] {
        assert!(
            matches!(load(&file), Err(LoadError::Invalid { ref object, .. }) if object == of),
            "{of}: {:?}",
            load(&file)
        );
    }
}

/// A file saved before bus monitors (protocol 0.42) loads with none, and a monitor whose
/// tap this version doesn't know is refused as its edit would be.
#[test]
fn a_file_without_monitors_loads_and_an_unknown_tap_is_refused() {
    let older = edit_file(|v| {
        for bus in v["buses"].as_array_mut().into_iter().flatten() {
            bus.as_object_mut().map(|b| b.remove("monitor"));
        }
    });
    assert!(!older.contains("\"monitor\""));
    let loaded = load(&older);
    assert!(loaded.is_ok(), "{loaded:?}");
    if let Ok(graph) = loaded {
        assert!(graph.state().buses().all(|bus| bus.monitor().is_none()));
    }
    let later = edit_file(|v| v["buses"][1]["monitor"]["tap"] = json!("pre_master"));
    assert!(
        matches!(load(&later), Err(LoadError::Invalid { ref object, .. }) if object == "bus `vod`"),
        "{:?}",
        load(&later)
    );
}

#[test]
fn a_source_saved_by_another_kind_version_is_refused() {
    let file = edit_file(|v| v["sources"][0]["kind_version"] = json!(1));
    assert_eq!(
        load(&file),
        Err(LoadError::KindVersion {
            object: "source `a_tint`".into(),
            kind: "color".into(),
            saved: 1,
            current: 2,
        })
    );
}

#[test]
fn errors_name_the_object_but_not_its_values() {
    let file = edit_file(|v| {
        v["outputs"][1]["kind"]["target"]["url"] = json!("rtmp://user:secret-key@host/live");
    });
    let message = load(&file).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(message.starts_with("output `"), "{message}");
    assert!(!message.contains("secret"), "{message}");
}

/// The migration machinery, with stand-ins for versions 1 to 3: an old file runs every
/// later migration in order, a current one runs none, and a failure names its version.
#[test]
fn migrations_run_in_order_from_the_file_version() {
    let to_2: Migration = |v| {
        v["log"] = json!("2");
        Ok(())
    };
    let to_3: Migration = |v| match v["log"].as_str() {
        Some(log) => {
            v["log"] = json!(format!("{log}3"));
            Ok(())
        }
        None => Err("no log".into()),
    };
    let migrations = [to_2, to_3];
    let mut old = json!({"schema_version": 1});
    assert_eq!(migrate_with(&mut old, &migrations), Ok(()));
    assert_eq!(old, json!({"schema_version": 3, "log": "23"}));

    let mut current = json!({"schema_version": 3, "log": "x"});
    assert_eq!(migrate_with(&mut current, &migrations), Ok(()));
    assert_eq!(current, json!({"schema_version": 3, "log": "x"}));

    let mut broken = json!({"schema_version": 2});
    assert_eq!(
        migrate_with(&mut broken, &migrations),
        Err(LoadError::Migration {
            from: 2,
            reason: "no log".into()
        })
    );

    let mut newer = json!({"schema_version": 4});
    assert_eq!(
        migrate_with(&mut newer, &migrations),
        Err(LoadError::Version { found: 4 })
    );
}

/// Each item has exactly one placement form, and the canvas and a geometry pass the
/// same checks as their edits.
#[test]
fn placements_and_the_canvas_are_checked() {
    // `i4` in scene `b` has a geometry; `i3` in scene `a` a legacy transform.
    let both = edit_file(|v| {
        v["scenes"][0]["items"][0]["transform"] = v["scenes"][1]["items"][0]["transform"].clone();
    });
    let neither = edit_file(|v| {
        v["scenes"][0]["items"][0]
            .as_object_mut()
            .map(|o| o.remove("geometry"));
    });
    for file in [both, neither] {
        assert_eq!(
            load(&file),
            Err(LoadError::Parse(
                "item `i4`: exactly one of `transform` and `geometry` must be set".into()
            ))
        );
    }

    let flat = edit_file(|v| v["scenes"][0]["items"][0]["geometry"]["size"]["height"] = json!(0.0));
    assert!(
        matches!(load(&flat), Err(LoadError::Invalid { ref object, .. }) if object == "item `i4`"),
        "{:?}",
        load(&flat)
    );

    let canvas = edit_file(|v| v["canvas"]["width"] = json!(0));
    assert!(
        matches!(load(&canvas), Err(LoadError::Invalid { ref object, .. }) if object == "the canvas"),
        "{:?}",
        load(&canvas)
    );
}

/// `i4`'s stored geometry in a loaded collection.
fn i4_geometry(graph: &Graph) -> jstream_protocol::ItemGeometry {
    match graph
        .state()
        .scenes
        .first()
        .and_then(|scene| scene.items.first())
        .map(|item| item.placement)
    {
        Some(crate::Placement::Geometry(geometry)) => geometry,
        other => panic!("`i4` has a geometry, not {other:?}"),
    }
}

/// A geometry's flips are stored only when set, and a file without them loads unflipped.
#[test]
fn a_geometry_flip_round_trips_and_defaults_to_false() {
    let graph = load(V1).expect("the fixture loads");
    let geometry = i4_geometry(&graph);
    assert!(geometry.flip_h && !geometry.flip_v);

    let unflipped = edit_file(|v| {
        v["scenes"][0]["items"][0]["geometry"]
            .as_object_mut()
            .map(|o| o.remove("flip_h"));
    });
    let graph = load(&unflipped).expect("loads without the flip");
    let geometry = i4_geometry(&graph);
    assert!(!geometry.flip_h && !geometry.flip_v);
    assert!(!graph.to_collection_json().contains("flip_"));
}

/// An item's opacity and blend load through `item.add`'s checks, which take every blend
/// mode. A version 1 file's
/// `effects` loads only empty, and holds no scene `filters`: its migration refuses both.
#[test]
fn opacity_blend_and_reserved_effects_are_checked() {
    let empty = edit_file(|v| v["scenes"][0]["items"][0]["effects"] = json!([]));
    assert_eq!(load(&empty).map(|g| g.rev()), Ok(Rev(2)));
    let effect = edit_file(|v| v["scenes"][0]["items"][0]["effects"] = json!([{"kind": "blur"}]));
    assert_eq!(
        load(&effect),
        Err(LoadError::Migration {
            from: 1,
            reason: "a version 1 item's `effects` must be empty".into()
        })
    );
    let filters = edit_file(|v| v["scenes"][0]["filters"] = json!({}));
    assert_eq!(
        load(&filters),
        Err(LoadError::Migration {
            from: 1,
            reason: "a version 1 scene has no `filters`".into()
        })
    );
    let file = edit_file(|v| v["scenes"][0]["items"][0]["opacity"] = json!(4.5));
    assert!(
        matches!(load(&file), Err(LoadError::Invalid { ref object, .. }) if object == "item `i4`"),
        "{:?}",
        load(&file)
    );
    // Every mode is drawn (ADR-0082), so one loads and is written back.
    let file = edit_file(|v| v["scenes"][0]["items"][0]["blend"] = json!("multiply"));
    let graph = load(&file).expect("a multiply item loads");
    assert!(
        graph
            .to_collection_json()
            .contains("\"blend\": \"multiply\"")
    );
}

/// R-SEC-001: a malformed file's error never quotes a value from it, so it is safe to
/// log even when a credential sits where a number or a known field should be.
#[test]
fn parse_errors_quote_nothing_from_the_file() {
    let secret = "rtmp://user:passSECRET@host/live";
    let wrong_type = edit_file(|v| v["canvas"]["width"] = json!(secret));
    let unknown_key = edit_file(|v| v["scenes"][0][secret] = json!(1));
    // An unknown container parses (as `Unknown`) and is refused by the edit check.
    let unknown_variant = edit_file(|v| v["outputs"][0]["kind"]["container"] = json!(secret));
    let unknown_tag = edit_file(|v| v["sources"][1]["kind"]["type"] = json!(secret));
    let syntax = format!("{{\"schema_version\": 1, \"rev\": {secret}}}");
    for file in [
        wrong_type,
        unknown_key,
        unknown_variant,
        unknown_tag,
        syntax,
    ] {
        let error = load(&file);
        assert!(error.is_err(), "{file}");
        let message = error.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!message.contains("SECRET"), "{message}");
    }
    let missing = edit_file(|v| {
        v.as_object_mut().map(|o| o.remove("canvas"));
    });
    assert_eq!(
        load(&missing),
        Err(LoadError::Parse("missing field `canvas`".into()))
    );
}

/// #1209: a file that still stores the old stock Cut (300 ms, ease-in-out, unchanged)
/// loads it as an instant cut. A cut someone retimed keeps its duration.
#[test]
fn an_old_stock_cut_loads_as_an_instant_cut() {
    use jstream_protocol::TransitionPresetId;
    let mut value: Value = serde_json::from_str(V6).expect("v6");
    value["transitions"] = json!({
        "presets": [{
            "id": "cut",
            "name": "Cut",
            "kind": "cut",
            "kind_version": 1,
            "duration_ms": 300,
            "easing": "ease_in_out"
        }],
        "default": "cut"
    });
    let loaded = load(&value.to_string()).expect("the old stock cut loads");
    let preset = loaded
        .state()
        .preset(&TransitionPresetId::new("cut"))
        .expect("cut");
    assert_eq!(preset.duration_ms(), 0);

    value["transitions"]["presets"][0]["duration_ms"] = json!(500);
    let kept = load(&value.to_string()).expect("a retimed cut loads");
    assert_eq!(
        kept.state()
            .preset(&TransitionPresetId::new("cut"))
            .expect("cut")
            .duration_ms(),
        500,
        "a duration someone set is kept; a switch still cuts because the kind is cut"
    );
}

/// Presets, the default, scene overrides and item settings survive a save and load,
/// including a collection that deleted the initial `cut` preset.
#[test]
fn transitions_round_trip() {
    use jstream_protocol::{Easing, Glide, ItemId, ItemTransition, TransitionPresetId};
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("smooth"),
                name: "Smooth move".into(),
                kind: "move".into(),
                duration_ms: 600,
                easing: Easing::EaseInOut,
                settings: [("unmatched", json!("slide"))].into_iter().collect(),
            },
            Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("smooth"),
            },
            Edit::TransitionDelete {
                preset_id: TransitionPresetId::new("cut"),
            },
            Edit::SceneSetTransitions {
                scene_id: SceneId::new("a"),
                transition_in: None,
                transition_out: Some(TransitionPresetId::new("smooth")),
            },
            Edit::ItemSetTransition {
                item_id: ItemId::new("i1"),
                transition: ItemTransition {
                    delay_ms: 40,
                    glide: Glide::Never,
                    ..ItemTransition::default()
                },
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let value: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(
        value["transitions"],
        json!({
            "presets": [{
                "id": "smooth",
                "name": "Smooth move",
                "kind": "move",
                "kind_version": 1,
                "duration_ms": 600,
                "easing": "ease_in_out",
                "settings": {"camera_path": "line", "stagger_ms": 0, "unmatched": "slide"},
            }],
            "default": "smooth",
        })
    );
    assert_eq!(load(&json), Ok(graph.clone()));

    // The initial preset kept, but changed, loads changed.
    let applied = graph.apply(
        &[
            Edit::TransitionCreate {
                preset_id: TransitionPresetId::new("cut"),
                name: "Quick fade".into(),
                kind: "fade".into(),
                duration_ms: 250,
                easing: Easing::Linear,
                settings: Default::default(),
            },
            Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new("cut"),
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    assert_eq!(load(&graph.to_collection_json()), Ok(graph));
}

#[test]
fn a_preset_saved_by_another_kind_version_is_refused() {
    let mut graph = fixture_graph();
    let applied = graph.apply(
        &[Edit::TransitionCreate {
            preset_id: jstream_protocol::TransitionPresetId::new("f"),
            name: "F".into(),
            kind: "fade".into(),
            duration_ms: 300,
            easing: jstream_protocol::Easing::EaseOut,
            settings: Default::default(),
        }],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let mut value: Value = serde_json::from_str(&graph.to_collection_json()).unwrap_or_default();
    value["transitions"]["presets"][1]["kind_version"] = json!(7);
    assert_eq!(
        load(&value.to_string()).err(),
        Some(LoadError::KindVersion {
            object: "transition `f`".into(),
            kind: "fade".into(),
            saved: 7,
            current: 1,
        })
    );
}

/// Folders, labels and organisation metadata survive a save and load (ADR-0024 §3 and
/// §4), also with a folder ahead of its parent in folder order, and a collection without
/// them saves none of their fields.
#[test]
fn folders_labels_and_metadata_round_trip() {
    let mut graph = fixture_graph();
    // A recording output's `"folder": true` (ADR-0262) is not a folder ID.
    let plain = graph.to_collection_json().replace("\"folder\": true", "");
    for field in [
        "folders",
        "labels",
        "folder",
        "favourite",
        "show_in_multiview",
        "include_audio",
        "background",
    ] {
        assert!(
            !plain.contains(&format!("\"{field}\"")),
            "{field} in {plain}"
        );
    }
    let applied = graph.apply(
        &[
            Edit::FolderCreate {
                scene_id: None,
                folder_id: FolderId::new("shows"),
                name: "Shows".into(),
                parent: None,
            },
            Edit::FolderCreate {
                scene_id: None,
                folder_id: FolderId::new("intros"),
                name: "Intros".into(),
                parent: Some(FolderId::new("shows")),
            },
            Edit::FolderReorder {
                folder_id: FolderId::new("intros"),
                index: 0,
            },
            Edit::SceneSetFolder {
                scene_id: SceneId::new("a"),
                folder_id: Some(FolderId::new("intros")),
            },
            Edit::LabelCreate {
                label_id: LabelId::new("sponsor"),
                name: "Sponsor".into(),
                color: "#ff8800".into(),
                icon: Some("megaphone".into()),
            },
            Edit::SceneSetMeta {
                scene_id: SceneId::new("a"),
                meta: SceneMeta {
                    labels: vec![LabelId::new("sponsor")],
                    icon: Some("star".into()),
                    color: Some("#1e1e2e".into()),
                    favourite: true,
                    show_in_multiview: false,
                },
            },
            Edit::SceneSetOptions {
                scene_id: SceneId::new("a"),
                options: SceneOptions {
                    include_audio: false,
                    background: Some("#0f111580".into()),
                    keep_warm: false,
                    share_space: false,
                    reflections: false,
                    resolution: None,
                    size: None,
                },
            },
            Edit::SourceSetMeta {
                source_id: SourceId::new("cam"),
                meta: SourceMeta {
                    labels: vec![LabelId::new("sponsor")],
                    favourite: true,
                },
            },
        ],
        None,
    );
    assert!(applied.is_ok(), "{applied:?}");
    let json = graph.to_collection_json();
    let saved: Value = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(
        saved["folders"],
        json!([
            {"id": "intros", "name": "Intros", "parent": "shows"},
            {"id": "shows", "name": "Shows"}
        ])
    );
    assert_eq!(
        saved["labels"],
        json!([{"id": "sponsor", "name": "Sponsor", "color": "#ff8800", "icon": "megaphone"}])
    );
    let scene = saved["scenes"]
        .as_array()
        .and_then(|scenes| scenes.iter().find(|s| s["id"] == "a"));
    assert_eq!(scene.map(|s| &s["labels"]), Some(&json!(["sponsor"])));
    assert_eq!(scene.map(|s| &s["include_audio"]), Some(&json!(false)));
    assert_eq!(scene.map(|s| &s["background"]), Some(&json!("#0f111580")));
    assert_eq!(load(&json), Ok(graph));
}

/// A scene filed in a folder the file doesn't have is refused, naming the scene.
#[test]
fn a_scene_in_a_missing_folder_is_refused() {
    let json = edit_file(|file| file["scenes"][0]["folder"] = json!("nope"));
    match load(&json) {
        Err(LoadError::Invalid { object, error }) => {
            assert!(object.starts_with("scene `"), "{object}");
            assert!(
                matches!(*error, ProtocolError::NotFound { .. }),
                "{error:?}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// A version 2 file has no overridden effects (ADR-0088): its migration refuses one,
/// and upgrades every other override unchanged.
#[test]
fn a_version_2_override_has_no_effects() {
    let mut value: Value = serde_json::from_str(V3).unwrap_or_default();
    value["schema_version"] = json!(2);
    let k = value["scenes"]
        .as_array()
        .and_then(|scenes| scenes.iter().position(|s| s["id"] == "k"))
        .expect("the v3 fixture has keyframe scene `k`");
    assert_eq!(
        load(&value.to_string()).map(|g| g.rev()),
        Err(LoadError::Migration {
            from: 2,
            reason: "a version 2 keyframe override has no `effects`".into()
        })
    );
    value["scenes"][k]["overrides"][0]
        .as_object_mut()
        .map(|o| o.remove("effects"));
    assert_eq!(load(&value.to_string()).map(|g| g.rev()), Ok(Rev(4)));
}

/// A version 3 file has no motion (ADR-0099): its migration refuses an item's or an
/// override's, and upgrades everything else unchanged.
#[test]
fn a_version_3_file_has_no_motion() {
    let mut value: Value = serde_json::from_str(V4).unwrap_or_default();
    value["schema_version"] = json!(3);
    let scene = |value: &Value, id: &str| {
        value["scenes"]
            .as_array()
            .and_then(|scenes| scenes.iter().position(|s| s["id"] == id))
            .expect("the v4 fixture has the scene")
    };
    let (b, k) = (scene(&value, "b"), scene(&value, "k"));
    assert_eq!(
        load(&value.to_string()).map(|g| g.rev()),
        Err(LoadError::Migration {
            from: 3,
            reason: "a version 3 item has no `motion`".into()
        })
    );
    value["scenes"][b]["items"][0]
        .as_object_mut()
        .map(|o| o.remove("motion"));
    assert_eq!(
        load(&value.to_string()).map(|g| g.rev()),
        Err(LoadError::Migration {
            from: 3,
            reason: "a version 3 keyframe override has no `motion`".into()
        })
    );
    value["scenes"][k]["overrides"][0]
        .as_object_mut()
        .map(|o| o.remove("motion"));
    assert_eq!(load(&value.to_string()).map(|g| g.rev()), Ok(Rev(5)));
}
