//! Unit tests for edit application, validation and inverses, and the undo property test.

use crate::{Graph, Placement};
use jstream_protocol::{
    AudioFollow, BlendMode, BusId, Canvas, Crop, DeleteTarget, Edit, EffectsSpace, EncoderProfile,
    EncoderProfileId, EntityKind, Finite32, FitMode, ItemGeometry, ItemId, ItemTransform,
    KindCategory, KindDescriptor, Media, MixInput, MixResolution, OutputId, OutputInfo, OutputKind,
    ParamDescriptor, ParamType, PlacementForm, ProtocolError, Query, QueryResult, RecordContainer,
    Rev, RtmpTarget, SceneId, SceneRole, Settings, Size, SourceAudio, SourceId, SourceKind, Vec2,
    VideoMix, VideoMixId,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn param(id: &str, ty: ParamType, default: Value) -> ParamDescriptor {
    ParamDescriptor {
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
    }
}

/// The kinds the tests create: `color`, a video kind with a scalar, a reference of each
/// sort, and an asset; `tone`, an audio kind with no parameters; `scope`, a video kind that
/// draws a bus (as `waveform` and `spectrum` do); and the filter kinds `tint` (video, with
/// a scene reference), `follow_pointer` (the follow camera), `gain` (audio) and `look`
/// (video, with a list setting).
fn kinds() -> Vec<KindDescriptor> {
    vec![
        KindDescriptor {
            kind_id: "color".into(),
            category: KindCategory::Source,
            name: "Colour".into(),
            version: 1,
            video: true,
            audio: false,
            max_outset_px: None,
            params: vec![
                param(
                    "color",
                    ParamType::Color { alpha: true },
                    json!("#000000ff"),
                ),
                param(
                    "size",
                    ParamType::Int {
                        min: Some(1),
                        max: Some(100),
                        step: None,
                        unit: None,
                    },
                    json!(10),
                ),
                param("mask", ParamType::Scene, Value::Null),
                param("follow", ParamType::Source { media: None }, Value::Null),
                param(
                    "duck",
                    ParamType::Source {
                        media: Some(Media::Audio),
                    },
                    Value::Null,
                ),
                param("file", ParamType::Asset { accept: vec![] }, Value::Null),
            ],
        },
        KindDescriptor {
            kind_id: "tone".into(),
            category: KindCategory::Source,
            name: "Tone".into(),
            version: 1,
            video: false,
            audio: true,
            max_outset_px: None,
            params: vec![],
        },
        KindDescriptor {
            kind_id: "scope".into(),
            category: KindCategory::Source,
            name: "Scope".into(),
            version: 1,
            video: true,
            audio: false,
            max_outset_px: None,
            params: vec![param("audio", ParamType::Bus, Value::Null)],
        },
        KindDescriptor {
            kind_id: "tint".into(),
            category: KindCategory::VideoFilter,
            name: "Tint".into(),
            version: 1,
            video: true,
            audio: false,
            max_outset_px: None,
            params: vec![
                param(
                    "amount",
                    ParamType::Float {
                        min: Some(0.0),
                        max: Some(1.0),
                        step: None,
                        unit: None,
                    },
                    json!(1.0),
                ),
                param("mask", ParamType::Scene, Value::Null),
            ],
        },
        KindDescriptor {
            kind_id: "gain".into(),
            category: KindCategory::AudioFilter,
            name: "Gain".into(),
            version: 1,
            video: false,
            audio: true,
            max_outset_px: None,
            params: vec![param(
                "gain_db",
                ParamType::Float {
                    min: Some(-60.0),
                    max: Some(24.0),
                    step: None,
                    unit: Some("dB".into()),
                },
                json!(0.0),
            )],
        },
        KindDescriptor {
            kind_id: "look".into(),
            category: KindCategory::VideoFilter,
            name: "Look".into(),
            version: 1,
            video: true,
            audio: false,
            max_outset_px: None,
            params: vec![param(
                "blend",
                ParamType::Enum {
                    options: ["add", "multiply", "screen"]
                        .map(|v| jstream_protocol::EnumOption {
                            value: v.into(),
                            label: v.into(),
                        })
                        .to_vec(),
                },
                json!("multiply"),
            )],
        },
        jstream_protocol::follow_pointer_descriptor(),
    ]
}

fn graph() -> Graph {
    Graph::new().with_kinds(kinds())
}

fn settings(entries: &[(&str, Value)]) -> Settings {
    entries.iter().map(|(k, v)| (*k, v.clone())).collect()
}

fn scene_ref(id: &str) -> Value {
    json!({"type": "scene", "scene_id": id})
}

fn source_ref(id: &str) -> Value {
    json!({"type": "source", "source_id": id})
}

fn set_settings(source: &str, patch: &[(&str, Value)]) -> Edit {
    Edit::SourceSetSettings {
        source_id: SourceId::new(source),
        patch: settings(patch),
    }
}

fn scene_create(id: &str) -> Edit {
    Edit::SceneCreate {
        scene_id: SceneId::new(id),
        name: format!("Scene {id}"),
        role: None,
    }
}

fn builtin(id: &str) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: format!("Source {id}"),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: Settings::new(),
        duplicated_from: None,
    }
}

fn scene_source(id: &str, scene: &str) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: format!("Nested {scene}"),
        kind: SourceKind::Scene {
            scene_id: SceneId::new(scene),
        },
        settings: Settings::new(),
        duplicated_from: None,
    }
}

fn add(scene: &str, item: &str, source: &str) -> Edit {
    Edit::ItemAdd {
        scene_id: SceneId::new(scene),
        item_id: ItemId::new(item),
        source_id: SourceId::new(source),
        transform: None,
        geometry: None,
        opacity: None,
        blend: None,
    }
}

fn target(url: &str) -> RtmpTarget {
    RtmpTarget::Generic { url: url.into() }
}

fn output_create(id: &str, url: &str) -> Edit {
    Edit::OutputCreate {
        output_id: OutputId::new(id),
        kind: OutputKind::Rtmp {
            target: target(url),
        },
    }
}

fn record_create(id: &str, path: &str) -> Edit {
    Edit::OutputCreate {
        output_id: OutputId::new(id),
        kind: OutputKind::Record {
            path: path.into(),
            container: RecordContainer::Mp4,
            folder: false,
        },
    }
}

fn output_url(graph: &Graph, id: &str) -> Option<String> {
    match graph.state().output(&OutputId::new(id))?.kind() {
        OutputKind::Rtmp {
            target: RtmpTarget::Generic { url },
        } => Some(url.clone()),
        _ => None,
    }
}

/// Applies `edits` and checks the result, then that the inverse restores the state.
fn apply_ok(graph: &mut Graph, edits: Vec<Edit>) -> crate::Applied {
    let before = graph.clone();
    let applied = graph.apply(&edits, Some(before.rev())).expect("applies");
    assert_eq!(applied.rev, Rev(before.rev().0 + 1));
    assert_eq!(graph.rev(), applied.rev);
    let mut undone = graph.clone();
    undone
        .apply(&applied.inverse.edits, Some(applied.rev))
        .expect("inverse applies");
    assert_eq!(undone.state(), before.state(), "inverse of {edits:?}");
    applied
}

/// Applies `edits`, expects `error`, and checks nothing changed.
fn apply_err(graph: &mut Graph, edits: Vec<Edit>) -> ProtocolError {
    let before = graph.clone();
    let error = graph.apply(&edits, None).expect_err("is rejected");
    assert_eq!(graph, &before, "a failed batch changed the graph");
    error
}

fn invalid_reason(error: ProtocolError) -> (String, String) {
    match error {
        ProtocolError::InvalidArgument { field, reason, .. } => (field, reason),
        other => panic!("expected invalid_argument, got {other:?}"),
    }
}

/// Scenes a, b, c; builtin sources cam and mic; scene sources for each scene.
fn fixture() -> Graph {
    let mut graph = graph();
    apply_ok(
        &mut graph,
        vec![
            scene_create("a"),
            scene_create("b"),
            scene_create("c"),
            builtin("cam"),
            builtin("mic"),
            scene_source("sa", "a"),
            scene_source("sb", "b"),
            scene_source("sc", "c"),
        ],
    );
    graph
}

#[test]
fn starts_empty_at_rev_zero() {
    let graph = Graph::new();
    assert_eq!(graph.rev(), Rev(0));
    assert!(graph.state().scenes().is_empty());
    assert_eq!(graph.state().sources().len(), 0);
}

#[test]
fn a_batch_bumps_rev_by_one() {
    let mut graph = fixture();
    assert_eq!(graph.rev(), Rev(1));
    let applied = apply_ok(
        &mut graph,
        vec![add("a", "i1", "cam"), add("a", "i2", "cam")],
    );
    assert_eq!(applied.rev, Rev(2));
}

#[test]
fn stale_expected_rev_is_rejected() {
    let mut graph = fixture();
    let error = graph.apply(&[scene_create("d")], Some(Rev(0)));
    assert_eq!(
        error,
        Err(ProtocolError::RevConflict {
            expected: Rev(0),
            current: Rev(1)
        })
    );
    assert!(graph.state().scene(&SceneId::new("d")).is_none());
    assert_eq!(graph.rev(), Rev(1));
}

#[test]
fn empty_batch_is_rejected() {
    let mut graph = fixture();
    assert_eq!(apply_err(&mut graph, vec![]), ProtocolError::EmptyBatch);
}

#[test]
fn a_failing_edit_rolls_back_the_whole_batch() {
    let mut graph = fixture();
    let error = apply_err(
        &mut graph,
        vec![
            scene_create("d"),
            add("d", "i1", "cam"),
            add("zz", "i2", "cam"),
        ],
    );
    assert_eq!(
        error,
        ProtocolError::NotFound {
            entity: EntityKind::Scene,
            id: "zz".into()
        }
    );
}

#[test]
fn later_edits_see_earlier_ones() {
    let mut graph = graph();
    apply_ok(
        &mut graph,
        vec![scene_create("s"), builtin("cam"), add("s", "i", "cam")],
    );
    assert_eq!(graph.state().scenes()[0].items().len(), 1);
}

#[test]
fn duplicate_ids_are_rejected() {
    let mut graph = fixture();
    apply_ok(&mut graph, vec![add("a", "i1", "cam")]);
    let cases = [
        (scene_create("a"), EntityKind::Scene, "a"),
        (builtin("cam"), EntityKind::Source, "cam"),
        (add("b", "i1", "mic"), EntityKind::Item, "i1"),
        (
            Edit::SourceDuplicate {
                source_id: SourceId::new("cam"),
                new_source_id: SourceId::new("mic"),
                name: "x".into(),
            },
            EntityKind::Source,
            "mic",
        ),
    ];
    for (edit, entity, id) in cases {
        assert_eq!(
            apply_err(&mut graph, vec![edit]),
            ProtocolError::AlreadyExists {
                entity,
                id: id.into()
            }
        );
    }
}

#[test]
fn missing_objects_are_not_found() {
    let mut graph = fixture();
    let cases = [
        (
            Edit::SceneRename {
                scene_id: SceneId::new("x"),
                name: "n".into(),
            },
            EntityKind::Scene,
        ),
        (add("a", "i", "x"), EntityKind::Source),
        (
            Edit::ItemRemove {
                item_id: ItemId::new("x"),
            },
            EntityKind::Item,
        ),
        (
            Edit::SourceDelete {
                source_id: SourceId::new("x"),
            },
            EntityKind::Source,
        ),
        (scene_source("s", "x"), EntityKind::Scene),
    ];
    for (edit, entity) in cases {
        assert_eq!(
            apply_err(&mut graph, vec![edit]),
            ProtocolError::NotFound {
                entity,
                id: "x".into()
            }
        );
    }
}

#[test]
fn invalid_arguments_name_the_field() {
    let mut graph = fixture();
    let cases = [
        (
            Edit::SceneCreate {
                scene_id: SceneId::new(""),
                name: "n".into(),
                role: None,
            },
            "edits.0.scene_id",
        ),
        (
            Edit::SceneRename {
                scene_id: SceneId::new("a"),
                name: "  ".into(),
            },
            "edits.0.name",
        ),
        (add("a", "", "cam"), "edits.0.item_id"),
        (
            Edit::SceneReorder {
                scene_id: SceneId::new("a"),
                index: 3,
            },
            "edits.0.index",
        ),
    ];
    for (edit, field) in cases {
        assert_eq!(invalid_reason(apply_err(&mut graph, vec![edit])).0, field);
    }
}

#[test]
fn one_source_is_shared_by_every_placement() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            add("a", "i1", "cam"),
            add("a", "i2", "cam"),
            add("b", "i3", "cam"),
        ],
    );
    let cam = SourceId::new("cam");
    assert_eq!(graph.state().placements(&cam).count(), 3);
    // Removing a placement keeps the source.
    apply_ok(
        &mut graph,
        vec![Edit::ItemRemove {
            item_id: ItemId::new("i1"),
        }],
    );
    assert!(graph.state().source(&cam).is_some());
    assert_eq!(graph.state().placements(&cam).count(), 2);
}

#[test]
fn duplicate_makes_a_separate_source() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![Edit::SourceDuplicate {
            source_id: SourceId::new("cam"),
            new_source_id: SourceId::new("cam2"),
            name: "Camera copy".into(),
        }],
    );
    let state = graph.state();
    let copy = state.source(&SourceId::new("cam2")).expect("copied");
    assert_eq!(copy.name(), "Camera copy");
    assert_eq!(
        Some(copy.kind()),
        state.source(&SourceId::new("cam")).map(|s| s.kind())
    );
}

#[test]
fn a_placed_source_cannot_be_deleted() {
    let mut graph = fixture();
    apply_ok(&mut graph, vec![add("a", "i1", "cam")]);
    let delete = Edit::SourceDelete {
        source_id: SourceId::new("cam"),
    };
    let (field, reason) = invalid_reason(apply_err(&mut graph, vec![delete.clone()]));
    assert_eq!(field, "edits.0.source_id");
    assert!(reason.contains("i1"), "{reason}");
    // Removing the placement first, in the same batch, works and undoes exactly.
    apply_ok(
        &mut graph,
        vec![
            Edit::ItemRemove {
                item_id: ItemId::new("i1"),
            },
            delete,
        ],
    );
}

#[test]
fn a_scene_shown_by_a_scene_source_cannot_be_deleted() {
    let mut graph = fixture();
    let delete = Edit::SceneDelete {
        scene_id: SceneId::new("b"),
    };
    let (_, reason) = invalid_reason(apply_err(&mut graph, vec![delete.clone()]));
    assert!(reason.contains("sb"), "{reason}");
    apply_ok(
        &mut graph,
        vec![
            Edit::SourceDelete {
                source_id: SourceId::new("sb"),
            },
            delete,
        ],
    );
}

#[test]
fn a_scene_cannot_contain_itself() {
    let mut graph = fixture();
    let (field, reason) = invalid_reason(apply_err(&mut graph, vec![add("a", "i", "sa")]));
    assert_eq!(field, "edits.0.source_id");
    assert!(
        reason.ends_with("scene `a` -> source `sa` -> scene `a`"),
        "{reason}"
    );
}

#[test]
fn two_cycles_are_rejected() {
    let mut graph = fixture();
    apply_ok(&mut graph, vec![add("a", "ab", "sb")]);
    let (_, reason) = invalid_reason(apply_err(&mut graph, vec![add("b", "ba", "sa")]));
    assert!(
        reason.ends_with("scene `b` -> source `sa` -> scene `a` -> source `sb` -> scene `b`"),
        "{reason}"
    );
}

#[test]
fn three_cycles_are_rejected_even_within_one_batch() {
    let mut graph = fixture();
    let (field, reason) = invalid_reason(apply_err(
        &mut graph,
        vec![
            add("a", "ab", "sb"),
            add("b", "bc", "sc"),
            add("c", "ca", "sa"),
        ],
    ));
    assert_eq!(field, "edits.2.source_id");
    assert!(
        reason.ends_with(
            "scene `c` -> source `sa` -> scene `a` -> source `sb` -> scene `b` -> source `sc` -> scene `c`"
        ),
        "{reason}"
    );
}

#[test]
fn legal_nesting_is_accepted() {
    let mut graph = fixture();
    // A diamond: a shows b and c, b shows c, and c is placed twice in a.
    apply_ok(
        &mut graph,
        vec![
            add("a", "ab", "sb"),
            add("a", "ac", "sc"),
            add("b", "bc", "sc"),
            add("a", "ac2", "sc"),
            add("c", "cam", "cam"),
        ],
    );
    assert_eq!(
        graph
            .state()
            .scene(&SceneId::new("a"))
            .map(|s| s.items().len()),
        Some(3)
    );
}

fn ids(graph: &Graph, scene: &str) -> Vec<String> {
    graph
        .state()
        .scene(&SceneId::new(scene))
        .map(|s| s.items().iter().map(|i| i.id().to_string()).collect())
        .unwrap_or_default()
}

#[test]
fn outputs_are_created_retargeted_and_deleted_with_exact_inverses() {
    let mut graph = Graph::new();
    let created = apply_ok(
        &mut graph,
        vec![output_create("yt", "rtmp://a.rtmp.youtube.com/live2")],
    );
    assert_eq!(
        created.inverse.edits,
        vec![Edit::OutputDelete {
            output_id: OutputId::new("yt"),
        }]
    );
    assert_eq!(
        output_url(&graph, "yt").as_deref(),
        Some("rtmp://a.rtmp.youtube.com/live2")
    );

    let retarget = apply_ok(
        &mut graph,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("yt"),
            target: target("rtmps://a.rtmps.youtube.com:443/live2"),
        }],
    );
    assert_eq!(
        retarget.inverse.edits,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("yt"),
            target: target("rtmp://a.rtmp.youtube.com/live2"),
        }]
    );
    assert_eq!(
        output_url(&graph, "yt").as_deref(),
        Some("rtmps://a.rtmps.youtube.com:443/live2")
    );
    assert_eq!(
        graph.output_list(),
        QueryResult::OutputList {
            rev: Rev(2),
            outputs: vec![OutputInfo {
                output_id: OutputId::new("yt"),
                kind: OutputKind::Rtmp {
                    target: target("rtmps://a.rtmps.youtube.com:443/live2"),
                },
                encoder_profile: None,
                filters: Default::default(),
                video_mix: None,
                audio_buses: vec![BusId::master()],
            }],
        }
    );

    // Undo the retarget, then redo it: the inverse's inverse is the edit again.
    let undo = graph.apply_batch(&retarget.inverse).expect("undo applies");
    assert_eq!(
        output_url(&graph, "yt").as_deref(),
        Some("rtmp://a.rtmp.youtube.com/live2")
    );
    graph.apply_batch(&undo.inverse).expect("redo applies");
    assert_eq!(
        output_url(&graph, "yt").as_deref(),
        Some("rtmps://a.rtmps.youtube.com:443/live2")
    );

    let deleted = apply_ok(
        &mut graph,
        vec![Edit::OutputDelete {
            output_id: OutputId::new("yt"),
        }],
    );
    assert_eq!(
        deleted.inverse.edits,
        vec![output_create("yt", "rtmps://a.rtmps.youtube.com:443/live2")]
    );
    assert_eq!(graph.state().outputs().len(), 0);
    match graph.state_get() {
        QueryResult::StateGet { outputs, .. } => assert!(outputs.is_empty()),
        other => panic!("not state.get: {other:?}"),
    }
}

/// A YouTube-bound output is an RTMP target naming a broadcast: it is created, retargeted
/// to and from a generic URL, and its broadcast ID is checked.
#[test]
fn a_youtube_target_is_stored_retargeted_and_checked() {
    let youtube = |id: &str| RtmpTarget::YouTube {
        broadcast_id: id.into(),
    };
    let mut graph = Graph::new();
    apply_ok(
        &mut graph,
        vec![Edit::OutputCreate {
            output_id: OutputId::new("live"),
            kind: OutputKind::Rtmp {
                target: youtube("dQw4w9WgXcQ"),
            },
        }],
    );
    let retarget = apply_ok(
        &mut graph,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("live"),
            target: target("rtmp://host/live"),
        }],
    );
    assert_eq!(
        retarget.inverse.edits,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("live"),
            target: youtube("dQw4w9WgXcQ"),
        }]
    );
    for id in ["", "a b", "id?x=1", "id/../x", &"x".repeat(129)] {
        let (field, reason) = invalid_reason(apply_err(
            &mut graph,
            vec![Edit::OutputSetTarget {
                output_id: OutputId::new("live"),
                target: youtube(id),
            }],
        ));
        assert_eq!(field, "edits.0.target.broadcast_id", "{id:?}: {reason}");
    }
    apply_ok(
        &mut graph,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("live"),
            target: youtube(&"A-z_9".repeat(25)),
        }],
    );
}

#[test]
fn a_recording_output_is_created_and_deleted_with_exact_inverses() {
    let mut graph = Graph::new();
    let path = "/home/me/Videos/show.mp4".to_owned();
    let created = apply_ok(&mut graph, vec![record_create("rec", &path)]);
    assert_eq!(
        created.inverse.edits,
        vec![Edit::OutputDelete {
            output_id: OutputId::new("rec"),
        }]
    );
    assert_eq!(
        graph.output_list(),
        QueryResult::OutputList {
            rev: Rev(1),
            outputs: vec![OutputInfo {
                output_id: OutputId::new("rec"),
                kind: OutputKind::Record {
                    path: path.clone(),
                    container: RecordContainer::Mp4,
                    folder: false,
                },
                encoder_profile: None,
                filters: Default::default(),
                video_mix: None,
                audio_buses: vec![BusId::master()],
            }],
        }
    );
    // A recording has no RTMP target to change.
    let (field, _) = invalid_reason(apply_err(
        &mut graph,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("rec"),
            target: target("rtmp://host/live"),
        }],
    ));
    assert_eq!(field, "edits.0.output_id");
    let deleted = apply_ok(
        &mut graph,
        vec![Edit::OutputDelete {
            output_id: OutputId::new("rec"),
        }],
    );
    assert_eq!(deleted.inverse.edits, vec![record_create("rec", &path)]);
}

#[test]
fn recording_paths_are_validated() {
    let mut graph = Graph::new();
    for path in [
        String::new(),
        "show.mp4".into(),
        "/Videos/".into(),
        "/Videos/..".into(),
        "/Videos/show\n.mp4".into(),
    ] {
        let (field, reason) =
            invalid_reason(apply_err(&mut graph, vec![record_create("rec", &path)]));
        assert_eq!(field, "edits.0.kind.path", "{path:?}: {reason}");
    }
    // A kind, target or container from a newer client parses as `Unknown` and is
    // refused as an invalid argument, not stored.
    for (kind, field) in [
        (OutputKind::Unknown, "edits.0.kind.type"),
        (
            OutputKind::Rtmp {
                target: RtmpTarget::Unknown,
            },
            "edits.0.kind.target.type",
        ),
        (
            OutputKind::Record {
                path: "/Videos/show.mkv".into(),
                container: RecordContainer::Unknown,
                folder: false,
            },
            "edits.0.kind.container",
        ),
    ] {
        let edit = Edit::OutputCreate {
            output_id: OutputId::new("rec"),
            kind,
        };
        let (got, reason) = invalid_reason(apply_err(&mut graph, vec![edit]));
        assert_eq!(got, field, "{reason}");
    }
    assert_eq!(graph.state().outputs().len(), 0);
}

fn folder_create(id: &str, path: &str) -> Edit {
    Edit::OutputCreate {
        output_id: OutputId::new(id),
        kind: OutputKind::Record {
            path: path.into(),
            container: RecordContainer::Mp4,
            folder: true,
        },
    }
}

/// A folder output's folder may be empty, end in a separator or be a root, but is otherwise
/// checked as a file's path is, and `output.set_path` keeps it a folder output, checked by
/// the folder rules.
#[test]
fn recording_folders_are_validated() {
    let mut graph = Graph::new();
    for (n, path) in ["", "/", "C:\\", "/Videos/", "D:/Shows/Week 1", "\\Videos"]
        .into_iter()
        .enumerate()
    {
        apply_ok(&mut graph, vec![folder_create(&format!("r{n}"), path)]);
    }
    for path in [
        "Videos",
        "/Videos/..",
        "\\\\host\\share",
        "C:\\a:b",
        "/Videos/NUL",
        "/Videos/con/",
        "/Videos/a\nb",
    ] {
        let (field, reason) = invalid_reason(apply_err(&mut graph, vec![folder_create("x", path)]));
        assert_eq!(field, "edits.0.kind.path", "{path:?}: {reason}");
    }
    let moved = Edit::OutputSetPath {
        output_id: OutputId::new("r0"),
        path: "/home/me/Videos/".into(),
    };
    apply_ok(&mut graph, vec![moved]);
    assert_eq!(
        graph
            .state()
            .output(&OutputId::new("r0"))
            .map(|o| o.kind().clone()),
        Some(OutputKind::Record {
            path: "/home/me/Videos/".into(),
            container: RecordContainer::Mp4,
            folder: true,
        })
    );
    let emptied = Edit::OutputSetPath {
        output_id: OutputId::new("r0"),
        path: String::new(),
    };
    apply_ok(&mut graph, vec![emptied]);
    let file = Edit::OutputSetPath {
        output_id: OutputId::new("r0"),
        path: "/Videos/NUL".into(),
    };
    let (field, _) = invalid_reason(apply_err(&mut graph, vec![file]));
    assert_eq!(field, "edits.0.path");
}

#[test]
fn output_edits_are_validated() {
    let mut graph = Graph::new();
    apply_ok(&mut graph, vec![output_create("yt", "rtmp://host/live")]);

    let cases = [
        (output_create("", "rtmp://host/live"), "edits.0.output_id"),
        (
            output_create("o2", "rtmp://alice:key@host/live"),
            "edits.0.kind.target.url",
        ),
        (
            output_create("o2", "rtmp://host/live?key=abc"),
            "edits.0.kind.target.url",
        ),
        (
            output_create("o2", "http://host/live"),
            "edits.0.kind.target.url",
        ),
        (
            output_create("o2", "rtmp://host"),
            "edits.0.kind.target.url",
        ),
        (
            Edit::OutputSetTarget {
                output_id: OutputId::new("yt"),
                target: target("rtmp://host/live#key"),
            },
            "edits.0.target.url",
        ),
    ];
    for (edit, field) in cases {
        let (got, reason) = invalid_reason(apply_err(&mut graph, vec![edit.clone()]));
        assert_eq!(got, field, "{edit:?}: {reason}");
        assert!(
            !reason.contains("key=abc") && !reason.contains("alice"),
            "{reason}"
        );
    }

    assert_eq!(
        apply_err(&mut graph, vec![output_create("yt", "rtmp://other/live")]),
        ProtocolError::AlreadyExists {
            entity: EntityKind::Output,
            id: "yt".into(),
        }
    );
    for edit in [
        Edit::OutputSetTarget {
            output_id: OutputId::new("nope"),
            target: target("rtmp://host/live"),
        },
        Edit::OutputDelete {
            output_id: OutputId::new("nope"),
        },
    ] {
        assert_eq!(
            apply_err(&mut graph, vec![edit]),
            ProtocolError::NotFound {
                entity: EntityKind::Output,
                id: "nope".into(),
            }
        );
    }
    // A bad target is rejected even when the output is missing too: not_found first.
    assert!(matches!(
        apply_err(
            &mut graph,
            vec![Edit::OutputSetTarget {
                output_id: OutputId::new("nope"),
                target: target("bad"),
            }]
        ),
        ProtocolError::NotFound { .. }
    ));
}

#[test]
fn a_running_output_cannot_be_deleted() {
    let mut graph = Graph::new();
    apply_ok(
        &mut graph,
        vec![
            output_create("yt", "rtmp://host/live"),
            output_create("rec", "rtmp://host/rec"),
        ],
    );
    let running = BTreeSet::from([OutputId::new("yt")]);
    let before = graph.clone();
    let delete = |id: &str| Edit::OutputDelete {
        output_id: OutputId::new(id),
    };
    let error = graph
        .apply_with_running(&[delete("rec"), delete("yt")], None, &running)
        .expect_err("rejected");
    let (field, reason) = invalid_reason(error);
    assert_eq!(field, "edits.1.output_id");
    assert!(reason.contains("running"), "{reason}");
    assert_eq!(graph, before, "nothing applied");

    // An earlier failing edit is still reported first.
    let error = graph
        .apply_with_running(&[delete("nope"), delete("yt")], None, &running)
        .expect_err("rejected");
    assert!(matches!(error, ProtocolError::NotFound { .. }), "{error:?}");

    // Retargeting a running output is allowed; deleting a stopped one too.
    graph
        .apply_with_running(
            &[
                Edit::OutputSetTarget {
                    output_id: OutputId::new("yt"),
                    target: target("rtmp://backup/live"),
                },
                delete("rec"),
            ],
            None,
            &running,
        )
        .expect("applies");
}

#[test]
fn reorder_moves_one_and_keeps_the_rest_in_order() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            add("a", "i0", "cam"),
            add("a", "i1", "cam"),
            add("a", "i2", "cam"),
        ],
    );
    apply_ok(
        &mut graph,
        vec![Edit::ItemReorder {
            item_id: ItemId::new("i2"),
            index: 0,
        }],
    );
    assert_eq!(ids(&graph, "a"), ["i2", "i0", "i1"]);
    apply_ok(
        &mut graph,
        vec![Edit::SceneReorder {
            scene_id: SceneId::new("c"),
            index: 0,
        }],
    );
    let order: Vec<_> = graph
        .state()
        .scenes()
        .iter()
        .map(|s| s.id().to_string())
        .collect();
    assert_eq!(order, ["c", "a", "b"]);
}

#[test]
fn removing_a_middle_hidden_cropped_item_undoes_exactly() {
    let mut graph = fixture();
    let t = ItemTransform {
        position: Vec2::new(10.0, 20.0).expect("finite"),
        ..ItemTransform::IDENTITY
    };
    apply_ok(
        &mut graph,
        vec![
            add("a", "i0", "cam"),
            add("a", "i1", "mic"),
            add("a", "i2", "cam"),
            Edit::ItemSetTransform {
                item_id: ItemId::new("i1"),
                scene_id: None,
                transform: t,
            },
            Edit::ItemSetVisible {
                item_id: ItemId::new("i1"),
                scene_id: None,
                visible: false,
            },
            Edit::ItemSetCrop {
                item_id: ItemId::new("i1"),
                scene_id: None,
                crop: Crop {
                    left: 4,
                    ..Crop::NONE
                },
            },
        ],
    );
    let applied = apply_ok(
        &mut graph,
        vec![Edit::ItemRemove {
            item_id: ItemId::new("i1"),
        }],
    );
    let names: Vec<_> = applied.inverse.edits.iter().map(Edit::name).collect();
    assert_eq!(
        names,
        [
            "item.add",
            "item.reorder",
            "item.set_crop",
            "item.set_visible"
        ]
    );
}

#[test]
fn deleting_a_middle_scene_undoes_exactly() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            add("b", "i0", "cam"),
            add("b", "i1", "mic"),
            Edit::ItemSetVisible {
                item_id: ItemId::new("i0"),
                scene_id: None,
                visible: false,
            },
            Edit::SourceDelete {
                source_id: SourceId::new("sb"),
            },
        ],
    );
    let applied = apply_ok(
        &mut graph,
        vec![Edit::SceneDelete {
            scene_id: SceneId::new("b"),
        }],
    );
    let names: Vec<_> = applied.inverse.edits.iter().map(Edit::name).collect();
    assert_eq!(
        names,
        [
            "scene.create",
            "scene.reorder",
            "item.add",
            "item.set_visible",
            "item.add"
        ]
    );
    // The sources the scene's items placed are still there.
    assert!(graph.state().source(&SourceId::new("cam")).is_some());
}

#[test]
fn inverse_of_a_batch_runs_in_reverse_order() {
    let mut graph = fixture();
    let applied = apply_ok(
        &mut graph,
        vec![
            add("a", "i", "cam"),
            Edit::SceneRename {
                scene_id: SceneId::new("a"),
                name: "Renamed".into(),
            },
        ],
    );
    let names: Vec<_> = applied.inverse.edits.iter().map(Edit::name).collect();
    assert_eq!(names, ["scene.rename", "item.remove"]);
    assert_eq!(applied.inverse.expected_rev, None);
}

mod property {
    //! Apply a random batch, then its inverse: the state must be what it was. Then apply
    //! the inverse's inverse (redo): the state must be what the batch produced.
    //!
    //! A hand-rolled, seeded generator keeps the test deterministic and dependency-free.

    use super::{
        add, blockers, builtin, graph, output_create, plan, record_create, scene_create, scene_ref,
        scene_source, set_settings, source_ref, target,
    };
    use crate::Graph;
    use jstream_protocol::{
        Action, AudioFollow, BusId, Chord, Crop, DeleteTarget, Easing, Edit, EncoderProfile,
        EncoderProfileId, Finite32, FitMode, FolderId, Glide, ItemEasing, ItemGeometry, ItemId,
        ItemTransform, ItemTransition, LabelId, MixInput, MixResolution, OutputId, RateControl,
        Rev, SceneId, SceneMeta, SceneOptions, SceneRole, Settings, Size, SourceId, SourceKind,
        SourceMeta, TransitionEffect, TransitionPresetId, Vec2, VideoMix, VideoMixId,
    };
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    /// xorshift64*: small, fast, and good enough to pick edits.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % (n.max(1) as u64)).expect("fits")
        }

        fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
            (!from.is_empty()).then(|| from[self.below(from.len())].clone())
        }
    }

    /// A random edit, mostly valid against `graph`'s state. Small ID pools make
    /// collisions, missing IDs and cycles common too.
    fn random_edit(rng: &mut Rng, graph: &Graph) -> Edit {
        let state = graph.state();
        let scenes: Vec<String> = state.scenes().iter().map(|s| s.id().to_string()).collect();
        let items: Vec<String> = state
            .scenes()
            .iter()
            .flat_map(|s| s.items().iter().map(|i| i.id().to_string()))
            .collect();
        let sources: Vec<String> = state.sources().map(|s| s.id().to_string()).collect();
        let outputs: Vec<String> = state.outputs().map(|o| o.id().to_string()).collect();
        let encoders: Vec<String> = state.encoders().map(|e| e.id().to_string()).collect();
        let mixes: Vec<String> = state.video_mixes().map(|m| m.id().to_string()).collect();
        // Every filter with its owner: sources', outputs', the master's, scenes' and
        // items'.
        let mut filters: Vec<(jstream_protocol::FilterOwner, String)> = Vec::new();
        for scene in state.scenes() {
            let owner = jstream_protocol::FilterOwner::Scene {
                scene_id: scene.id().clone(),
            };
            filters.extend(
                scene
                    .filters()
                    .all()
                    .map(|(_, f)| (owner.clone(), f.id().to_string())),
            );
            for item in scene.items() {
                let owner = jstream_protocol::FilterOwner::Item {
                    item_id: item.id().clone(),
                };
                filters.extend(
                    item.effects()
                        .iter()
                        .map(|f| (owner.clone(), f.id().to_string())),
                );
            }
        }
        for source in state.sources() {
            let owner = jstream_protocol::FilterOwner::Source {
                source_id: source.id().clone(),
            };
            filters.extend(
                source
                    .filters()
                    .all()
                    .map(|(_, f)| (owner.clone(), f.id().to_string())),
            );
        }
        for output in state.outputs() {
            let owner = jstream_protocol::FilterOwner::Output {
                output_id: output.id().clone(),
            };
            filters.extend(
                output
                    .filters()
                    .all()
                    .map(|(_, f)| (owner.clone(), f.id().to_string())),
            );
        }
        filters.extend(
            state
                .master()
                .all()
                .map(|(_, f)| (jstream_protocol::FilterOwner::Master, f.id().to_string())),
        );
        let presets: Vec<String> = state.presets().map(|p| p.id().to_string()).collect();
        let buses: Vec<String> = state.buses().map(|b| b.id().to_string()).collect();
        let folders: Vec<String> = state.folders().iter().map(|f| f.id().to_string()).collect();
        let labels: Vec<String> = state.labels().iter().map(|l| l.id().to_string()).collect();
        let urls = [
            "rtmp://a.example/live",
            "rtmps://b.example:443/live",
            "rtmp://c.example/app/instance",
            "rtmp://bad.example/live?key=1",
        ];
        let pool = |rng: &mut Rng, prefix: &str| format!("{prefix}{}", rng.below(8));
        let scene = |rng: &mut Rng| rng.pick(&scenes).unwrap_or_else(|| pool(rng, "s"));
        let item = |rng: &mut Rng| rng.pick(&items).unwrap_or_else(|| pool(rng, "i"));
        let source = |rng: &mut Rng| rng.pick(&sources).unwrap_or_else(|| pool(rng, "src"));
        let output = |rng: &mut Rng| rng.pick(&outputs).unwrap_or_else(|| pool(rng, "out"));
        let url = |rng: &mut Rng| urls[rng.below(urls.len())];
        let encoder = |rng: &mut Rng| rng.pick(&encoders).unwrap_or_else(|| pool(rng, "enc"));
        let preset = |rng: &mut Rng| rng.pick(&presets).unwrap_or_else(|| pool(rng, "tr"));
        // A built-in transition kind, or one in four times a source kind.
        let kind = |rng: &mut Rng| ["cut", "fade", "move", "color"][rng.below(4)].to_owned();
        let preset_settings = |rng: &mut Rng| -> Settings {
            match rng.below(4) {
                0 => Settings::new(),
                1 => [("unmatched", json!("slide"))].into_iter().collect(),
                2 => [("stagger_ms", json!(40)), ("unmatched", Value::Null)]
                    .into_iter()
                    .collect(),
                _ => [("stagger_ms", json!(-1))].into_iter().collect(),
            }
        };
        let duration = |rng: &mut Rng| [0, 300, 600, 70_000][rng.below(4)];
        let easing = |rng: &mut Rng| {
            [
                Easing::EaseInOut,
                Easing::EaseOut,
                Easing::Linear,
                Easing::Spring,
            ][rng.below(4)]
        };
        let mix_id = |rng: &mut Rng| rng.pick(&mixes).unwrap_or_else(|| pool(rng, "mix"));
        // A scene one time in two, often one that exists; an odd width one time in eight.
        let mix = |rng: &mut Rng| VideoMix {
            input: match rng.below(4) {
                0 => MixInput::Program,
                1 => MixInput::Preview,
                _ => MixInput::Scene {
                    scene_id: SceneId::new(scene(rng)),
                },
            },
            resolution: MixResolution {
                width: [1279, 640, 1280, 1920, 16, 3840, 720, 1080][rng.below(8)],
                height: 720,
            },
            fps_divisor: u32::try_from(rng.below(4)).expect("fits") + 1,
        };
        let bus = |rng: &mut Rng| {
            BusId::new(match rng.below(5) {
                0 => pool(rng, "bus"),
                _ => rng.pick(&buses).unwrap_or_else(|| pool(rng, "bus")),
            })
        };
        // Out of the fader's range one time in eight.
        let gain = |rng: &mut Rng| {
            Finite32::new([-120.0, -60.0, -12.0, -6.0, -1.5, 0.0, 6.0, 24.0][rng.below(8)])
                .expect("finite")
        };
        let maybe = |rng: &mut Rng| rng.below(2) == 0;
        let folder = |rng: &mut Rng| rng.pick(&folders).unwrap_or_else(|| pool(rng, "f"));
        let label = |rng: &mut Rng| rng.pick(&labels).unwrap_or_else(|| pool(rng, "l"));
        // A folder one time in two, else none.
        let maybe_folder = |rng: &mut Rng| (rng.below(2) == 0).then(|| FolderId::new(folder(rng)));
        // Invalid one time in four.
        let color = |rng: &mut Rng| ["#ff8800", "#1E1E2E", "#00aa00", "red"][rng.below(4)];
        // Out of range one time in eight.
        let profile = |rng: &mut Rng| {
            let mut profile = EncoderProfile::DEFAULT;
            profile.video.rate_control = RateControl::Cbr {
                kbps: [50, 2500, 6000, 9000, 12_000, 20_000, 40_000, 80_000][rng.below(8)],
            };
            profile
        };
        let index = |rng: &mut Rng| u32::try_from(rng.below(6)).expect("fits");
        // Usually no addressing; sometimes the item's own scene; sometimes another.
        let address = |rng: &mut Rng, item: &str| match rng.below(4) {
            0 | 1 => None,
            2 => state
                .item(&ItemId::new(item))
                .map(|(scene, _)| scene.id().clone()),
            _ => Some(SceneId::new(scene(rng))),
        };
        let f = |rng: &mut Rng| f32::from(u16::try_from(rng.below(2000)).expect("fits")) - 1000.0;
        // Mostly flat geometries; one in six has a zero width (invalid) and one a tilt
        // (valid from protocol 0.34).
        let geometry = |rng: &mut Rng| {
            let (width, tilt) = match rng.below(6) {
                0 => (0.0, 0.0),
                1 => (64.0, 5.0),
                _ => (f(rng).abs() + 1.0, 0.0),
            };
            ItemGeometry {
                center: Vec2::new(f(rng), f(rng)).expect("finite"),
                size: Size {
                    width: Finite32::new(width).expect("finite"),
                    height: Finite32::new(f(rng).abs() + 1.0).expect("finite"),
                },
                fit_mode: [FitMode::Fit, FitMode::Fill, FitMode::Stretch][rng.below(3)],
                rotation_deg: Finite32::new(f(rng) / 10.0).expect("finite"),
                tilt_deg: Finite32::new(tilt).expect("finite"),
                ..ItemGeometry::covering_canvas(1, 1).expect("positive")
            }
        };
        // Mostly in range; one in five above 1.
        let opacity = |rng: &mut Rng| {
            Finite32::new([0.0, 0.25, 0.5, 1.0, 1.5][rng.below(5)]).expect("finite")
        };
        // Mostly `normal`; one in three another mode.
        let blend = |rng: &mut Rng| {
            [
                jstream_protocol::BlendMode::Normal,
                jstream_protocol::BlendMode::Normal,
                jstream_protocol::BlendMode::Multiply,
            ][rng.below(3)]
        };
        let mask = |rng: &mut Rng| match rng.below(3) {
            0 => Value::Null,
            _ => scene_ref(&scene(rng)),
        };
        let owner = |source: String| jstream_protocol::FilterOwner::Source {
            source_id: SourceId::new(source),
        };
        match rng.below(71) {
            0 => scene_create(&pool(rng, "s")),
            1 => Edit::SceneRename {
                scene_id: SceneId::new(scene(rng)),
                name: pool(rng, "name "),
            },
            2 => Edit::SceneDelete {
                scene_id: SceneId::new(scene(rng)),
            },
            3 => Edit::SceneReorder {
                scene_id: SceneId::new(scene(rng)),
                index: index(rng),
            },
            4 | 5 => add(&scene(rng), &pool(rng, "i"), &source(rng)),
            6 => Edit::ItemRemove {
                item_id: ItemId::new(item(rng)),
            },
            7 => Edit::ItemReorder {
                item_id: ItemId::new(item(rng)),
                index: index(rng),
            },
            8 => {
                let item = item(rng);
                Edit::ItemSetTransform {
                    scene_id: address(rng, &item),
                    item_id: ItemId::new(item),
                    transform: ItemTransform {
                        position: Vec2::new(f(rng), f(rng)).expect("finite"),
                        ..ItemTransform::IDENTITY
                    },
                }
            }
            9 => {
                let item = item(rng);
                Edit::ItemSetVisible {
                    scene_id: address(rng, &item),
                    item_id: ItemId::new(item),
                    visible: rng.below(2) == 0,
                }
            }
            10 => Edit::ItemSetCrop {
                item_id: ItemId::new(item(rng)),
                scene_id: None,
                crop: Crop {
                    left: u32::try_from(rng.below(3)).expect("fits"),
                    bottom: u32::try_from(rng.below(3)).expect("fits"),
                    ..Crop::NONE
                },
            },
            11 => {
                if rng.below(2) == 0 {
                    builtin(&pool(rng, "src"))
                } else {
                    scene_source(&pool(rng, "src"), &scene(rng))
                }
            }
            12 => Edit::SourceDuplicate {
                source_id: SourceId::new(source(rng)),
                new_source_id: SourceId::new(pool(rng, "src")),
                name: "copy".into(),
            },
            13 => Edit::SourceRename {
                source_id: SourceId::new(source(rng)),
                name: pool(rng, "name "),
            },
            14 | 15 => {
                let value = |rng: &mut Rng| match rng.below(4) {
                    0 => Value::Null,
                    1 => scene_ref(&scene(rng)),
                    _ => source_ref(&source(rng)),
                };
                let size = json!(u64::try_from(rng.below(120)).expect("fits"));
                let patch: Vec<(&str, Value)> = match rng.below(4) {
                    0 => vec![("mask", value(rng))],
                    1 => vec![("follow", value(rng)), ("size", size)],
                    2 => vec![("color", json!("#ff00ff")), ("size", Value::Null)],
                    _ => vec![("mask", value(rng)), ("follow", value(rng))],
                };
                set_settings(&source(rng), &patch)
            }
            16 => Edit::SourceDelete {
                source_id: SourceId::new(source(rng)),
            },
            17 => {
                if rng.below(4) == 0 {
                    record_create(&pool(rng, "out"), "/Videos/show.mp4")
                } else {
                    output_create(&pool(rng, "out"), url(rng))
                }
            }
            18 => Edit::OutputSetTarget {
                output_id: OutputId::new(output(rng)),
                target: target(url(rng)),
            },
            19 => Edit::OutputDelete {
                output_id: OutputId::new(output(rng)),
            },
            20 => Edit::SceneSetRole {
                scene_id: SceneId::new(scene(rng)),
                role: if rng.below(2) == 0 {
                    SceneRole::Group
                } else {
                    SceneRole::Scene
                },
            },
            21 => Edit::ItemMove {
                item_id: ItemId::new(item(rng)),
                scene_id: SceneId::new(scene(rng)),
                index: index(rng),
            },
            22 => {
                let item = item(rng);
                Edit::ItemSetGeometry {
                    scene_id: address(rng, &item),
                    item_id: ItemId::new(item),
                    geometry: geometry(rng),
                }
            }
            23 => Edit::ItemAdd {
                scene_id: SceneId::new(scene(rng)),
                item_id: ItemId::new(pool(rng, "i")),
                source_id: SourceId::new(source(rng)),
                transform: None,
                geometry: Some(geometry(rng)),
                opacity: (rng.below(2) == 0).then(|| opacity(rng)),
                blend: (rng.below(4) == 0).then(|| blend(rng)),
            },
            24 => {
                let profile_id = EncoderProfileId::new(pool(rng, "enc"));
                let name = pool(rng, "name ");
                let profile = profile(rng);
                if rng.below(2) == 0 {
                    Edit::EncoderCreate {
                        profile_id,
                        name,
                        profile,
                    }
                } else {
                    Edit::EncoderUpdate {
                        profile_id: EncoderProfileId::new(encoder(rng)),
                        name,
                        profile,
                    }
                }
            }
            25 => Edit::OutputSetEncoder {
                output_id: OutputId::new(output(rng)),
                profile_id: (rng.below(3) != 0).then(|| EncoderProfileId::new(encoder(rng))),
            },
            26 => Edit::EncoderDelete {
                profile_id: EncoderProfileId::new(encoder(rng)),
            },
            27 => Edit::ItemSetSource {
                item_id: ItemId::new(item(rng)),
                source_id: SourceId::new(source(rng)),
            },
            28 => Edit::SourceCreate {
                source_id: SourceId::new(pool(rng, "src")),
                name: "linked".into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Settings::new(),
                duplicated_from: Some(SourceId::new(source(rng))),
            },
            29 => Edit::SourceCreate {
                source_id: SourceId::new(pool(rng, "src")),
                name: "tone".into(),
                kind: SourceKind::Builtin {
                    kind: "tone".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            },
            30 => Edit::SourceSetAudio {
                source_id: SourceId::new(source(rng)),
                enabled: maybe(rng).then(|| maybe(rng)),
                follow: maybe(rng).then(|| {
                    if maybe(rng) {
                        AudioFollow::Always
                    } else {
                        AudioFollow::WhenShown
                    }
                }),
                gain_db: maybe(rng).then(|| gain(rng)),
                muted: maybe(rng).then(|| maybe(rng)),
            },
            31 => Edit::BusCreate {
                bus_id: BusId::new(pool(rng, "bus")),
                name: pool(rng, "name "),
            },
            32 => Edit::BusRename {
                bus_id: bus(rng),
                name: pool(rng, "name "),
            },
            33 if rng.below(3) == 0 => Edit::BusSetMonitor {
                bus_id: bus(rng),
                monitor: maybe(rng).then(|| jstream_protocol::BusMonitor {
                    device: if maybe(rng) {
                        String::new()
                    } else {
                        pool(rng, "dev")
                    },
                    tap: match rng.below(5) {
                        0 => jstream_protocol::MonitorTap::Unknown,
                        1 | 2 => jstream_protocol::MonitorTap::PreFilters,
                        _ => jstream_protocol::MonitorTap::PostFilters,
                    },
                }),
            },
            33 => Edit::BusSetFader {
                bus_id: bus(rng),
                gain_db: maybe(rng).then(|| gain(rng)),
                muted: maybe(rng).then(|| maybe(rng)),
            },
            34 => Edit::BusDelete { bus_id: bus(rng) },
            35 | 36 => Edit::SendSet {
                source_id: SourceId::new(source(rng)),
                bus_id: bus(rng),
                gain_db: gain(rng),
            },
            37 => Edit::SendRemove {
                source_id: SourceId::new(source(rng)),
                bus_id: bus(rng),
            },
            38 => {
                let item = item(rng);
                Edit::ItemSetOpacity {
                    scene_id: address(rng, &item),
                    item_id: ItemId::new(item),
                    opacity: opacity(rng),
                }
            }
            39 => Edit::ItemSetBlend {
                item_id: ItemId::new(item(rng)),
                blend: blend(rng),
            },
            // A tint on a source, a scene or an item, whose mask may close a cycle through
            // the scene.
            40 => Edit::FilterAdd {
                owner: match rng.below(3) {
                    0 => owner(source(rng)),
                    1 => jstream_protocol::FilterOwner::Scene {
                        scene_id: SceneId::new(scene(rng)),
                    },
                    _ => jstream_protocol::FilterOwner::Item {
                        item_id: ItemId::new(item(rng)),
                    },
                },
                chain: jstream_protocol::FilterChain::Video,
                filter_id: jstream_protocol::FilterId::new(pool(rng, "f")),
                kind: "tint".into(),
                settings: super::settings(&[("mask", mask(rng))]),
                enabled: (rng.below(3) == 0).then_some(false),
                index: (rng.below(2) == 0).then(|| index(rng)),
            },
            41 => {
                let (owner, filter) = rng
                    .pick(&filters)
                    .unwrap_or_else(|| (owner(source(rng)), pool(rng, "f")));
                let filter_id = jstream_protocol::FilterId::new(filter);
                match rng.below(4) {
                    0 => Edit::FilterRemove { owner, filter_id },
                    1 => Edit::FilterSetEnabled {
                        owner,
                        filter_id,
                        enabled: rng.below(2) == 0,
                    },
                    2 => Edit::FilterSetSettings {
                        patch: match &owner {
                            jstream_protocol::FilterOwner::Master
                            | jstream_protocol::FilterOwner::Output { .. } => {
                                super::settings(&[("gain_db", json!(-3.0))])
                            }
                            _ => super::settings(&[("mask", mask(rng))]),
                        },
                        owner,
                        filter_id,
                    },
                    _ => Edit::FilterReorder {
                        owner,
                        filter_id,
                        index: index(rng),
                    },
                }
            }
            42 | 43 => {
                let name = pool(rng, "name ");
                if rng.below(2) == 0 {
                    Edit::VideoMixCreate {
                        mix_id: VideoMixId::new(pool(rng, "mix")),
                        name,
                        mix: mix(rng),
                    }
                } else {
                    Edit::VideoMixUpdate {
                        mix_id: VideoMixId::new(mix_id(rng)),
                        name,
                        mix: mix(rng),
                    }
                }
            }
            44 => Edit::OutputSetVideoMix {
                output_id: OutputId::new(output(rng)),
                mix_id: (rng.below(3) != 0).then(|| VideoMixId::new(mix_id(rng))),
            },
            45 => Edit::VideoMixDelete {
                mix_id: VideoMixId::new(mix_id(rng)),
            },
            46 => {
                let chord = Chord::new(["F1", "Ctrl+KeyA", "Shift+Ctrl+KeyA"][rng.below(3)]);
                if rng.below(3) == 0 {
                    Edit::HotkeyClear {
                        action: None,
                        chord,
                    }
                } else {
                    let action = if rng.below(2) == 0 {
                        Action::SceneSwitch {
                            scene_id: SceneId::new(scene(rng)),
                            preset_id: (rng.below(2) == 0)
                                .then(|| TransitionPresetId::new(preset(rng))),
                            via: Vec::new(),
                        }
                    } else {
                        Action::OutputStart {
                            output_id: OutputId::new(output(rng)),
                        }
                    };
                    Edit::HotkeySet { chord, action }
                }
            }
            // A gain on the master or an output's audio chain, mostly in range.
            47 => Edit::FilterAdd {
                owner: match rng.below(3) {
                    0 => jstream_protocol::FilterOwner::Master,
                    _ => jstream_protocol::FilterOwner::Output {
                        output_id: OutputId::new(output(rng)),
                    },
                },
                chain: jstream_protocol::FilterChain::Audio,
                filter_id: jstream_protocol::FilterId::new(pool(rng, "f")),
                kind: "gain".into(),
                settings: super::settings(&[("gain_db", json!([-6.0, 0.0, 99.0][rng.below(3)]))]),
                enabled: (rng.below(3) == 0).then_some(false),
                index: (rng.below(2) == 0).then(|| index(rng)),
            },
            48 => Edit::TransitionCreate {
                preset_id: TransitionPresetId::new(pool(rng, "tr")),
                name: pool(rng, "name "),
                kind: kind(rng),
                duration_ms: duration(rng),
                easing: easing(rng),
                settings: preset_settings(rng),
            },
            49 => Edit::TransitionUpdate {
                preset_id: TransitionPresetId::new(preset(rng)),
                name: (rng.below(2) == 0).then(|| pool(rng, "name ")),
                kind: (rng.below(2) == 0).then(|| kind(rng)),
                duration_ms: (rng.below(2) == 0).then(|| duration(rng)),
                easing: (rng.below(2) == 0).then(|| easing(rng)),
                patch: preset_settings(rng),
            },
            50 => Edit::TransitionDelete {
                preset_id: TransitionPresetId::new(preset(rng)),
            },
            51 => Edit::TransitionSetDefault {
                preset_id: TransitionPresetId::new(preset(rng)),
            },
            52 => Edit::SceneSetTransitions {
                scene_id: SceneId::new(scene(rng)),
                transition_in: (rng.below(2) == 0).then(|| TransitionPresetId::new(preset(rng))),
                transition_out: (rng.below(2) == 0).then(|| TransitionPresetId::new(preset(rng))),
            },
            53 => Edit::ItemSetTransition {
                item_id: ItemId::new(item(rng)),
                transition: ItemTransition {
                    delay_ms: [0, 120, 70_000][rng.below(3)],
                    easing: [ItemEasing::Inherit, ItemEasing::Spring][rng.below(2)],
                    glide: [Glide::Auto, Glide::Never][rng.below(2)],
                    appear: [TransitionEffect::Inherit, TransitionEffect::Slide][rng.below(2)],
                    disappear: [TransitionEffect::None, TransitionEffect::Scale][rng.below(2)],
                },
            },
            54 => Edit::FolderCreate {
                scene_id: None,
                folder_id: FolderId::new(pool(rng, "f")),
                name: pool(rng, "folder "),
                parent: maybe_folder(rng),
            },
            55 => Edit::FolderRename {
                folder_id: FolderId::new(folder(rng)),
                name: pool(rng, "folder "),
            },
            56 => Edit::FolderSetParent {
                folder_id: FolderId::new(folder(rng)),
                parent: maybe_folder(rng),
            },
            57 => Edit::FolderReorder {
                folder_id: FolderId::new(folder(rng)),
                index: index(rng),
            },
            58 => Edit::FolderDelete {
                folder_id: FolderId::new(folder(rng)),
            },
            59 => Edit::SceneSetFolder {
                scene_id: SceneId::new(scene(rng)),
                folder_id: maybe_folder(rng),
            },
            60 => Edit::SceneSetMeta {
                scene_id: SceneId::new(scene(rng)),
                meta: SceneMeta {
                    labels: (0..rng.below(3))
                        .map(|_| LabelId::new(label(rng)))
                        .collect(),
                    icon: (rng.below(2) == 0).then(|| "star".to_owned()),
                    color: (rng.below(2) == 0).then(|| color(rng).to_owned()),
                    favourite: rng.below(2) == 0,
                    show_in_multiview: rng.below(3) != 0,
                },
            },
            61 => Edit::LabelCreate {
                label_id: LabelId::new(pool(rng, "l")),
                name: pool(rng, "label "),
                color: color(rng).into(),
                icon: (rng.below(2) == 0).then(|| "tag".to_owned()),
            },
            62 => Edit::LabelUpdate {
                label_id: LabelId::new(label(rng)),
                name: pool(rng, "label "),
                color: color(rng).into(),
                icon: None,
            },
            63 => Edit::LabelReorder {
                label_id: LabelId::new(label(rng)),
                index: index(rng),
            },
            64 => Edit::LabelDelete {
                label_id: LabelId::new(label(rng)),
            },
            66 => Edit::SceneSetOptions {
                scene_id: SceneId::new(scene(rng)),
                options: SceneOptions {
                    include_audio: rng.below(2) == 0,
                    // Sometimes not a colour, which is refused.
                    background: match rng.below(3) {
                        0 => None,
                        1 => Some(color(rng).into()),
                        _ => Some("none".into()),
                    },
                    keep_warm: false,
                    share_space: rng.below(2) == 0,
                    reflections: rng.below(2) == 0,
                    resolution: None,
                    size: None,
                },
            },
            65 => Edit::SourceSetMeta {
                source_id: SourceId::new(source(rng)),
                meta: SourceMeta {
                    labels: (0..rng.below(3))
                        .map(|_| LabelId::new(label(rng)))
                        .collect(),
                    favourite: rng.below(2) == 0,
                },
            },
            // Sometimes two buses or none, which are refused.
            67 => Edit::OutputSetAudioBuses {
                output_id: OutputId::new(output(rng)),
                audio_buses: (0..[1, 1, 1, 0, 2][rng.below(5)])
                    .map(|_| bus(rng))
                    .collect(),
            },
            // Sometimes none, and sometimes at its own target, which is refused.
            68 => Edit::SceneSetCamera {
                scene_id: SceneId::new(scene(rng)),
                camera: match rng.below(3) {
                    0 => None,
                    1 => Some(jstream_protocol::SceneCamera::framing(
                        jstream_protocol::Canvas::DEFAULT,
                    )),
                    _ => {
                        let mut at = jstream_protocol::SceneCamera::framing(
                            jstream_protocol::Canvas::DEFAULT,
                        );
                        at.target = at.position;
                        Some(at)
                    }
                },
            },
            // Often an item that places no group, or a scene with no camera, which are
            // refused.
            69 => Edit::SceneSetCameraAnchor {
                scene_id: SceneId::new(scene(rng)),
                anchor: (rng.below(3) != 0).then(|| ItemId::new(item(rng))),
            },
            _ => Edit::CanvasSetSize {
                width: u32::try_from(rng.below(3000)).expect("fits"),
                height: 720,
            },
        }
    }

    /// A batch of 1–5 edits, built against a scratch copy so later edits see earlier ones.
    /// About one batch in eight gets a random edit that may well be invalid.
    fn random_batch(rng: &mut Rng, graph: &Graph) -> Vec<Edit> {
        let mut scratch = graph.clone();
        let mut edits = Vec::new();
        for _ in 0..=rng.below(5) {
            let edit = random_edit(rng, &scratch);
            let ok = scratch.apply(std::slice::from_ref(&edit), None).is_ok();
            if ok || rng.below(8) == 0 {
                edits.push(edit);
            }
        }
        edits
    }

    #[test]
    fn inverse_restores_the_state_exactly() {
        let mut applied_names = BTreeSet::new();
        let mut successes = 0;
        let mut failures = 0;
        let mut plans = 0;
        for seed in 1..=40u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut graph = graph();
            for _ in 0..150 {
                let edits = random_batch(&mut rng, &graph);
                let before = graph.clone();
                match graph.apply(&edits, Some(before.rev())) {
                    Ok(applied) => {
                        successes += 1;
                        applied_names.extend(edits.iter().map(Edit::name));
                        assert_eq!(applied.rev, Rev(before.rev().0 + 1));
                        // Every edge-adding edit is cycle checked, so no batch, whatever
                        // its edits, leaves a cycle behind.
                        assert_eq!(crate::deps::any_cycle(graph.state()), None, "{edits:?}");
                        assert_folders_are_a_tree(graph.state());
                        let after = graph.clone();

                        let undo = graph
                            .apply(&applied.inverse.edits, Some(applied.rev))
                            .unwrap_or_else(|e| panic!("inverse of {edits:?} failed: {e}"));
                        assert_eq!(graph.state(), before.state(), "undo of {edits:?}");

                        graph
                            .apply(&undo.inverse.edits, Some(undo.rev))
                            .unwrap_or_else(|e| panic!("redo of {edits:?} failed: {e}"));
                        assert_eq!(graph.state(), after.state(), "redo of {edits:?}");
                        assert_eq!(graph.rev(), Rev(before.rev().0 + 3));
                    }
                    Err(_) => {
                        failures += 1;
                        assert_eq!(graph, before, "a failed batch changed the graph");
                    }
                }
                plans += check_delete_plans(&graph);
            }
        }
        // The generator must actually exercise every edit and both outcomes.
        let all: BTreeSet<&str> = [
            "scene.create",
            "scene.rename",
            "scene.delete",
            "scene.reorder",
            "scene.set_role",
            "item.add",
            "item.move",
            "item.remove",
            "item.reorder",
            "item.set_transform",
            "item.set_geometry",
            "item.set_visible",
            "item.set_crop",
            "item.set_source",
            "item.set_opacity",
            "item.set_blend",
            "source.create",
            "source.duplicate",
            "source.delete",
            "source.rename",
            "source.set_settings",
            "output.create",
            "output.set_target",
            "output.set_encoder",
            "output.delete",
            "encoder.create",
            "encoder.update",
            "encoder.delete",
            "video_mix.create",
            "video_mix.update",
            "video_mix.delete",
            "output.set_video_mix",
            "filter.add",
            "filter.remove",
            "filter.set_enabled",
            "filter.set_settings",
            "filter.reorder",
            "canvas.set_size",
            "transition.create",
            "transition.update",
            "transition.delete",
            "transition.set_default",
            "scene.set_transitions",
            "item.set_transition",
            "source.set_audio",
            "bus.create",
            "bus.rename",
            "bus.set_fader",
            "bus.set_monitor",
            "bus.delete",
            "send.set",
            "send.remove",
            "hotkey.set",
            "hotkey.clear",
            "folder.create",
            "folder.rename",
            "folder.set_parent",
            "folder.reorder",
            "folder.delete",
            "scene.set_folder",
            "scene.set_meta",
            "scene.set_options",
            "scene.set_camera",
            "scene.set_camera_anchor",
            "label.create",
            "label.update",
            "label.reorder",
            "label.delete",
            "source.set_meta",
            "output.set_audio_buses",
        ]
        .into();
        assert_eq!(applied_names, all);
        assert!(
            successes > 1000 && failures > 100,
            "{successes} ok, {failures} failed"
        );
        assert!(plans > 1000, "only {plans} delete plans had blockers");
    }

    /// Every folder's parent exists, and walking up from any folder reaches the top level.
    fn assert_folders_are_a_tree(state: &crate::State) {
        for folder in state.folders() {
            let mut at = folder.parent().cloned();
            let mut steps = 0;
            while let Some(id) = at {
                let parent = state
                    .folder(&id)
                    .unwrap_or_else(|| panic!("folder `{}` has a missing parent", folder.id()));
                at = parent.parent().cloned();
                steps += 1;
                assert!(
                    steps <= state.folders().len(),
                    "folder `{}` loops",
                    folder.id()
                );
            }
        }
    }

    /// For every scene and source, a plain delete is refused exactly when it has blockers,
    /// and then the error lists them; the plan always applies as one batch at the planned
    /// rev, deletes the target, and undoes exactly. Returns how many targets had blockers.
    fn check_delete_plans(graph: &Graph) -> usize {
        let state = graph.state();
        let scenes = state.scenes().iter().map(|s| {
            let id = s.id().clone();
            (
                DeleteTarget::Scene {
                    scene_id: id.clone(),
                },
                Edit::SceneDelete { scene_id: id },
            )
        });
        let sources = state.sources().map(|s| {
            let id = s.id().clone();
            (
                DeleteTarget::Source {
                    source_id: id.clone(),
                },
                Edit::SourceDelete { source_id: id },
            )
        });
        let folders = state.folders().iter().map(|f| {
            let id = f.id().clone();
            (
                DeleteTarget::Folder {
                    folder_id: id.clone(),
                },
                Edit::FolderDelete { folder_id: id },
            )
        });
        let labels = state.labels().iter().map(|l| {
            let id = l.id().clone();
            (
                DeleteTarget::Label {
                    label_id: id.clone(),
                },
                Edit::LabelDelete { label_id: id },
            )
        });
        let mut blocked = 0;
        let targets = scenes.chain(sources).chain(folders).chain(labels);
        for (target, delete) in targets.collect::<Vec<_>>() {
            let edits = plan(graph, target);
            let mut alone = graph.clone();
            match alone.apply(std::slice::from_ref(&delete), None) {
                Ok(_) => assert_eq!(edits, vec![delete.clone()], "unblocked plan"),
                Err(error) => {
                    blocked += 1;
                    assert!(!blockers(error).is_empty(), "refused without blockers");
                    assert!(edits.len() > 1, "blocked plan {edits:?}");
                }
            }
            assert_eq!(edits.last(), Some(&delete));
            let mut planned = graph.clone();
            let applied = planned
                .apply(&edits, Some(graph.rev()))
                .unwrap_or_else(|e| panic!("plan {edits:?} failed: {e}"));
            let gone = match &delete {
                Edit::SceneDelete { scene_id } => planned.state().scene(scene_id).is_none(),
                Edit::SourceDelete { source_id } => planned.state().source(source_id).is_none(),
                Edit::FolderDelete { folder_id } => planned.state().folder(folder_id).is_none(),
                Edit::LabelDelete { label_id } => planned.state().label(label_id).is_none(),
                _ => false,
            };
            assert!(gone, "plan {edits:?} left its target");
            planned
                .apply(&applied.inverse.edits, Some(applied.rev))
                .unwrap_or_else(|e| panic!("undo of plan {edits:?} failed: {e}"));
            assert_eq!(planned.state(), graph.state(), "undo of plan {edits:?}");
        }
        blocked
    }
}

#[test]
fn a_new_source_stores_every_parameter_with_its_defaults() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![Edit::SourceCreate {
            source_id: SourceId::new("bg"),
            name: "Background".into(),
            kind: SourceKind::Builtin {
                kind: "color".into(),
            },
            settings: settings(&[("size", json!(5)), ("color", Value::Null)]),
            duplicated_from: None,
        }],
    );
    let bg = graph.state().source(&SourceId::new("bg")).expect("created");
    assert_eq!(
        bg.settings(),
        &settings(&[
            ("color", json!("#000000ff")),
            ("size", json!(5)),
            ("mask", Value::Null),
            ("follow", Value::Null),
            ("duck", Value::Null),
            ("file", Value::Null),
        ])
    );
    // A kind without parameters stores an empty map, and reads omit it.
    apply_ok(&mut graph, vec![tone("t")]);
    assert!(
        graph
            .state()
            .source(&SourceId::new("t"))
            .is_some_and(|s| s.settings().is_empty())
    );
}

fn tone(id: &str) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: "Tone".into(),
        kind: SourceKind::Builtin {
            kind: "tone".into(),
        },
        settings: Settings::new(),
        duplicated_from: None,
    }
}

fn create_color(id: &str, entries: &[(&str, Value)]) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: "Colour".into(),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: settings(entries),
        duplicated_from: None,
    }
}

#[test]
fn settings_are_checked_against_the_descriptor() {
    let mut graph = fixture();
    let cases = [
        (
            Edit::SourceCreate {
                source_id: SourceId::new("x"),
                name: "x".into(),
                kind: SourceKind::Builtin {
                    kind: "hologram".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            },
            "edits.0.kind.kind",
        ),
        (
            create_color("x", &[("glow", json!(1))]),
            "edits.0.settings.glow",
        ),
        (
            create_color("x", &[("size", json!(0))]),
            "edits.0.settings.size",
        ),
        (
            create_color("x", &[("size", json!("big"))]),
            "edits.0.settings.size",
        ),
        (
            create_color("x", &[("color", json!("red"))]),
            "edits.0.settings.color",
        ),
        (
            create_color("x", &[("mask", source_ref("cam"))]),
            "edits.0.settings.mask",
        ),
        (
            create_color(
                "x",
                &[(
                    "file",
                    json!({"type": "asset", "root": "app", "path": "../x.png"}),
                )],
            ),
            "edits.0.settings.file",
        ),
        (
            Edit::SourceCreate {
                source_id: SourceId::new("x"),
                name: "x".into(),
                kind: SourceKind::Scene {
                    scene_id: SceneId::new("a"),
                },
                settings: settings(&[("size", json!(3))]),
                duplicated_from: None,
            },
            "edits.0.settings",
        ),
        (
            set_settings("cam", &[("size", json!(101))]),
            "edits.0.patch.size",
        ),
        (
            set_settings("cam", &[("glow", json!(1))]),
            "edits.0.patch.glow",
        ),
        (set_settings("sa", &[("size", json!(3))]), "edits.0.patch"),
        // `duck` takes a source that produces audio; `cam` is video only.
        (
            set_settings("mic", &[("duck", source_ref("cam"))]),
            "edits.0.patch.duck",
        ),
    ];
    for (edit, field) in cases {
        assert_eq!(
            invalid_reason(apply_err(&mut graph, vec![edit.clone()])).0,
            field,
            "{edit:?}"
        );
    }
    // Missing reference targets are `not_found`, like any missing object.
    assert_eq!(
        apply_err(
            &mut graph,
            vec![set_settings("cam", &[("mask", scene_ref("zz"))])]
        ),
        ProtocolError::NotFound {
            entity: EntityKind::Scene,
            id: "zz".into()
        }
    );
    assert_eq!(
        apply_err(
            &mut graph,
            vec![create_color("x", &[("follow", source_ref("zz"))])]
        ),
        ProtocolError::NotFound {
            entity: EntityKind::Source,
            id: "zz".into()
        }
    );
    assert_eq!(
        invalid_reason(apply_err(
            &mut graph,
            vec![set_settings("mic", &[("duck", source_ref("cam"))])]
        ))
        .1,
        "source `cam` doesn't produce audio"
    );
    // An audio source satisfies `duck`.
    apply_ok(
        &mut graph,
        vec![tone("t"), set_settings("cam", &[("duck", source_ref("t"))])],
    );
}

#[test]
fn set_settings_patches_and_undoes_to_the_old_values() {
    let mut graph = fixture();
    let applied = apply_ok(
        &mut graph,
        vec![set_settings(
            "cam",
            &[("size", json!(42)), ("mask", scene_ref("a"))],
        )],
    );
    assert_eq!(
        applied.inverse.edits,
        vec![set_settings(
            "cam",
            &[("mask", Value::Null), ("size", json!(10))]
        )]
    );
    let cam = graph.state().source(&SourceId::new("cam")).expect("cam");
    assert_eq!(cam.settings().get("size"), Some(&json!(42)));
    assert_eq!(cam.settings().get("color"), Some(&json!("#000000ff")));
    // `null` on a scalar resets it to its default; on a reference, clears it.
    apply_ok(
        &mut graph,
        vec![set_settings(
            "cam",
            &[("size", Value::Null), ("mask", Value::Null)],
        )],
    );
    let cam = graph.state().source(&SourceId::new("cam")).expect("cam");
    assert_eq!(cam.settings().get("size"), Some(&json!(10)));
    assert_eq!(cam.settings().get("mask"), Some(&Value::Null));
}

#[test]
fn rename_changes_only_the_name() {
    let mut graph = fixture();
    let applied = apply_ok(
        &mut graph,
        vec![Edit::SourceRename {
            source_id: SourceId::new("cam"),
            name: "Webcam".into(),
        }],
    );
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::SourceRename {
            source_id: SourceId::new("cam"),
            name: "Source cam".into(),
        }]
    );
    let blank = Edit::SourceRename {
        source_id: SourceId::new("cam"),
        name: " ".into(),
    };
    assert_eq!(
        invalid_reason(apply_err(&mut graph, vec![blank])).0,
        "edits.0.name"
    );
}

fn blockers(error: ProtocolError) -> Vec<(EntityKind, String, String)> {
    match error {
        ProtocolError::InvalidArgument { blockers, .. } => blockers
            .into_iter()
            .map(|b| (b.entity, b.id, b.field))
            .collect(),
        other => panic!("expected invalid_argument, got {other:?}"),
    }
}

fn blocker(entity: EntityKind, id: &str, field: &str) -> (EntityKind, String, String) {
    (entity, id.into(), field.into())
}

#[test]
fn referenced_objects_cannot_be_deleted() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            set_settings(
                "cam",
                &[("mask", scene_ref("c")), ("follow", source_ref("mic"))],
            ),
            add("a", "i1", "mic"),
        ],
    );
    // The error lists every blocker, not just the first kind found.
    let delete_scene = Edit::SceneDelete {
        scene_id: SceneId::new("c"),
    };
    let error = apply_err(&mut graph, vec![delete_scene.clone()]);
    let (field, reason) = invalid_reason(error.clone());
    assert_eq!(field, "edits.0.scene_id");
    assert!(reason.contains("source `cam` (settings.mask)"), "{reason}");
    assert_eq!(
        blockers(error),
        vec![
            blocker(EntityKind::Source, "sc", "kind.scene_id"),
            blocker(EntityKind::Source, "cam", "settings.mask"),
        ]
    );
    let delete_mic = Edit::SourceDelete {
        source_id: SourceId::new("mic"),
    };
    let error = apply_err(&mut graph, vec![delete_mic.clone()]);
    assert_eq!(invalid_reason(error.clone()).0, "edits.0.source_id");
    assert_eq!(
        blockers(error),
        vec![
            blocker(EntityKind::Item, "i1", "source_id"),
            blocker(EntityKind::Source, "cam", "settings.follow"),
        ]
    );
    // Clearing the references first, in the same batch, works and undoes exactly; the
    // deleted source comes back with its settings.
    apply_ok(
        &mut graph,
        vec![
            Edit::ItemRemove {
                item_id: ItemId::new("i1"),
            },
            Edit::SourceDelete {
                source_id: SourceId::new("sc"),
            },
            set_settings("cam", &[("mask", Value::Null), ("follow", Value::Null)]),
            delete_scene,
            delete_mic,
        ],
    );
}

fn plan(graph: &Graph, target: DeleteTarget) -> Vec<Edit> {
    match graph.query(&Query::DeletePlan { target }) {
        Some(Ok(QueryResult::DeletePlan { rev, edits, .. })) => {
            assert_eq!(rev, graph.rev());
            edits
        }
        other => panic!("expected a delete plan, got {other:?}"),
    }
}

#[test]
fn delete_plan_removes_a_scene_with_its_scene_sources_and_clears_references() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            // `sc` shows `c` and is placed twice; `cam` refers to both `c` and `sc`. The
            // scene's own item `i3` goes with the scene, so the plan doesn't list it.
            add("a", "i1", "sc"),
            add("b", "i2", "sc"),
            add("c", "i3", "mic"),
            set_settings(
                "cam",
                &[("mask", scene_ref("c")), ("follow", source_ref("sc"))],
            ),
            create_color("bg", &[("mask", scene_ref("c"))]),
        ],
    );
    let edits = plan(
        &graph,
        DeleteTarget::Scene {
            scene_id: SceneId::new("c"),
        },
    );
    assert_eq!(
        edits,
        vec![
            Edit::ItemRemove {
                item_id: ItemId::new("i1"),
            },
            Edit::ItemRemove {
                item_id: ItemId::new("i2"),
            },
            set_settings("bg", &[("mask", Value::Null)]),
            set_settings("cam", &[("follow", Value::Null), ("mask", Value::Null)]),
            Edit::SourceDelete {
                source_id: SourceId::new("sc"),
            },
            Edit::SceneDelete {
                scene_id: SceneId::new("c"),
            },
        ]
    );
    let before = graph.clone();
    let applied = graph
        .apply(&edits, Some(before.rev()))
        .expect("plan applies");
    let state = graph.state();
    assert!(state.scene(&SceneId::new("c")).is_none());
    assert!(state.source(&SourceId::new("sc")).is_none());
    // The sources holding the references stay.
    assert!(state.source(&SourceId::new("cam")).is_some());
    assert!(state.source(&SourceId::new("bg")).is_some());
    // Undo is the batch's ordinary inverse.
    graph
        .apply(&applied.inverse.edits, Some(applied.rev))
        .expect("undo applies");
    assert_eq!(graph.state(), before.state());
}

#[test]
fn delete_plan_removes_a_sources_placements_and_clears_references() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            add("a", "i1", "mic"),
            add("a", "i2", "mic"),
            set_settings("cam", &[("follow", source_ref("mic"))]),
        ],
    );
    let edits = plan(
        &graph,
        DeleteTarget::Source {
            source_id: SourceId::new("mic"),
        },
    );
    assert_eq!(
        edits,
        vec![
            Edit::ItemRemove {
                item_id: ItemId::new("i1"),
            },
            Edit::ItemRemove {
                item_id: ItemId::new("i2"),
            },
            set_settings("cam", &[("follow", Value::Null)]),
            Edit::SourceDelete {
                source_id: SourceId::new("mic"),
            },
        ]
    );
    apply_ok(&mut graph, edits);
    assert!(graph.state().source(&SourceId::new("mic")).is_none());
}

fn bus_ref(id: &str) -> Value {
    json!({"type": "bus", "bus_id": id})
}

/// A `scope` source drawing `bus` (`None`: the program mix).
fn scope(id: &str, bus: Option<&str>) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: "Scope".into(),
        kind: SourceKind::Builtin {
            kind: "scope".into(),
        },
        settings: settings(&[("audio", bus.map_or(Value::Null, bus_ref))]),
        duplicated_from: None,
    }
}

fn bus_create(id: &str) -> Edit {
    Edit::BusCreate {
        bus_id: BusId::new(id),
        name: id.into(),
    }
}

/// #362: a bus reference names a bus that exists, the master included, as a scene or
/// source reference does; any other tag is refused.
#[test]
fn a_bus_reference_must_name_a_bus() {
    let mut graph = fixture();
    assert_eq!(
        apply_err(&mut graph, vec![scope("wave", Some("ghost"))]),
        ProtocolError::NotFound {
            entity: EntityKind::Bus,
            id: "ghost".into(),
        }
    );
    assert_eq!(
        invalid_reason(apply_err(
            &mut graph,
            vec![Edit::SourceCreate {
                source_id: SourceId::new("wave"),
                name: "Scope".into(),
                kind: SourceKind::Builtin {
                    kind: "scope".into(),
                },
                settings: settings(&[("audio", source_ref("mic"))]),
                duplicated_from: None,
            }],
        )),
        (
            "edits.0.settings.audio".into(),
            "must be a bus reference or null: an object such as \
             `{\"type\": \"bus\", \"bus_id\": \"<id>\"}`"
                .into()
        )
    );
    apply_ok(
        &mut graph,
        vec![
            bus_create("vod"),
            scope("wave", Some("vod")),
            scope("program", None),
            scope("master", Some("master")),
        ],
    );
    assert_eq!(
        graph
            .state()
            .source(&SourceId::new("wave"))
            .and_then(|s| s.settings.get("audio")),
        Some(&bus_ref("vod"))
    );
    assert_eq!(
        apply_err(
            &mut graph,
            vec![set_settings("program", &[("audio", bus_ref("gone"))])]
        ),
        ProtocolError::NotFound {
            entity: EntityKind::Bus,
            id: "gone".into(),
        }
    );
}

/// #362: a bus a source draws can't be deleted, as a referenced scene or source can't: the
/// error lists the settings that hold it, and `delete.plan` clears them (the source then
/// draws the program mix) before it deletes the bus with its sends.
#[test]
fn a_drawn_bus_is_deleted_only_with_its_references_cleared() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            bus_create("vod"),
            scope("wave", Some("vod")),
            scope("bars", Some("vod")),
        ],
    );
    let delete = Edit::BusDelete {
        bus_id: BusId::new("vod"),
    };
    let error = apply_err(&mut graph, vec![delete.clone()]);
    let (field, reason) = invalid_reason(error.clone());
    assert_eq!(field, "edits.0.bus_id");
    assert!(
        reason.contains("bus `vod` is still referred to"),
        "{reason}"
    );
    assert_eq!(
        blockers(error),
        vec![
            blocker(EntityKind::Source, "bars", "settings.audio"),
            blocker(EntityKind::Source, "wave", "settings.audio"),
        ]
    );
    let edits = plan(
        &graph,
        DeleteTarget::Bus {
            bus_id: BusId::new("vod"),
        },
    );
    assert_eq!(
        edits,
        vec![
            set_settings("bars", &[("audio", Value::Null)]),
            set_settings("wave", &[("audio", Value::Null)]),
            delete,
        ]
    );
    let before = graph.clone();
    let applied = apply_ok(&mut graph, edits);
    assert!(graph.state().bus(&BusId::new("vod")).is_none());
    assert_eq!(
        graph
            .state()
            .source(&SourceId::new("wave"))
            .and_then(|s| s.settings.get("audio")),
        Some(&Value::Null)
    );
    graph
        .apply(&applied.inverse.edits, Some(applied.rev))
        .expect("undo applies");
    assert_eq!(graph.state(), before.state());
    // The master can't be planned away, and a missing bus is not found.
    assert_eq!(
        graph.query(&Query::DeletePlan {
            target: DeleteTarget::Bus {
                bus_id: BusId::master(),
            },
        }),
        Some(Err(ProtocolError::invalid_argument(
            "target.bus_id",
            "the master bus can't be deleted"
        )))
    );
    assert_eq!(
        graph.query(&Query::DeletePlan {
            target: DeleteTarget::Bus {
                bus_id: BusId::new("nope"),
            },
        }),
        Some(Err(ProtocolError::NotFound {
            entity: EntityKind::Bus,
            id: "nope".into(),
        }))
    );
}

#[test]
fn delete_plan_of_a_missing_target_is_not_found() {
    let graph = fixture();
    assert_eq!(
        graph.query(&Query::DeletePlan {
            target: DeleteTarget::Scene {
                scene_id: SceneId::new("nope"),
            },
        }),
        Some(Err(ProtocolError::NotFound {
            entity: EntityKind::Scene,
            id: "nope".into(),
        }))
    );
}

#[test]
fn a_deleted_source_comes_back_with_its_settings() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![create_color(
            "bg",
            &[("size", json!(7)), ("mask", scene_ref("a"))],
        )],
    );
    let applied = apply_ok(
        &mut graph,
        vec![Edit::SourceDelete {
            source_id: SourceId::new("bg"),
        }],
    );
    let Some(Edit::SourceCreate { settings, .. }) = applied.inverse.edits.first() else {
        panic!("inverse: {:?}", applied.inverse);
    };
    assert_eq!(settings.get("size"), Some(&json!(7)));
}

/// Every edit that can add a dependency edge runs the cycle check: `item.add` and
/// `item.set_source` (scene to source, see
/// `set_source_rejects_missing_objects_and_cycles`), `source.create` and
/// `source.set_settings` (source to the scenes and sources its settings refer to).
/// `source.duplicate` copies outgoing edges onto a source nothing depends on yet, so it
/// can't close a cycle.
#[test]
fn every_edge_adding_edit_is_cycle_checked() {
    // item.add
    let mut g = fixture();
    let (field, reason) = invalid_reason(apply_err(&mut g, vec![add("a", "i", "sa")]));
    assert_eq!(field, "edits.0.source_id");
    assert!(reason.contains("cycle"), "{reason}");

    // source.create naming itself
    let (field, reason) = invalid_reason(apply_err(
        &mut g,
        vec![create_color("x", &[("follow", source_ref("x"))])],
    ));
    assert_eq!(field, "edits.0.settings.follow");
    assert!(reason.ends_with("source `x` -> source `x`"), "{reason}");

    // source.set_settings: `cam` is placed in `a`; masking it with `a` is a cycle.
    apply_ok(&mut g, vec![add("a", "i1", "cam")]);
    let (field, reason) = invalid_reason(apply_err(
        &mut g,
        vec![set_settings("cam", &[("mask", scene_ref("a"))])],
    ));
    assert_eq!(field, "edits.0.patch.mask");
    assert!(
        reason.ends_with("source `cam` -> scene `a` -> source `cam`"),
        "{reason}"
    );
    // ... and through a nested scene: `b` is shown in `a`, so a source placed in `b`
    // can't be masked with `a`.
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "ab", "sb")]);
    let (field, reason) = invalid_reason(apply_err(
        &mut g,
        vec![
            set_settings("mic", &[("mask", scene_ref("a"))]),
            add("b", "im", "mic"),
        ],
    ));
    assert_eq!(field, "edits.1.source_id");
    assert!(
        reason.ends_with("scene `b` -> source `mic` -> scene `a` -> source `sb` -> scene `b`"),
        "{reason}"
    );
    // Source to source: cam follows mic, so mic can't follow cam.
    apply_ok(
        &mut g,
        vec![set_settings("cam", &[("follow", source_ref("mic"))])],
    );
    let (field, _) = invalid_reason(apply_err(
        &mut g,
        vec![set_settings("mic", &[("follow", source_ref("cam"))])],
    ));
    assert_eq!(field, "edits.0.patch.follow");
    // A settings edge then blocks placing: `mic` masks with `c`, so `c` can't place `mic`.
    apply_ok(
        &mut g,
        vec![set_settings("mic", &[("mask", scene_ref("c"))])],
    );
    let (field, _) = invalid_reason(apply_err(&mut g, vec![add("c", "ic", "mic")]));
    assert_eq!(field, "edits.0.source_id");
    // A legal reference: masking with an unrelated scene.
    apply_ok(
        &mut g,
        vec![set_settings("cam", &[("mask", scene_ref("c"))])],
    );
}

fn encoder_create(id: &str) -> Edit {
    Edit::EncoderCreate {
        profile_id: EncoderProfileId::new(id),
        name: format!("Profile {id}"),
        profile: EncoderProfile::DEFAULT,
    }
}

fn set_encoder(output: &str, profile: Option<&str>) -> Edit {
    Edit::OutputSetEncoder {
        output_id: OutputId::new(output),
        profile_id: profile.map(EncoderProfileId::new),
    }
}

/// Every encoder edit undoes exactly, and deleting an output that uses a profile
/// restores its choice on undo.
#[test]
fn encoder_edits_invert() {
    let mut graph = graph();
    apply_ok(
        &mut graph,
        vec![
            output_create("yt", "rtmp://a.rtmp.youtube.com/live2"),
            encoder_create("hq"),
        ],
    );
    apply_ok(&mut graph, vec![set_encoder("yt", Some("hq"))]);
    assert_eq!(
        graph
            .state()
            .output(&OutputId::new("yt"))
            .and_then(|o| o.encoder_profile())
            .map(EncoderProfileId::as_str),
        Some("hq")
    );
    let mut faster = EncoderProfile::DEFAULT;
    faster.video.keyframe_interval_s = 1;
    apply_ok(
        &mut graph,
        vec![Edit::EncoderUpdate {
            profile_id: EncoderProfileId::new("hq"),
            name: "Fast keyframes".into(),
            profile: faster,
        }],
    );
    assert_eq!(
        graph.state().encoding_of(&OutputId::new("yt")),
        Some(faster)
    );
    let deleted = apply_ok(
        &mut graph,
        vec![Edit::OutputDelete {
            output_id: OutputId::new("yt"),
        }],
    );
    assert_eq!(deleted.inverse.edits.len(), 2, "{:?}", deleted.inverse);
    apply_ok(
        &mut graph,
        vec![Edit::EncoderDelete {
            profile_id: EncoderProfileId::new("hq"),
        }],
    );
}

/// A profile in use can be deleted in the batch that moves its last user off it.
#[test]
fn a_profile_is_freed_within_one_batch() {
    let mut graph = graph();
    apply_ok(
        &mut graph,
        vec![
            output_create("yt", "rtmp://a.rtmp.youtube.com/live2"),
            encoder_create("hq"),
            set_encoder("yt", Some("hq")),
        ],
    );
    let (field, _) = invalid_reason(apply_err(
        &mut graph,
        vec![Edit::EncoderDelete {
            profile_id: EncoderProfileId::new("hq"),
        }],
    ));
    assert_eq!(field, "edits.0.profile_id");
    apply_ok(
        &mut graph,
        vec![
            set_encoder("yt", None),
            Edit::EncoderDelete {
                profile_id: EncoderProfileId::new("hq"),
            },
        ],
    );
    assert_eq!(
        graph.state().encoding_of(&OutputId::new("yt")),
        Some(EncoderProfile::DEFAULT)
    );
}

fn item_move(item: &str, scene: &str, index: u32) -> Edit {
    Edit::ItemMove {
        item_id: ItemId::new(item),
        scene_id: SceneId::new(scene),
        index,
    }
}

fn set_role(scene: &str, role: SceneRole) -> Edit {
    Edit::SceneSetRole {
        scene_id: SceneId::new(scene),
        role,
    }
}

fn role(graph: &Graph, scene: &str) -> SceneRole {
    graph
        .state()
        .scene(&SceneId::new(scene))
        .expect("scene exists")
        .role()
}

#[test]
fn set_role_changes_only_the_role_and_is_reported() {
    let mut g = fixture();
    assert_eq!(role(&g, "b"), SceneRole::Scene);
    let applied = apply_ok(&mut g, vec![set_role("b", SceneRole::Group)]);
    assert_eq!(applied.inverse.edits, vec![set_role("b", SceneRole::Scene)]);
    assert_eq!(role(&g, "b"), SceneRole::Group);
    let QueryResult::SceneList { scenes, .. } = g.scene_list() else {
        panic!("not a scene list");
    };
    let roles: Vec<SceneRole> = scenes.iter().map(|s| s.role).collect();
    assert_eq!(
        roles,
        [SceneRole::Scene, SceneRole::Group, SceneRole::Scene]
    );
    let QueryResult::StateGet { scenes, .. } = g.state_get() else {
        panic!("not a state");
    };
    assert_eq!(scenes[1].role, SceneRole::Group);
    // Setting the same role again changes nothing, and is still undoable.
    apply_ok(&mut g, vec![set_role("b", SceneRole::Group)]);
    assert!(matches!(
        apply_err(&mut g, vec![set_role("nope", SceneRole::Group)]),
        ProtocolError::NotFound {
            entity: EntityKind::Scene,
            ..
        }
    ));
}

#[test]
fn scene_create_sets_the_role_it_names() {
    let mut g = fixture();
    let applied = apply_ok(
        &mut g,
        vec![
            Edit::SceneCreate {
                scene_id: SceneId::new("g"),
                name: "G".into(),
                role: Some(SceneRole::Group),
            },
            Edit::SceneCreate {
                scene_id: SceneId::new("s"),
                name: "S".into(),
                role: Some(SceneRole::Scene),
            },
        ],
    );
    assert_eq!(role(&g, "g"), SceneRole::Group);
    assert_eq!(role(&g, "s"), SceneRole::Scene);
    assert_eq!(
        applied.inverse.edits,
        vec![
            Edit::SceneDelete {
                scene_id: SceneId::new("s"),
            },
            Edit::SceneDelete {
                scene_id: SceneId::new("g"),
            },
        ]
    );
}

#[test]
fn deleting_a_group_restores_its_role() {
    let mut g = fixture();
    apply_ok(
        &mut g,
        vec![
            scene_create("g"),
            set_role("g", SceneRole::Group),
            add("g", "gi", "cam"),
        ],
    );
    let applied = apply_ok(
        &mut g,
        vec![Edit::SceneDelete {
            scene_id: SceneId::new("g"),
        }],
    );
    // The role rides on the inverse's `scene.create`; no separate `scene.set_role`.
    assert_eq!(
        applied.inverse.edits[0],
        Edit::SceneCreate {
            scene_id: SceneId::new("g"),
            name: "Scene g".into(),
            role: Some(SceneRole::Group),
        }
    );
    assert!(
        !applied
            .inverse
            .edits
            .iter()
            .any(|e| matches!(e, Edit::SceneSetRole { .. }))
    );
    apply_ok(&mut g, applied.inverse.edits);
    assert_eq!(role(&g, "g"), SceneRole::Group);
}

#[test]
fn move_keeps_the_item_and_undoes_to_its_old_place() {
    let mut g = fixture();
    apply_ok(
        &mut g,
        vec![
            add("a", "a0", "cam"),
            add("a", "a1", "mic"),
            add("a", "a2", "cam"),
            add("b", "b0", "mic"),
            Edit::ItemSetVisible {
                item_id: ItemId::new("a1"),
                scene_id: None,
                visible: false,
            },
            Edit::ItemSetCrop {
                item_id: ItemId::new("a1"),
                scene_id: None,
                crop: Crop {
                    left: 4,
                    ..Crop::NONE
                },
            },
        ],
    );
    let before = g
        .state()
        .item(&ItemId::new("a1"))
        .expect("exists")
        .1
        .clone();
    // To the bottom of `b`.
    let applied = apply_ok(&mut g, vec![item_move("a1", "b", 0)]);
    assert_eq!(applied.inverse.edits, vec![item_move("a1", "a", 1)]);
    assert_eq!(ids(&g, "a"), ["a0", "a2"]);
    assert_eq!(ids(&g, "b"), ["a1", "b0"]);
    let (scene, item) = g.state().item(&ItemId::new("a1")).expect("exists");
    assert_eq!(scene.id().as_str(), "b");
    assert_eq!(item, &before, "the move keeps every property");
    // One past the top of another scene is allowed.
    apply_ok(&mut g, vec![item_move("a0", "b", 2)]);
    assert_eq!(ids(&g, "b"), ["a1", "b0", "a0"]);
    // Within its own scene it is a reorder, and the top is the last index.
    apply_ok(&mut g, vec![item_move("a0", "b", 0)]);
    assert_eq!(ids(&g, "b"), ["a0", "a1", "b0"]);
    let (field, _) = invalid_reason(apply_err(&mut g, vec![item_move("a0", "b", 3)]));
    assert_eq!(field, "edits.0.index");
    let (field, _) = invalid_reason(apply_err(&mut g, vec![item_move("a2", "b", 4)]));
    assert_eq!(field, "edits.0.index");
    // Into an empty scene, only index 0.
    let (field, _) = invalid_reason(apply_err(&mut g, vec![item_move("a2", "c", 1)]));
    assert_eq!(field, "edits.0.index");
    apply_ok(&mut g, vec![item_move("a2", "c", 0)]);
    assert_eq!(ids(&g, "c"), ["a2"]);
    assert!(matches!(
        apply_err(&mut g, vec![item_move("nope", "c", 0)]),
        ProtocolError::NotFound {
            entity: EntityKind::Item,
            ..
        }
    ));
    assert!(matches!(
        apply_err(&mut g, vec![item_move("a2", "nope", 0)]),
        ProtocolError::NotFound {
            entity: EntityKind::Scene,
            ..
        }
    ));
}

#[test]
fn move_is_cycle_checked() {
    let mut g = fixture();
    // `a` shows `b`, and `c` holds an item showing `a`. Moving that item into `b` would
    // make `b` show `a`, which shows `b`.
    apply_ok(&mut g, vec![add("a", "ab", "sb"), add("c", "ca", "sa")]);
    let (field, reason) = invalid_reason(apply_err(&mut g, vec![item_move("ca", "b", 0)]));
    assert_eq!(field, "edits.0.scene_id");
    assert!(
        reason.ends_with("scene `b` -> source `sa` -> scene `a` -> source `sb` -> scene `b`"),
        "{reason}"
    );
    // A scene can't take an item that shows the scene itself.
    let (field, _) = invalid_reason(apply_err(&mut g, vec![item_move("ca", "a", 0)]));
    assert_eq!(field, "edits.0.scene_id");
    // Within its own scene a move adds no edge.
    apply_ok(&mut g, vec![add("c", "c1", "cam"), item_move("ca", "c", 1)]);
    assert_eq!(ids(&g, "c"), ["c1", "ca"]);
}

/// The grouping batch and the ungrouping batch keep every item ID, and each undoes exactly.
#[test]
fn grouping_and_ungrouping_keep_item_ids() {
    let mut g = fixture();
    apply_ok(
        &mut g,
        vec![
            add("a", "bottom", "cam"),
            add("a", "x", "mic"),
            add("a", "y", "cam"),
            add("a", "top", "mic"),
        ],
    );
    let before = g.state().clone();
    // Group `x` and `y`: the placement goes at the lowest selected index, then the
    // selected items move in, bottom first.
    apply_ok(
        &mut g,
        vec![
            scene_create("grp"),
            set_role("grp", SceneRole::Group),
            scene_source("sgrp", "grp"),
            add("a", "place", "sgrp"),
            item_move("place", "a", 1),
            item_move("x", "grp", 0),
            item_move("y", "grp", 1),
        ],
    );
    assert_eq!(ids(&g, "a"), ["bottom", "place", "top"]);
    assert_eq!(ids(&g, "grp"), ["x", "y"]);
    assert_eq!(role(&g, "grp"), SceneRole::Group);
    // A group can be placed twice, like any scene.
    apply_ok(&mut g, vec![add("b", "again", "sgrp")]);
    // Ungroup: move the children back above the placement, then remove the group.
    apply_ok(
        &mut g,
        vec![
            Edit::ItemRemove {
                item_id: ItemId::new("again"),
            },
            item_move("x", "a", 2),
            item_move("y", "a", 3),
            Edit::ItemRemove {
                item_id: ItemId::new("place"),
            },
            Edit::SourceDelete {
                source_id: SourceId::new("sgrp"),
            },
            Edit::SceneDelete {
                scene_id: SceneId::new("grp"),
            },
        ],
    );
    assert_eq!(g.state(), &before);
}

#[test]
fn placement_edits_take_only_the_items_own_scene() {
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "i", "cam")]);
    let visible = |scene: Option<&str>| Edit::ItemSetVisible {
        item_id: ItemId::new("i"),
        scene_id: scene.map(SceneId::new),
        visible: false,
    };
    // Its own scene, named or not, changes the item, and the inverse keeps the address.
    let applied = apply_ok(&mut g, vec![visible(Some("a"))]);
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::ItemSetVisible {
            item_id: ItemId::new("i"),
            scene_id: Some(SceneId::new("a")),
            visible: true,
        }]
    );
    assert!(
        !g.state()
            .item(&ItemId::new("i"))
            .expect("exists")
            .1
            .visible()
    );
    apply_ok(&mut g, vec![visible(None)]);
    // Any other scene is rejected until keyframe scenes exist.
    let (field, reason) = invalid_reason(apply_err(&mut g, vec![visible(Some("b"))]));
    assert_eq!(field, "edits.0.scene_id");
    assert!(reason.contains("keyframe"), "{reason}");
    for edit in [
        Edit::ItemSetTransform {
            item_id: ItemId::new("i"),
            scene_id: Some(SceneId::new("b")),
            transform: ItemTransform::IDENTITY,
        },
        Edit::ItemSetCrop {
            item_id: ItemId::new("i"),
            scene_id: Some(SceneId::new("c")),
            crop: Crop::NONE,
        },
        Edit::ItemSetGeometry {
            item_id: ItemId::new("i"),
            scene_id: Some(SceneId::new("b")),
            geometry: boxed(),
        },
    ] {
        let (field, _) = invalid_reason(apply_err(&mut g, vec![edit]));
        assert_eq!(field, "edits.0.scene_id");
    }
    assert!(matches!(
        apply_err(&mut g, vec![visible(Some("nope"))]),
        ProtocolError::NotFound {
            entity: EntityKind::Scene,
            ..
        }
    ));
}

/// A 200×100 box centred at (300, 200), rotated 90° clockwise and filled.
fn boxed() -> ItemGeometry {
    ItemGeometry {
        fit_mode: FitMode::Fill,
        rotation_deg: Finite32::new(90.0).expect("finite"),
        ..ItemGeometry::try_new(
            Vec2::new(300.0, 200.0).expect("finite"),
            Size::try_new(200.0, 100.0).expect("positive"),
        )
        .expect("positive")
    }
}

fn set_geometry(item: &str, geometry: ItemGeometry) -> Edit {
    Edit::ItemSetGeometry {
        item_id: ItemId::new(item),
        scene_id: None,
        geometry,
    }
}

fn placement(graph: &Graph, item: &str) -> Placement {
    *graph
        .state()
        .item(&ItemId::new(item))
        .expect("item exists")
        .1
        .placement()
}

#[test]
fn set_geometry_converts_a_legacy_item_and_undo_restores_the_transform() {
    let mut graph = fixture();
    let moved = ItemTransform {
        position: Vec2::new(5.0, 6.0).expect("finite"),
        ..ItemTransform::IDENTITY
    };
    apply_ok(
        &mut graph,
        vec![
            add("a", "i1", "cam"),
            Edit::ItemSetTransform {
                item_id: ItemId::new("i1"),
                scene_id: None,
                transform: moved,
            },
        ],
    );
    let applied = apply_ok(&mut graph, vec![set_geometry("i1", boxed())]);
    assert_eq!(placement(&graph, "i1"), Placement::Geometry(boxed()));
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::ItemSetTransform {
            item_id: ItemId::new("i1"),
            scene_id: None,
            transform: moved,
        }]
    );
    // Writing a transform back makes it legacy again; its inverse restores the geometry.
    let applied = apply_ok(
        &mut graph,
        vec![Edit::ItemSetTransform {
            item_id: ItemId::new("i1"),
            scene_id: None,
            transform: moved,
        }],
    );
    assert_eq!(placement(&graph, "i1"), Placement::Legacy(moved));
    assert_eq!(applied.inverse.edits, vec![set_geometry("i1", boxed())]);
}

/// A flip is part of the geometry: `item.set_geometry` stores it, its inverse puts the
/// unflipped box back, reads report it, and the 0.3 view does not change.
#[test]
fn a_flip_travels_with_set_geometry_and_its_inverse() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![add("a", "i1", "cam"), set_geometry("i1", boxed())],
    );
    let mirrored = ItemGeometry {
        flip_h: true,
        flip_v: true,
        ..boxed()
    };
    let applied = apply_ok(&mut graph, vec![set_geometry("i1", mirrored)]);
    assert_eq!(placement(&graph, "i1"), Placement::Geometry(mirrored));
    assert_eq!(applied.inverse.edits, vec![set_geometry("i1", boxed())]);
    let Some(Ok(QueryResult::ItemList { items, .. })) = graph.query(&Query::ItemList {
        scene_id: SceneId::new("a"),
    }) else {
        panic!("item.list");
    };
    assert_eq!(items[0].geometry, Some(mirrored));
    assert_eq!(
        Some(items[0].transform),
        boxed().transform_view().ok(),
        "the deprecated view has no flip"
    );
    let undone = apply_ok(&mut graph, applied.inverse.edits);
    assert_eq!(placement(&graph, "i1"), Placement::Geometry(boxed()));
    assert_eq!(undone.inverse.edits, vec![set_geometry("i1", mirrored)]);
}

#[test]
fn removing_a_geometry_item_re_adds_it_with_its_geometry() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![Edit::ItemAdd {
            scene_id: SceneId::new("a"),
            item_id: ItemId::new("i1"),
            source_id: SourceId::new("cam"),
            transform: None,
            geometry: Some(boxed()),
            opacity: None,
            blend: None,
        }],
    );
    let applied = apply_ok(
        &mut graph,
        vec![Edit::ItemRemove {
            item_id: ItemId::new("i1"),
        }],
    );
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::ItemAdd {
            scene_id: SceneId::new("a"),
            item_id: ItemId::new("i1"),
            source_id: SourceId::new("cam"),
            transform: None,
            geometry: Some(boxed()),
            opacity: None,
            blend: None,
        }]
    );
}

#[test]
fn a_geometry_item_reads_its_geometry_and_a_transform_view() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            add("a", "legacy", "cam"),
            Edit::ItemAdd {
                scene_id: SceneId::new("a"),
                item_id: ItemId::new("boxed"),
                source_id: SourceId::new("cam"),
                transform: None,
                geometry: Some(boxed()),
                opacity: None,
                blend: None,
            },
        ],
    );
    let Some(Ok(QueryResult::ItemList { items, .. })) = graph.query(&Query::ItemList {
        scene_id: SceneId::new("a"),
    }) else {
        panic!("item.list");
    };
    assert_eq!(items[0].placement, PlacementForm::Legacy);
    assert_eq!(items[0].geometry, None);
    assert_eq!(items[0].transform, ItemTransform::IDENTITY);
    assert_eq!(items[1].placement, PlacementForm::Geometry);
    assert_eq!(items[1].geometry, Some(boxed()));
    // Rotated 90° clockwise about (300, 200), the top-left corner (-100, -50) lands at
    // (300 + 50, 200 - 100).
    let view = items[1].transform;
    assert!((view.position.x.get() - 350.0).abs() < 1e-3, "{view:?}");
    assert!((view.position.y.get() - 100.0).abs() < 1e-3, "{view:?}");
    assert_eq!(view.scale, ItemTransform::IDENTITY.scale);
    assert_eq!(view.rotation_deg, boxed().rotation_deg);
}

/// From protocol 0.34 any drawable 3D is accepted, read back as stored, and undone to the
/// placement before it. Before, each field was `invalid_argument`.
#[test]
fn a_3d_geometry_is_accepted_and_read_back() {
    let mut graph = fixture();
    apply_ok(&mut graph, vec![add("a", "i1", "cam")]);
    let finite = |v: f32| Finite32::new(v).expect("finite");
    let tilted = ItemGeometry {
        tilt_deg: finite(20.0),
        turn_deg: finite(-35.0),
        depth_px: finite(40.0),
        perspective_px: Some(finite(800.0)),
        ..boxed()
    };
    apply_ok(&mut graph, vec![set_geometry("i1", tilted)]);
    let Some(Ok(QueryResult::ItemList { items, .. })) = graph.query(&Query::ItemList {
        scene_id: SceneId::new("a"),
    }) else {
        panic!("item.list");
    };
    assert_eq!(items[0].placement, PlacementForm::Geometry);
    assert_eq!(items[0].geometry, Some(tilted));
    // Wholly behind the viewer is still a valid placement: it draws nothing.
    let behind = ItemGeometry {
        depth_px: finite(5000.0),
        perspective_px: Some(finite(800.0)),
        ..boxed()
    };
    apply_ok(&mut graph, vec![set_geometry("i1", behind)]);
}

#[test]
fn invalid_geometries_name_the_field() {
    let mut graph = fixture();
    apply_ok(&mut graph, vec![add("a", "i1", "cam")]);
    let finite = |v: f32| Finite32::new(v).expect("finite");
    let cases = [
        (
            ItemGeometry {
                size: Size {
                    width: finite(-1.0),
                    height: finite(10.0),
                },
                ..boxed()
            },
            "edits.0.geometry.size",
        ),
        (
            ItemGeometry {
                perspective_px: Some(finite(0.0)),
                ..boxed()
            },
            "edits.0.geometry.perspective_px",
        ),
        (
            ItemGeometry {
                center: Vec2::new(f32::MAX, 0.0).expect("finite"),
                size: Size {
                    width: finite(f32::MAX),
                    height: finite(10.0),
                },
                rotation_deg: finite(180.0),
                ..boxed()
            },
            "edits.0.geometry",
        ),
        // 3D whose four corners project but which the compositor can't draw (#629 B1):
        // a huge tilted item clipped at the near plane, and one centred near f32::MAX.
        (
            ItemGeometry {
                size: Size {
                    width: finite(1e37),
                    height: finite(2000.0),
                },
                rotation_deg: finite(0.0),
                tilt_deg: finite(60.0),
                perspective_px: Some(finite(800.0)),
                ..boxed()
            },
            "edits.0.geometry",
        ),
        (
            ItemGeometry {
                center: Vec2::new(3e38, 540.0).expect("finite"),
                size: Size {
                    width: finite(1e36),
                    height: finite(2000.0),
                },
                rotation_deg: finite(0.0),
                tilt_deg: finite(60.0),
                perspective_px: Some(finite(800.0)),
                ..boxed()
            },
            "edits.0.geometry",
        ),
    ];
    for (geometry, field) in cases {
        let (got, _) = invalid_reason(apply_err(&mut graph, vec![set_geometry("i1", geometry)]));
        assert_eq!(got, field, "{geometry:?}");
    }
    let both = Edit::ItemAdd {
        scene_id: SceneId::new("a"),
        item_id: ItemId::new("i2"),
        source_id: SourceId::new("cam"),
        transform: Some(ItemTransform::IDENTITY),
        geometry: Some(boxed()),
        opacity: None,
        blend: None,
    };
    let (field, _) = invalid_reason(apply_err(&mut graph, vec![both]));
    assert_eq!(field, "edits.0.geometry");
}

#[test]
fn the_base_frame_rate_defaults_to_30_and_60_is_an_option() {
    let mut graph = fixture();
    assert_eq!(graph.state().base_fps(), 30);
    let applied = apply_ok(&mut graph, vec![Edit::CanvasSetFrameRate { fps: 60 }]);
    assert_eq!(graph.state().base_fps(), 60);
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::CanvasSetFrameRate { fps: 30 }]
    );
    let (field, _) = invalid_reason(apply_err(
        &mut graph,
        vec![Edit::CanvasSetFrameRate { fps: 24 }],
    ));
    assert_eq!(field, "edits.0.fps");
    let saved = graph.to_collection_json();
    assert!(saved.contains("\"base_fps\": 60"), "{saved}");
    apply_ok(&mut graph, applied.inverse.edits);
    assert_eq!(graph.state().base_fps(), 30);
    let saved = graph.to_collection_json();
    assert!(!saved.contains("base_fps"), "{saved}");
}

/// A new collection blends browser-style, `linear` is one edit away and undoes back, and
/// the file names the space only when it is `linear`.
#[test]
fn the_blending_space_defaults_to_srgb_and_linear_is_an_option() {
    use jstream_protocol::Blending;
    let mut graph = fixture();
    assert_eq!(graph.state().blending(), Blending::Srgb);
    let applied = apply_ok(
        &mut graph,
        vec![Edit::CanvasSetBlending {
            blending: Blending::Linear,
        }],
    );
    assert_eq!(graph.state().blending(), Blending::Linear);
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::CanvasSetBlending {
            blending: Blending::Srgb
        }]
    );
    let saved = graph.to_collection_json();
    assert!(saved.contains("\"blending\": \"linear\""), "{saved}");
    apply_ok(&mut graph, applied.inverse.edits);
    assert_eq!(graph.state().blending(), Blending::Srgb);
    let saved = graph.to_collection_json();
    assert!(!saved.contains("blending"), "{saved}");
}

#[test]
fn canvas_set_size_is_checked_and_undone() {
    let mut graph = fixture();
    assert_eq!(graph.state().canvas(), Canvas::DEFAULT);
    let applied = apply_ok(
        &mut graph,
        vec![Edit::CanvasSetSize {
            width: 1080,
            height: 1920,
        }],
    );
    assert_eq!(
        graph.state().canvas(),
        Canvas {
            width: 1080,
            height: 1920
        }
    );
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::CanvasSetSize {
            width: 1920,
            height: 1080,
        }]
    );
    for (width, height, field) in [
        (0, 1080, "edits.0.width"),
        (1920, 0, "edits.0.height"),
        (crate::MAX_CANVAS_EDGE + 1, 1080, "edits.0.width"),
    ] {
        let (got, _) = invalid_reason(apply_err(
            &mut graph,
            vec![Edit::CanvasSetSize { width, height }],
        ));
        assert_eq!(got, field);
    }
    apply_ok(
        &mut graph,
        vec![Edit::CanvasSetSize {
            width: crate::MAX_CANVAS_EDGE,
            height: crate::MAX_CANVAS_EDGE,
        }],
    );
}

fn set_source(item: &str, source: &str) -> Edit {
    Edit::ItemSetSource {
        item_id: ItemId::new(item),
        source_id: SourceId::new(source),
    }
}

fn duplicate(source: &str, copy: &str) -> Edit {
    Edit::SourceDuplicate {
        source_id: SourceId::new(source),
        new_source_id: SourceId::new(copy),
        name: format!("Copy of {source}"),
    }
}

/// The `duplicated_from` that `source.list` reports for `id`.
fn reported_original(graph: &Graph, id: &str) -> Option<String> {
    let Some(QueryResult::SourceList { sources, .. }) =
        graph.query(&Query::SourceList).and_then(Result::ok)
    else {
        panic!("source.list answers");
    };
    sources
        .into_iter()
        .find(|s| s.source_id.as_str() == id)
        .expect("listed")
        .duplicated_from
        .map(|o| o.to_string())
}

/// `item.set_source` changes only which source an item places.
#[test]
fn set_source_keeps_the_item_and_its_placement() {
    let mut g = fixture();
    let moved = ItemTransform {
        position: Vec2::new(5.0, 6.0).expect("finite"),
        ..ItemTransform::IDENTITY
    };
    apply_ok(
        &mut g,
        vec![
            add("a", "i1", "cam"),
            add("a", "i2", "mic"),
            add("a", "i3", "cam"),
            Edit::ItemSetTransform {
                item_id: ItemId::new("i1"),
                scene_id: None,
                transform: moved,
            },
            Edit::ItemSetCrop {
                item_id: ItemId::new("i1"),
                scene_id: None,
                crop: Crop {
                    left: 4,
                    ..Crop::NONE
                },
            },
            Edit::ItemSetVisible {
                item_id: ItemId::new("i1"),
                scene_id: None,
                visible: false,
            },
        ],
    );
    let before = g.state().item(&ItemId::new("i1")).expect("i1").1.clone();
    let applied = apply_ok(&mut g, vec![set_source("i1", "sb")]);
    assert_eq!(applied.inverse.edits, vec![set_source("i1", "cam")]);
    let (scene, item) = g.state().item(&ItemId::new("i1")).expect("i1");
    assert_eq!(scene.id().as_str(), "a");
    assert_eq!(item.source_id().as_str(), "sb");
    assert_eq!(item.placement(), before.placement());
    assert_eq!(item.crop(), before.crop());
    assert!(!item.visible());
    assert_eq!(ids(&g, "a"), ["i1", "i2", "i3"]);
    // The other placement of `cam` is untouched.
    assert_eq!(g.state().placements(&SourceId::new("cam")).count(), 1);
    // Setting the source it already places is allowed and undoes to itself.
    let applied = apply_ok(&mut g, vec![set_source("i1", "sb")]);
    assert_eq!(applied.inverse.edits, vec![set_source("i1", "sb")]);
}

#[test]
fn set_source_rejects_missing_objects_and_cycles() {
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "i1", "cam"), add("b", "ib", "sa")]);
    assert_eq!(
        apply_err(&mut g, vec![set_source("ghost", "cam")]),
        ProtocolError::NotFound {
            entity: EntityKind::Item,
            id: "ghost".into(),
        }
    );
    assert_eq!(
        apply_err(&mut g, vec![set_source("i1", "ghost")]),
        ProtocolError::NotFound {
            entity: EntityKind::Source,
            id: "ghost".into(),
        }
    );
    // `a` can't show itself.
    let (field, reason) = invalid_reason(apply_err(&mut g, vec![set_source("i1", "sa")]));
    assert_eq!(field, "edits.0.source_id");
    assert!(
        reason.ends_with("scene `a` -> source `sa` -> scene `a`"),
        "{reason}"
    );
    // `b` shows `a`, so `a` can't show `b`, even in a later edit of the batch.
    let (field, reason) = invalid_reason(apply_err(
        &mut g,
        vec![add("c", "ic", "cam"), set_source("i1", "sb")],
    ));
    assert_eq!(field, "edits.1.source_id");
    assert!(
        reason.ends_with("scene `a` -> source `sb` -> scene `b` -> source `sa` -> scene `a`"),
        "{reason}"
    );
    // Through a settings reference: `mic` masks with `a`, so `a` can't place `mic`.
    apply_ok(
        &mut g,
        vec![set_settings("mic", &[("mask", scene_ref("a"))])],
    );
    let (field, _) = invalid_reason(apply_err(&mut g, vec![set_source("i1", "mic")]));
    assert_eq!(field, "edits.0.source_id");
    // Retargeting `ib` away from `sa` first frees `a` to show `b`, in one batch.
    apply_ok(
        &mut g,
        vec![set_source("ib", "cam"), set_source("i1", "sb")],
    );
}

/// `source.duplicate` records the original, the link is reported only while the original
/// exists, and every inverse keeps it.
#[test]
fn duplicated_from_is_a_plain_link() {
    let mut g = fixture();
    apply_ok(
        &mut g,
        vec![duplicate("cam", "cam2"), duplicate("cam2", "cam3")],
    );
    let state = g.state();
    let link = |id: &str| {
        state
            .source(&SourceId::new(id))
            .and_then(|s| s.duplicated_from())
            .map(ToString::to_string)
    };
    assert_eq!(link("cam2").as_deref(), Some("cam"));
    // A copy of a copy names the copy it was made from.
    assert_eq!(link("cam3").as_deref(), Some("cam2"));
    assert_eq!(link("cam"), None);
    assert_eq!(reported_original(&g, "cam2").as_deref(), Some("cam"));

    // Deleting the original is allowed; the link then reads as absent, and undo brings
    // it back.
    let applied = apply_ok(
        &mut g,
        vec![Edit::SourceDelete {
            source_id: SourceId::new("cam"),
        }],
    );
    assert_eq!(reported_original(&g, "cam2"), None);
    g.apply(&applied.inverse.edits, None).expect("undo");
    assert_eq!(reported_original(&g, "cam2").as_deref(), Some("cam"));

    // Deleting the copy undoes to a `source.create` that carries the link, even when the
    // original went first in the same batch.
    let applied = apply_ok(
        &mut g,
        vec![
            Edit::SourceDelete {
                source_id: SourceId::new("cam"),
            },
            Edit::SourceDelete {
                source_id: SourceId::new("cam3"),
            },
            Edit::SourceDelete {
                source_id: SourceId::new("cam2"),
            },
        ],
    );
    let Some(Edit::SourceCreate {
        source_id,
        duplicated_from,
        ..
    }) = applied.inverse.edits.first()
    else {
        panic!("inverse starts with source.create");
    };
    assert_eq!(source_id.as_str(), "cam2");
    assert_eq!(duplicated_from.as_ref().map(SourceId::as_str), Some("cam"));

    // `source.create` may name a source that doesn't exist, but not itself.
    let linked = |id: &str, original: &str| Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: "Linked".into(),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: Settings::new(),
        duplicated_from: Some(SourceId::new(original)),
    };
    apply_ok(&mut g, vec![linked("x", "gone")]);
    assert_eq!(reported_original(&g, "x"), None);
    let (field, reason) = invalid_reason(apply_err(&mut g, vec![linked("y", "y")]));
    assert_eq!(
        (field.as_str(), reason.as_str()),
        ("edits.0.duplicated_from", "must not name the source itself")
    );
    // The link is not a dependency: it blocks no delete and closes no cycle.
    apply_ok(&mut g, vec![add("a", "ix", "x"), linked("sa2", "sa")]);
}

/// Converting between reference and clone is one batch each way, and keeps the item.
#[test]
fn reference_and_clone_convert_in_one_batch_each() {
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "i1", "cam"), add("b", "i2", "cam")]);
    // Reference -> clone.
    apply_ok(
        &mut g,
        vec![duplicate("cam", "cam_c"), set_source("i1", "cam_c")],
    );
    assert_eq!(g.state().placements(&SourceId::new("cam")).count(), 1);
    assert_eq!(reported_original(&g, "cam_c").as_deref(), Some("cam"));
    // The clone changes independently of the original.
    apply_ok(
        &mut g,
        vec![set_settings("cam_c", &[("color", json!("#ff0000ff"))])],
    );
    assert_ne!(
        g.state()
            .source(&SourceId::new("cam_c"))
            .map(|s| s.settings()),
        g.state()
            .source(&SourceId::new("cam"))
            .map(|s| s.settings())
    );
    // Clone -> reference: back to `duplicated_from`, then drop the unplaced clone.
    let applied = apply_ok(
        &mut g,
        vec![
            set_source("i1", "cam"),
            Edit::SourceDelete {
                source_id: SourceId::new("cam_c"),
            },
        ],
    );
    assert_eq!(g.state().placements(&SourceId::new("cam")).count(), 2);
    assert!(g.state().source(&SourceId::new("cam_c")).is_none());
    assert_eq!(ids(&g, "a"), ["i1"]);
    // Undo restores the clone with its own settings and its link.
    g.apply(&applied.inverse.edits, None).expect("undo");
    assert_eq!(reported_original(&g, "cam_c").as_deref(), Some("cam"));
    assert_eq!(
        g.state()
            .item(&ItemId::new("i1"))
            .map(|(_, i)| i.source_id().as_str()),
        Some("cam_c")
    );
}

fn mix_create(id: &str, input: MixInput) -> Edit {
    Edit::VideoMixCreate {
        mix_id: VideoMixId::new(id),
        name: format!("Mix {id}"),
        mix: VideoMix {
            input,
            resolution: MixResolution {
                width: 1280,
                height: 720,
            },
            fps_divisor: 1,
        },
    }
}

fn set_mix(output: &str, mix: Option<&str>) -> Edit {
    Edit::OutputSetVideoMix {
        output_id: OutputId::new(output),
        mix_id: mix.map(VideoMixId::new),
    }
}

/// Every mix edit undoes exactly, deleting an output that shows a mix restores its
/// choice on undo, and a mix an output shows can't be deleted.
#[test]
fn video_mix_edits_invert() {
    let mut graph = graph();
    apply_ok(
        &mut graph,
        vec![
            scene_create("a"),
            output_create("yt", "rtmp://a.rtmp.youtube.com/live2"),
            mix_create(
                "side",
                MixInput::Scene {
                    scene_id: SceneId::new("a"),
                },
            ),
        ],
    );
    apply_ok(&mut graph, vec![set_mix("yt", Some("side"))]);
    assert_eq!(
        graph
            .state()
            .output(&OutputId::new("yt"))
            .and_then(|o| o.video_mix())
            .map(VideoMixId::as_str),
        Some("side")
    );
    let (field, reason) = invalid_reason(apply_err(
        &mut graph,
        vec![Edit::VideoMixDelete {
            mix_id: VideoMixId::new("side"),
        }],
    ));
    assert_eq!(field, "edits.0.mix_id");
    assert_eq!(
        reason,
        "video mix `side` is used by output `yt`; point it elsewhere first"
    );
    let updated = apply_ok(
        &mut graph,
        vec![Edit::VideoMixUpdate {
            mix_id: VideoMixId::new("side"),
            name: "Program".into(),
            mix: VideoMix {
                input: MixInput::Program,
                resolution: MixResolution {
                    width: 640,
                    height: 360,
                },
                fps_divisor: 2,
            },
        }],
    );
    assert_eq!(
        updated.inverse.edits,
        vec![
            mix_create(
                "side",
                MixInput::Scene {
                    scene_id: SceneId::new("a"),
                }
            )
            .into_update()
        ]
    );
    let deleted = apply_ok(
        &mut graph,
        vec![Edit::OutputDelete {
            output_id: OutputId::new("yt"),
        }],
    );
    assert_eq!(
        deleted.inverse.edits.last(),
        Some(&set_mix("yt", Some("side"))),
        "{:?}",
        deleted.inverse
    );
    apply_ok(
        &mut graph,
        vec![Edit::VideoMixDelete {
            mix_id: VideoMixId::new("side"),
        }],
    );
}

trait IntoUpdate {
    fn into_update(self) -> Edit;
}

impl IntoUpdate for Edit {
    /// A `video_mix.create` as the `video_mix.update` that sets the same name and mix.
    fn into_update(self) -> Edit {
        match self {
            Edit::VideoMixCreate { mix_id, name, mix } => {
                Edit::VideoMixUpdate { mix_id, name, mix }
            }
            other => other,
        }
    }
}

/// A mix that shows a scene blocks the scene's delete, and `delete.plan` points the mix
/// at the program instead, keeping its name, resolution and rate.
#[test]
fn a_mix_blocks_its_scenes_delete_and_the_plan_repoints_it() {
    let mut graph = graph();
    apply_ok(
        &mut graph,
        vec![
            scene_create("a"),
            scene_create("b"),
            mix_create(
                "side",
                MixInput::Scene {
                    scene_id: SceneId::new("a"),
                },
            ),
            mix_create(
                "other",
                MixInput::Scene {
                    scene_id: SceneId::new("b"),
                },
            ),
        ],
    );
    let error = apply_err(
        &mut graph,
        vec![Edit::SceneDelete {
            scene_id: SceneId::new("a"),
        }],
    );
    assert_eq!(
        blockers(error),
        vec![(
            EntityKind::VideoMix,
            "side".to_owned(),
            "mix.input.scene_id".to_owned()
        )]
    );
    let edits = plan(
        &graph,
        DeleteTarget::Scene {
            scene_id: SceneId::new("a"),
        },
    );
    assert_eq!(
        edits,
        vec![
            mix_create("side", MixInput::Program).into_update(),
            Edit::SceneDelete {
                scene_id: SceneId::new("a"),
            },
        ]
    );
    apply_ok(&mut graph, edits);
    assert_eq!(
        graph
            .state()
            .video_mix(&VideoMixId::new("other"))
            .and_then(|m| m.mix().scene())
            .map(SceneId::as_str),
        Some("b"),
        "a mix showing another scene is untouched"
    );
}

fn set_opacity(item: &str, opacity: f32) -> Edit {
    Edit::ItemSetOpacity {
        item_id: ItemId::new(item),
        scene_id: None,
        opacity: Finite32::new(opacity).expect("finite"),
    }
}

fn set_blend(item: &str, blend: BlendMode) -> Edit {
    Edit::ItemSetBlend {
        item_id: ItemId::new(item),
        blend,
    }
}

fn item_info(graph: &Graph, item: &str) -> jstream_protocol::ItemInfo {
    graph
        .state()
        .item(&ItemId::new(item))
        .expect("invariant: the item exists")
        .1
        .to_info()
}

/// Opacity is checked to [0, 1], reported, and undone to the previous value; every blend
/// mode is taken, since the compositor draws them all, and undone to the last.
#[test]
fn opacity_and_blend_are_checked_reported_and_undone() {
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "i", "cam")]);
    let info = item_info(&g, "i");
    assert_eq!(
        (info.opacity, info.blend),
        (Finite32::ONE, BlendMode::Normal)
    );
    assert!(
        g.state()
            .item(&ItemId::new("i"))
            .expect("exists")
            .1
            .effects()
            .is_empty()
    );

    let applied = apply_ok(&mut g, vec![set_opacity("i", 0.25)]);
    assert_eq!(applied.inverse.edits, vec![set_opacity("i", 1.0)]);
    assert_eq!(item_info(&g, "i").opacity.get(), 0.25);
    // Above 1 is a gain on the item's light, up to MAX_OPACITY (#1101).
    for edge in [0.0, 1.0, 2.5, jstream_protocol::MAX_OPACITY] {
        apply_ok(&mut g, vec![set_opacity("i", edge)]);
        assert_eq!(item_info(&g, "i").opacity.get(), edge);
    }
    for bad in [-0.01, 4.01, 8.0] {
        let (field, reason) = invalid_reason(apply_err(&mut g, vec![set_opacity("i", bad)]));
        assert_eq!(field, "edits.0.opacity", "{bad}");
        assert!(reason.contains("0 to 4"), "{reason}");
    }
    // The same addressing as every placement edit.
    let elsewhere = Edit::ItemSetOpacity {
        item_id: ItemId::new("i"),
        scene_id: Some(SceneId::new("b")),
        opacity: Finite32::ONE,
    };
    let (field, _) = invalid_reason(apply_err(&mut g, vec![elsewhere]));
    assert_eq!(field, "edits.0.scene_id");

    let applied = apply_ok(&mut g, vec![set_blend("i", BlendMode::Normal)]);
    assert_eq!(
        applied.inverse.edits,
        vec![set_blend("i", BlendMode::Normal)]
    );
    let mut last = BlendMode::Normal;
    for mode in BlendMode::ALL.into_iter().skip(1) {
        let applied = apply_ok(&mut g, vec![set_blend("i", mode)]);
        assert_eq!(applied.inverse.edits, vec![set_blend("i", last)]);
        assert_eq!(item_info(&g, "i").blend, mode);
        last = mode;
    }
    assert!(matches!(
        apply_err(&mut g, vec![set_blend("ghost", BlendMode::Normal)]),
        ProtocolError::NotFound {
            entity: EntityKind::Item,
            ..
        }
    ));
}

/// `item.add` takes an opacity and a blend mode, checked like the set edits, and
/// `item.remove`'s inverse puts back an opacity other than 1 and a mode other than
/// `normal`.
#[test]
fn item_add_takes_opacity_and_blend_and_remove_restores_them() {
    let mut g = fixture();
    let with = |opacity: f32, blend: BlendMode| Edit::ItemAdd {
        scene_id: SceneId::new("a"),
        item_id: ItemId::new("i"),
        source_id: SourceId::new("cam"),
        transform: None,
        geometry: None,
        opacity: Some(Finite32::new(opacity).expect("finite")),
        blend: Some(blend),
    };
    let (field, _) = invalid_reason(apply_err(&mut g, vec![with(4.5, BlendMode::Normal)]));
    assert_eq!(field, "edits.0.opacity");
    apply_ok(&mut g, vec![with(0.5, BlendMode::Screen)]);
    assert_eq!(item_info(&g, "i").opacity.get(), 0.5);
    assert_eq!(item_info(&g, "i").blend, BlendMode::Screen);

    let before = g.state().clone();
    let removed = apply_ok(
        &mut g,
        vec![Edit::ItemRemove {
            item_id: ItemId::new("i"),
        }],
    );
    let Edit::ItemAdd { opacity, blend, .. } = &removed.inverse.edits[0] else {
        panic!("not an item.add: {:?}", removed.inverse.edits);
    };
    assert_eq!(*opacity, Finite32::new(0.5));
    assert_eq!(*blend, Some(BlendMode::Screen));
    apply_ok(&mut g, removed.inverse.edits);
    assert_eq!(g.state(), &before);
}

/// `item.set_locked` locks the item, its inverse unlocks it, and removing a locked item is
/// undone locked.
#[test]
fn a_lock_is_undone_and_survives_a_removal() {
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "i1", "cam"), add("a", "i2", "cam")]);
    let item = || ItemId::new("i1");
    let missing = apply_err(
        &mut g,
        vec![Edit::ItemSetLocked {
            item_id: ItemId::new("nope"),
            locked: true,
        }],
    );
    assert!(
        matches!(missing, ProtocolError::NotFound { .. }),
        "{missing:?}"
    );
    let locked = apply_ok(
        &mut g,
        vec![Edit::ItemSetLocked {
            item_id: item(),
            locked: true,
        }],
    );
    assert!(item_info(&g, "i1").locked);
    assert_eq!(
        locked.inverse.edits,
        [Edit::ItemSetLocked {
            item_id: item(),
            locked: false,
        }]
    );
    let before = g.state().clone();
    let removed = apply_ok(&mut g, vec![Edit::ItemRemove { item_id: item() }]);
    assert!(removed.inverse.edits.contains(&Edit::ItemSetLocked {
        item_id: item(),
        locked: true,
    }));
    apply_ok(&mut g, removed.inverse.edits);
    assert_eq!(g.state(), &before);
}

/// `item.set_effects_space` sets where the item's effects run, its inverse puts the old
/// space back, and removing a canvas-space item is undone in canvas space.
#[test]
fn an_effects_space_is_undone_and_survives_a_removal() {
    let mut g = fixture();
    apply_ok(&mut g, vec![add("a", "i1", "cam")]);
    let item = || ItemId::new("i1");
    let set = |space| Edit::ItemSetEffectsSpace {
        item_id: item(),
        space,
    };
    let missing = apply_err(
        &mut g,
        vec![Edit::ItemSetEffectsSpace {
            item_id: ItemId::new("nope"),
            space: EffectsSpace::Canvas,
        }],
    );
    assert!(
        matches!(missing, ProtocolError::NotFound { .. }),
        "{missing:?}"
    );
    assert!(item_info(&g, "i1").effects_space.is_box(), "added as box");
    let changed = apply_ok(&mut g, vec![set(EffectsSpace::Canvas)]);
    assert_eq!(item_info(&g, "i1").effects_space, EffectsSpace::Canvas);
    assert_eq!(changed.inverse.edits, [set(EffectsSpace::Box)]);
    let before = g.state().clone();
    let removed = apply_ok(&mut g, vec![Edit::ItemRemove { item_id: item() }]);
    assert!(removed.inverse.edits.contains(&set(EffectsSpace::Canvas)));
    apply_ok(&mut g, removed.inverse.edits);
    assert_eq!(g.state(), &before);
}

mod cameras;
mod channels;
mod filters;
mod keyframes;
mod scene_folders;
mod timelines;
mod values;

fn tone_create(id: &str) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: format!("Tone {id}"),
        kind: SourceKind::Builtin {
            kind: "tone".into(),
        },
        settings: Settings::new(),
        duplicated_from: None,
    }
}

fn db(value: f32) -> Finite32 {
    Finite32::new(value).expect("finite")
}

/// An audio input follows `always` and sends to the master at 0 dB, a nested scene follows
/// `when_shown` and sends nowhere, and a kind without audio has no audio settings.
#[test]
fn new_sources_get_their_kinds_audio_defaults() {
    let mut graph = fixture();
    apply_ok(&mut graph, vec![tone_create("t")]);
    let state = graph.state();
    let audio = |id: &str| {
        state
            .source(&SourceId::new(id))
            .and_then(|s| s.audio().copied())
    };
    assert_eq!(audio("t"), Some(SourceAudio::new(AudioFollow::Always)));
    assert_eq!(audio("sa"), Some(SourceAudio::new(AudioFollow::WhenShown)));
    assert_eq!(audio("cam"), None);
    let sends: Vec<_> = state
        .sends()
        .map(|(source, bus, gain)| (source.as_str(), bus.as_str(), gain))
        .collect();
    assert_eq!(sends, [("t", "master", Finite32::ZERO)]);
}

/// A copy takes the original's audio settings and sends; deleting a source takes its
/// sends with it and its inverse puts back exactly what the delete removed.
#[test]
fn duplicate_copies_audio_and_delete_restores_it() {
    let mut graph = fixture();
    apply_ok(
        &mut graph,
        vec![
            tone_create("t"),
            Edit::BusCreate {
                bus_id: BusId::new("vod"),
                name: "VOD".into(),
            },
            Edit::SendSet {
                source_id: SourceId::new("t"),
                bus_id: BusId::new("vod"),
                gain_db: db(-3.0),
            },
            Edit::SendRemove {
                source_id: SourceId::new("t"),
                bus_id: BusId::master(),
            },
            Edit::SourceSetAudio {
                source_id: SourceId::new("t"),
                enabled: Some(false),
                follow: None,
                gain_db: Some(db(-6.0)),
                muted: None,
            },
            Edit::SourceDuplicate {
                source_id: SourceId::new("t"),
                new_source_id: SourceId::new("t2"),
                name: "Copy".into(),
            },
        ],
    );
    let state = graph.state();
    let (t, t2) = (SourceId::new("t"), SourceId::new("t2"));
    assert_eq!(
        state.source(&t2).and_then(|s| s.audio().copied()),
        state.source(&t).and_then(|s| s.audio().copied())
    );
    assert_eq!(state.send(&t2, &BusId::new("vod")), Some(db(-3.0)));
    assert_eq!(state.send(&t2, &BusId::master()), None);

    let applied = apply_ok(&mut graph, vec![Edit::SourceDelete { source_id: t2 }]);
    assert_eq!(
        applied.inverse.edits[1..],
        [
            Edit::SendRemove {
                source_id: SourceId::new("t2"),
                bus_id: BusId::master(),
            },
            Edit::SendSet {
                source_id: SourceId::new("t2"),
                bus_id: BusId::new("vod"),
                gain_db: db(-3.0),
            },
            Edit::SourceSetAudio {
                source_id: SourceId::new("t2"),
                enabled: Some(false),
                follow: None,
                gain_db: Some(db(-6.0)),
                muted: None,
            },
        ]
    );
}

/// Deleting a bus deletes the sends into it, and its inverse restores the bus, its
/// fader and the sends.
#[test]
fn deleting_a_bus_takes_its_sends_and_undoes_exactly() {
    let mut graph = fixture();
    let vod = BusId::new("vod");
    apply_ok(
        &mut graph,
        vec![
            tone_create("t"),
            Edit::BusCreate {
                bus_id: vod.clone(),
                name: "VOD".into(),
            },
            Edit::BusSetFader {
                bus_id: vod.clone(),
                gain_db: None,
                muted: Some(true),
            },
            Edit::SendSet {
                source_id: SourceId::new("t"),
                bus_id: vod.clone(),
                gain_db: db(-3.0),
            },
        ],
    );
    let applied = apply_ok(
        &mut graph,
        vec![Edit::BusDelete {
            bus_id: vod.clone(),
        }],
    );
    assert_eq!(graph.state().bus(&vod), None);
    assert_eq!(graph.state().send(&SourceId::new("t"), &vod), None);
    assert_eq!(applied.inverse.edits.len(), 3);
    let error = apply_err(
        &mut graph,
        vec![Edit::BusDelete {
            bus_id: BusId::master(),
        }],
    );
    assert_eq!(
        invalid_reason(error),
        (
            "edits.0.bus_id".to_owned(),
            "the master bus can't be deleted".to_owned()
        )
    );
}

/// An output carries one bus (0.59): the edit sets it and undoes exactly, an output's
/// delete gives it back, and a bus an output carries blocks its delete until
/// `delete.plan` moves the output to the master, which a running output refuses.
#[test]
fn an_output_carries_a_bus_that_blocks_its_delete() {
    let mut graph = fixture();
    let vod = BusId::new("vod");
    let yt = OutputId::new("yt");
    apply_ok(
        &mut graph,
        vec![
            output_create("yt", "rtmp://live.example.com/app"),
            Edit::BusCreate {
                bus_id: vod.clone(),
                name: "VOD".into(),
            },
        ],
    );
    let bus_of = |graph: &Graph| graph.state().output(&yt).map(|o| o.audio_bus().clone());
    assert_eq!(bus_of(&graph), Some(BusId::master()));
    let applied = apply_ok(
        &mut graph,
        vec![Edit::OutputSetAudioBuses {
            output_id: yt.clone(),
            audio_buses: vec![vod.clone()],
        }],
    );
    assert_eq!(bus_of(&graph), Some(vod.clone()));
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::OutputSetAudioBuses {
            output_id: yt.clone(),
            audio_buses: vec![BusId::master()],
        }]
    );
    assert_eq!(
        graph.state().output(&yt).map(|o| o.to_info().audio_buses),
        Some(vec![vod.clone()])
    );

    let error = apply_err(
        &mut graph,
        vec![Edit::BusDelete {
            bus_id: vod.clone(),
        }],
    );
    let ProtocolError::InvalidArgument { blockers, .. } = error else {
        panic!("not blocked: {error:?}");
    };
    assert_eq!(
        blockers,
        vec![jstream_protocol::Blocker {
            entity: EntityKind::Output,
            id: "yt".into(),
            field: "audio_buses".into(),
        }]
    );
    let plan = graph.delete_plan(&jstream_protocol::DeleteTarget::Bus {
        bus_id: vod.clone(),
    });
    let Ok(QueryResult::DeletePlan { edits, .. }) = plan else {
        panic!("no plan: {plan:?}");
    };
    assert_eq!(
        edits,
        vec![
            Edit::OutputSetAudioBuses {
                output_id: yt.clone(),
                audio_buses: vec![BusId::master()],
            },
            Edit::BusDelete {
                bus_id: vod.clone()
            },
        ]
    );
    // While `yt` runs it reads `vod`, so the plan is refused rather than leave it
    // silent; keeping its bus is fine.
    let running = BTreeSet::from([yt.clone()]);
    let refused = graph
        .clone()
        .apply_with_running(&edits, None, &running)
        .expect_err("a running output can't move");
    assert_eq!(
        refused,
        ProtocolError::invalid_argument(
            "edits.0.output_id",
            "output `yt` is running; stop it first"
        )
    );
    graph
        .clone()
        .apply_with_running(
            &[Edit::OutputSetAudioBuses {
                output_id: yt.clone(),
                audio_buses: vec![vod.clone()],
            }],
            None,
            &running,
        )
        .expect("the same bus");

    let applied = apply_ok(
        &mut graph,
        vec![Edit::OutputDelete {
            output_id: yt.clone(),
        }],
    );
    assert!(applied.inverse.edits.contains(&Edit::OutputSetAudioBuses {
        output_id: yt.clone(),
        audio_buses: vec![vod.clone()],
    }));
    apply_ok(&mut graph, applied.inverse.edits);
    assert_eq!(bus_of(&graph), Some(vod));
}

/// A bus's monitor (0.42) is set, changed and taken away, each undone exactly; a
/// deleted bus's inverse gives its monitor back; `BusMonitor::problem` refuses a bad
/// one on `monitor.<field>`.
#[test]
fn a_bus_monitor_is_set_undone_and_restored_with_its_bus() {
    let mut graph = fixture();
    let vod = BusId::new("vod");
    let monitor = |device: &str, tap| jstream_protocol::BusMonitor {
        device: device.into(),
        tap,
    };
    apply_ok(
        &mut graph,
        vec![Edit::BusCreate {
            bus_id: vod.clone(),
            name: "VOD".into(),
        }],
    );
    assert_eq!(graph.state().bus(&vod).and_then(|b| b.monitor()), None);
    let pre = monitor("headphones", jstream_protocol::MonitorTap::PreFilters);
    let applied = apply_ok(
        &mut graph,
        vec![Edit::BusSetMonitor {
            bus_id: vod.clone(),
            monitor: Some(pre.clone()),
        }],
    );
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::BusSetMonitor {
            bus_id: vod.clone(),
            monitor: None,
        }]
    );
    assert_eq!(
        graph.state().bus(&vod).map(|b| b.to_info().monitor),
        Some(Some(pre.clone()))
    );
    let master = monitor("", jstream_protocol::MonitorTap::PostFilters);
    apply_ok(
        &mut graph,
        vec![Edit::BusSetMonitor {
            bus_id: BusId::master(),
            monitor: Some(master.clone()),
        }],
    );
    let applied = apply_ok(
        &mut graph,
        vec![Edit::BusDelete {
            bus_id: vod.clone(),
        }],
    );
    assert!(applied.inverse.edits.contains(&Edit::BusSetMonitor {
        bus_id: vod.clone(),
        monitor: Some(pre),
    }));
    let applied = apply_ok(
        &mut graph,
        vec![Edit::BusSetMonitor {
            bus_id: BusId::master(),
            monitor: None,
        }],
    );
    assert_eq!(
        applied.inverse.edits,
        vec![Edit::BusSetMonitor {
            bus_id: BusId::master(),
            monitor: Some(master),
        }]
    );
    let refused = |device: &str, tap| {
        invalid_reason(apply_err(
            &mut graph.clone(),
            vec![Edit::BusSetMonitor {
                bus_id: BusId::master(),
                monitor: Some(monitor(device, tap)),
            }],
        ))
        .0
    };
    assert_eq!(
        refused("", jstream_protocol::MonitorTap::Unknown),
        "edits.0.monitor.tap"
    );
    assert_eq!(
        refused("a\tb", jstream_protocol::MonitorTap::PreFilters),
        "edits.0.monitor.device"
    );
    assert_eq!(
        refused(&"d".repeat(513), jstream_protocol::MonitorTap::PostFilters),
        "edits.0.monitor.device"
    );
}

#[test]
fn a_filter_kind_cannot_be_created_as_a_source() {
    let mut graph = graph().with_kinds([KindDescriptor {
        kind_id: "clap/org.example.gain".into(),
        category: KindCategory::AudioFilter,
        name: "Gain".into(),
        version: 1,
        video: false,
        audio: true,
        max_outset_px: None,
        params: vec![],
    }]);
    let (field, reason) = invalid_reason(apply_err(
        &mut graph,
        vec![Edit::SourceCreate {
            source_id: SourceId::new("x"),
            name: "x".into(),
            kind: SourceKind::Builtin {
                kind: "clap/org.example.gain".into(),
            },
            settings: Settings::new(),
            duplicated_from: None,
        }],
    ));
    assert_eq!(field, "edits.0.kind.kind");
    assert!(reason.contains("filter kind"), "{reason}");
}

mod hotkeys {
    //! Hotkey bindings and their delete rule: deleting what a binding names removes the
    //! binding in the same edit, and undo restores both.

    use super::{apply_err, apply_ok, fixture, output_create, plan};
    use crate::Graph;
    use jstream_protocol::{
        Action, Chord, DeleteTarget, Easing, Edit, EntityKind, HotkeyBinding, OutputId,
        ProtocolError, SceneId, Settings, SourceId, TransitionPresetId,
    };

    fn switch(scene: &str) -> Action {
        Action::SceneSwitch {
            scene_id: SceneId::new(scene),
            preset_id: None,
            via: Vec::new(),
        }
    }

    fn start(output: &str) -> Action {
        Action::OutputStart {
            output_id: OutputId::new(output),
        }
    }

    fn set(chord: &str, action: Action) -> Edit {
        Edit::HotkeySet {
            chord: Chord::new(chord),
            action,
        }
    }

    /// Deletes scene `id` with the `scene` source `s<id>` that shows it.
    fn delete_scene(id: &str) -> Vec<Edit> {
        vec![
            Edit::SourceDelete {
                source_id: SourceId::new(format!("s{id}")),
            },
            Edit::SceneDelete {
                scene_id: SceneId::new(id),
            },
        ]
    }

    fn chords(graph: &Graph) -> Vec<&str> {
        graph.state().hotkeys().map(|(c, _)| c.as_str()).collect()
    }

    /// Scenes a, b, c (fixture), output `yt`; `F1` and `F2` switch to `a`, `F3` to `b`,
    /// `Ctrl+Digit1` starts `yt`.
    fn bound() -> Graph {
        let mut graph = fixture();
        apply_ok(
            &mut graph,
            vec![
                output_create("yt", "rtmp://a.example/live"),
                set("F1", switch("a")),
                set("F2", switch("a")),
                set("F3", switch("b")),
                set("Ctrl+Digit1", start("yt")),
            ],
        );
        graph
    }

    #[test]
    fn set_and_clear_are_exact_inverses() {
        let mut graph = fixture();
        let applied = apply_ok(&mut graph, vec![set("F1", switch("a"))]);
        assert_eq!(
            applied.inverse.edits,
            vec![Edit::HotkeyClear {
                chord: Chord::new("F1"),
                action: Some(switch("a")),
            }]
        );
        assert_eq!(
            graph.state().hotkey(&Chord::new("F1")).first(),
            Some(&switch("a"))
        );
        let applied = apply_ok(
            &mut graph,
            vec![Edit::HotkeyClear {
                action: None,
                chord: Chord::new("F1"),
            }],
        );
        assert_eq!(applied.inverse.edits, vec![set("F1", switch("a"))]);
        assert!(chords(&graph).is_empty());
    }

    /// A wheel chord binds an action that takes a step, `scene.zoom_camera`, and
    /// nothing else.
    #[test]
    fn a_wheel_chord_binds_only_an_action_that_takes_steps() {
        let mut graph = fixture();
        let zoom = |steps| Action::SceneZoomCamera {
            scene_id: SceneId::new("a"),
            steps,
        };
        apply_ok(
            &mut graph,
            vec![
                set("Ctrl+WheelUp", zoom(1)),
                set("Ctrl+WheelDown", zoom(-1)),
            ],
        );
        assert_eq!(
            graph.state().hotkey(&Chord::new("Ctrl+WheelDown")).first(),
            Some(&zoom(-1))
        );
        assert_eq!(
            apply_err(&mut graph, vec![set("Shift+WheelUp", switch("b"))]),
            ProtocolError::invalid_argument(
                "edits.0.action.type",
                "a wheel chord runs once per notch, so it can only be bound to an action \
                 that takes one step, such as `scene.zoom_camera`",
            )
        );
        // A key binds a step action too.
        apply_ok(&mut graph, vec![set("Equal", zoom(1))]);
    }

    /// Rebinding is a clear then a set, in one batch; a set alone adds an action, and an
    /// equal one is refused.
    #[test]
    fn a_bound_chord_is_rebound_by_a_clear_and_a_set() {
        let mut graph = bound();
        assert_eq!(
            apply_err(&mut graph, vec![set("F1", switch("a"))]),
            ProtocolError::AlreadyExists {
                entity: EntityKind::Hotkey,
                id: "F1".into(),
            }
        );
        apply_ok(
            &mut graph,
            vec![
                Edit::HotkeyClear {
                    action: None,
                    chord: Chord::new("F1"),
                },
                set("F1", switch("b")),
            ],
        );
        assert_eq!(graph.state().hotkey(&Chord::new("F1")), [switch("b")]);
    }

    /// A chord runs several actions in the order they were bound; clearing one keeps the
    /// others, and every inverse puts the chord back exactly, order and labels included.
    #[test]
    fn a_chord_runs_several_actions_in_order() {
        let mut graph = bound();
        let f1 = Chord::new("F1");
        apply_ok(
            &mut graph,
            vec![set("F1", start("yt")), set("F1", switch("b"))],
        );
        assert_eq!(
            graph.state().hotkey(&f1),
            [switch("a"), start("yt"), switch("b")]
        );
        assert_eq!(
            graph
                .state()
                .hotkey_bindings()
                .iter()
                .filter(|b| b.chord == f1)
                .count(),
            3
        );
        // Clearing the first action restores it in its place.
        let applied = apply_ok(
            &mut graph,
            vec![Edit::HotkeyClear {
                chord: f1.clone(),
                action: Some(switch("a")),
            }],
        );
        assert_eq!(graph.state().hotkey(&f1), [start("yt"), switch("b")]);
        assert_eq!(
            applied.inverse.edits,
            vec![
                Edit::HotkeyClear {
                    chord: f1.clone(),
                    action: Some(start("yt")),
                },
                Edit::HotkeyClear {
                    chord: f1.clone(),
                    action: Some(switch("b")),
                },
                set("F1", switch("a")),
                set("F1", start("yt")),
                set("F1", switch("b")),
            ]
        );
        // Deleting a scene takes only the actions naming it; undo puts them back.
        let applied = apply_ok(&mut graph, delete_scene("b"));
        assert_eq!(graph.state().hotkey(&f1), [start("yt")]);
        assert_eq!(
            applied.removed_hotkeys,
            vec![
                HotkeyBinding::new(f1.clone(), &switch("b")),
                HotkeyBinding::new(Chord::new("F3"), &switch("b")),
            ]
        );
        // Clearing without an action clears them all.
        apply_ok(
            &mut graph,
            vec![Edit::HotkeyClear {
                chord: f1.clone(),
                action: None,
            }],
        );
        assert!(graph.state().hotkey(&f1).is_empty());
    }

    #[test]
    fn deleting_a_scene_removes_its_bindings_and_undo_restores_them() {
        let mut graph = bound();
        let applied = apply_ok(&mut graph, delete_scene("a"));
        assert_eq!(chords(&graph), ["Ctrl+Digit1", "F3"]);
        assert_eq!(
            applied.removed_hotkeys,
            vec![
                HotkeyBinding::new(Chord::new("F1"), &switch("a")),
                HotkeyBinding::new(Chord::new("F2"), &switch("a")),
            ]
        );
        // The bindings come back after the scene they name.
        let names: Vec<_> = applied.inverse.edits.iter().map(Edit::name).collect();
        assert_eq!(
            names,
            [
                "scene.create",
                "scene.reorder",
                "hotkey.set",
                "hotkey.set",
                "source.create"
            ]
        );
    }

    #[test]
    fn deleting_an_output_removes_its_bindings_and_undo_restores_them() {
        let mut graph = bound();
        let applied = apply_ok(
            &mut graph,
            vec![Edit::OutputDelete {
                output_id: OutputId::new("yt"),
            }],
        );
        assert_eq!(chords(&graph), ["F1", "F2", "F3"]);
        assert_eq!(
            applied.removed_hotkeys,
            vec![HotkeyBinding::new(Chord::new("Ctrl+Digit1"), &start("yt"))]
        );
    }

    /// No action names a source yet, so a source's delete keeps every binding.
    #[test]
    fn deleting_a_source_keeps_bindings_that_dont_name_it() {
        let mut graph = bound();
        let applied = apply_ok(
            &mut graph,
            vec![Edit::SourceDelete {
                source_id: SourceId::new("cam"),
            }],
        );
        assert_eq!(chords(&graph), ["Ctrl+Digit1", "F1", "F2", "F3"]);
        assert!(applied.removed_hotkeys.is_empty());
    }

    /// A binding is not a blocker: the plan lists it beside the edits, and needs no edit
    /// for it.
    #[test]
    fn delete_plan_lists_the_bindings_its_delete_removes() {
        let graph = bound();
        let result = graph.query(&jstream_protocol::Query::DeletePlan {
            target: DeleteTarget::Scene {
                scene_id: SceneId::new("b"),
            },
        });
        let Some(Ok(jstream_protocol::QueryResult::DeletePlan { hotkeys, .. })) = result else {
            panic!("expected a delete plan, got {result:?}");
        };
        assert_eq!(
            hotkeys,
            vec![HotkeyBinding::new(Chord::new("F3"), &switch("b"))]
        );
        let edits = plan(
            &graph,
            DeleteTarget::Scene {
                scene_id: SceneId::new("b"),
            },
        );
        assert!(edits.iter().all(|e| e.name() != "hotkey.clear"));
        let mut applied = graph.clone();
        assert!(applied.apply(&edits, Some(graph.rev())).is_ok());
        assert_eq!(chords(&applied), ["Ctrl+Digit1", "F1", "F2"]);
    }

    /// If another client bound a restored chord since, the inverse adds the restored action
    /// beside that binding rather than overwriting it, and undo history sees the two
    /// batches touch the same binding.
    #[test]
    fn undoing_a_delete_keeps_a_binding_made_since() {
        let mut graph = bound();
        let applied = graph.apply(&delete_scene("b"), None).expect("applies");
        apply_ok(&mut graph, vec![set("F3", switch("a"))]);
        graph
            .apply(&applied.inverse.edits, None)
            .expect("the inverse applies");
        assert_eq!(
            graph.state().hotkey(&Chord::new("F3")),
            [switch("a"), switch("b")]
        );
        // And the two batches touch the same binding, so undo history sees the conflict
        // before applying anything.
        let rebind = crate::Touched::of(&[set("F3", switch("a"))], &[]);
        assert!(applied.touched.conflicts_with(&rebind));
    }

    #[test]
    fn an_action_that_names_nothing_can_be_bound_and_a_scene_delete_keeps_it() {
        let mut graph = bound();
        apply_ok(&mut graph, vec![set("F9", Action::AudioResetLoudness {})]);
        let applied = apply_ok(&mut graph, delete_scene("a"));
        assert!(
            applied
                .removed_hotkeys
                .iter()
                .all(|b| b.chord.as_str() != "F9")
        );
        assert_eq!(
            graph.state().hotkey(&Chord::new("F9")).first(),
            Some(&Action::AudioResetLoudness {})
        );
    }

    #[test]
    fn a_binding_must_name_objects_that_exist_and_keep_no_secret() {
        let mut graph = fixture();
        assert_eq!(
            apply_err(&mut graph, vec![set("F1", start("ghost"))]),
            ProtocolError::NotFound {
                entity: EntityKind::Output,
                id: "ghost".into(),
            }
        );
        let error = apply_err(
            &mut graph,
            vec![set(
                "F1",
                Action::OutputSetKey {
                    output_id: OutputId::new("ghost"),
                    key: jstream_protocol::SecretString::new("live_abc"),
                },
            )],
        );
        let ProtocolError::InvalidArgument { field, reason, .. } = &error else {
            panic!("expected invalid_argument, got {error:?}");
        };
        assert_eq!(field, "edits.0.action.type");
        assert!(!reason.contains("live_abc"), "{reason}");
        // Session-only, server-answered and YouTube actions can't be bound either.
        for action in [
            Action::PreviewUnsubscribe { channel: 1 },
            Action::LiveCancel {
                gesture_id: jstream_protocol::GestureId::new("drag"),
            },
            Action::PairingStart,
            Action::YoutubeSignOut,
        ] {
            let error = apply_err(&mut graph, vec![set("F1", action)]);
            let ProtocolError::InvalidArgument { field, .. } = &error else {
                panic!("expected invalid_argument, got {error:?}");
            };
            assert_eq!(field, "edits.0.action.type");
        }
        assert_eq!(
            apply_err(&mut graph, vec![set("ctrl+a", switch("a"))]),
            ProtocolError::invalid_argument(
                "edits.0.chord",
                "`a` is not a key code this engine knows, such as `KeyA` or `F1`",
            )
        );
        // A scene created earlier in the same batch can be bound.
        apply_ok(
            &mut graph,
            vec![super::scene_create("new"), set("F9", switch("new"))],
        );
    }

    /// A bound `values.set` is checked as the call would be: a bad name or an oversized
    /// value is refused at bind time, so the binding never fails every press.
    #[test]
    fn a_bound_value_set_is_checked_at_bind_time() {
        let mut graph = fixture();
        let values_set = |name: &str, value: serde_json::Value| Action::ValuesSet {
            name: name.into(),
            value: Some(value),
        };
        for (action, at) in [
            (
                values_set("Status", serde_json::json!(1)),
                "edits.0.action.name",
            ),
            (
                values_set(
                    "status",
                    serde_json::json!("x".repeat(jstream_protocol::MAX_VALUE_BYTES)),
                ),
                "edits.0.action.value",
            ),
        ] {
            let error = apply_err(&mut graph, vec![set("F1", action)]);
            let ProtocolError::InvalidArgument { field, .. } = &error else {
                panic!("expected invalid_argument, got {error:?}");
            };
            assert_eq!(field, at);
        }
        apply_ok(
            &mut graph,
            vec![set(
                "F1",
                values_set("status.text", serde_json::json!("On air")),
            )],
        );
        let removal = Action::ValuesSet {
            name: "status.text".into(),
            value: None,
        };
        apply_ok(&mut graph, vec![set("F2", removal)]);
    }

    /// A binding to something the batch deletes later goes with it; one the batch binds
    /// after the delete is refused.
    #[test]
    fn bindings_follow_deletes_within_a_batch() {
        let mut graph = fixture();
        let mut edits = vec![set("F1", switch("a"))];
        edits.extend(delete_scene("a"));
        let applied = apply_ok(&mut graph, edits);
        assert!(chords(&graph).is_empty());
        assert_eq!(applied.removed_hotkeys.len(), 1);
        let mut edits = delete_scene("b");
        edits.push(set("F1", switch("b")));
        assert_eq!(
            apply_err(&mut graph, edits),
            ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: "b".into(),
            }
        );
    }

    /// A switch that names a preset binds to it too: the preset must exist, and
    /// deleting it removes the binding, which undo restores.
    #[test]
    fn a_switch_naming_a_preset_follows_the_preset() {
        let mut graph = fixture();
        let with_preset = Action::SceneSwitch {
            scene_id: SceneId::new("a"),
            preset_id: Some(TransitionPresetId::new("wipe")),
            via: Vec::new(),
        };
        assert_eq!(
            apply_err(&mut graph, vec![set("F5", with_preset.clone())]),
            ProtocolError::NotFound {
                entity: EntityKind::Transition,
                id: "wipe".into(),
            }
        );
        apply_ok(
            &mut graph,
            vec![
                Edit::TransitionCreate {
                    preset_id: TransitionPresetId::new("wipe"),
                    name: "Wipe".into(),
                    kind: "fade".into(),
                    duration_ms: 500,
                    easing: Easing::Linear,
                    settings: Settings::new(),
                },
                set("F5", with_preset.clone()),
                set("F6", switch("a")),
            ],
        );
        let applied = apply_ok(
            &mut graph,
            vec![Edit::TransitionDelete {
                preset_id: TransitionPresetId::new("wipe"),
            }],
        );
        assert_eq!(chords(&graph), ["F6"]);
        assert_eq!(
            applied.removed_hotkeys,
            vec![HotkeyBinding::new(Chord::new("F5"), &with_preset)]
        );
        apply_ok(&mut graph, applied.inverse.edits);
        assert_eq!(chords(&graph), ["F5", "F6"]);
        assert_eq!(
            graph.state().hotkey(&Chord::new("F5")).first(),
            Some(&with_preset)
        );
    }

    fn pad(note: u8) -> jstream_protocol::Trigger {
        jstream_protocol::Trigger::MidiNote {
            note,
            channel: Some(10),
            input: None,
        }
    }

    fn bind(trigger: jstream_protocol::Trigger, action: Action) -> Edit {
        Edit::BindingSet { trigger, action }
    }

    /// Controller bindings follow the hotkeys' rules: one equal action per trigger, set and
    /// clear are inverses, and a delete takes the bindings naming its target with it, both
    /// kinds in the same edit, and undo restores them after the target.
    #[test]
    fn controller_bindings_follow_the_hotkeys_rules() {
        let mut graph = bound();
        let applied = apply_ok(&mut graph, vec![bind(pad(36), switch("a"))]);
        assert_eq!(
            applied.inverse.edits,
            vec![Edit::BindingClear {
                trigger: pad(36),
                action: Some(switch("a")),
            }]
        );
        assert_eq!(
            apply_err(&mut graph, vec![bind(pad(36), switch("a"))]),
            ProtocolError::AlreadyExists {
                entity: EntityKind::Binding,
                id: "MIDI note 36 on channel 10".into(),
            }
        );
        // Any channel is another trigger.
        let any = jstream_protocol::Trigger::MidiNote {
            note: 36,
            channel: None,
            input: None,
        };
        apply_ok(
            &mut graph,
            vec![bind(any, switch("b")), bind(pad(37), start("yt"))],
        );
        assert_eq!(graph.state().bindings().count(), 3);

        let applied = apply_ok(&mut graph, delete_scene("a"));
        assert_eq!(
            applied.removed_bindings,
            vec![jstream_protocol::Binding::new(pad(36), &switch("a"))]
        );
        assert_eq!(applied.removed_hotkeys.len(), 2);
        let names: Vec<_> = applied.inverse.edits.iter().map(Edit::name).collect();
        assert_eq!(
            names,
            [
                "scene.create",
                "scene.reorder",
                "hotkey.set",
                "hotkey.set",
                "binding.set",
                "source.create"
            ]
        );
        apply_ok(&mut graph, applied.inverse.edits);
        assert_eq!(graph.state().bindings().count(), 3);

        // delete.plan lists them beside the hotkeys.
        let Some(Ok(jstream_protocol::QueryResult::DeletePlan { bindings, .. })) =
            graph.query(&jstream_protocol::Query::DeletePlan {
                target: DeleteTarget::Scene {
                    scene_id: SceneId::new("a"),
                },
            })
        else {
            panic!("a plan");
        };
        assert_eq!(
            bindings,
            vec![jstream_protocol::Binding::new(pad(36), &switch("a"))]
        );
    }
}

/// A stinger preset's scene holds the scene like any other reference: `scene.delete` is
/// refused with the preset as its blocker, and the delete plan sets the preset's `scene`
/// back to `null` before deleting the scene.
#[test]
fn a_stinger_preset_blocks_deleting_its_scene_and_the_plan_clears_it() {
    use jstream_protocol::{Easing, TransitionPresetId};
    let mut graph = fixture();
    let mut settings = Settings::new();
    settings.insert("scene", scene_ref("c"));
    apply_ok(
        &mut graph,
        vec![Edit::TransitionCreate {
            preset_id: TransitionPresetId::new("sting"),
            name: "Sting".into(),
            kind: jstream_protocol::STINGER.into(),
            duration_ms: 1000,
            easing: Easing::Linear,
            settings,
        }],
    );
    let error = apply_err(
        &mut graph,
        vec![Edit::SceneDelete {
            scene_id: SceneId::new("c"),
        }],
    );
    let ProtocolError::InvalidArgument { blockers, .. } = error else {
        panic!("not blocked: {error:?}");
    };
    // The fixture's `sc` source shows `c` too.
    assert_eq!(
        blockers,
        vec![
            jstream_protocol::Blocker {
                entity: EntityKind::Source,
                id: "sc".into(),
                field: "kind.scene_id".into(),
            },
            jstream_protocol::Blocker {
                entity: EntityKind::Transition,
                id: "sting".into(),
                field: "settings.scene".into(),
            },
        ]
    );
    let edits = plan(
        &graph,
        DeleteTarget::Scene {
            scene_id: SceneId::new("c"),
        },
    );
    let mut patch = Settings::new();
    patch.insert("scene", Value::Null);
    assert_eq!(
        edits,
        vec![
            Edit::TransitionUpdate {
                preset_id: TransitionPresetId::new("sting"),
                name: None,
                kind: None,
                duration_ms: None,
                easing: None,
                patch,
            },
            Edit::SourceDelete {
                source_id: SourceId::new("sc"),
            },
            Edit::SceneDelete {
                scene_id: SceneId::new("c"),
            },
        ]
    );
    let before = graph.clone();
    let applied = graph
        .apply(&edits, Some(before.rev()))
        .expect("plan applies");
    assert!(graph.state().scene(&SceneId::new("c")).is_none());
    graph
        .apply(&applied.inverse.edits, Some(applied.rev))
        .expect("undo applies");
    assert_eq!(graph.state(), before.state());
}

fn cast_create(id: &str, device_id: &str, name: &str) -> Edit {
    Edit::OutputCreate {
        output_id: OutputId::new(id),
        kind: OutputKind::Cast {
            device_id: device_id.into(),
            remote_device_name: name.into(),
        },
    }
}

#[test]
fn a_cast_output_names_its_device_within_bounds() {
    let mut g = graph();
    apply_ok(
        &mut g,
        vec![cast_create("tv", "4f1e9c2a7b3d", "Living Room TV")],
    );
    let output = g.state().output(&OutputId::new("tv")).unwrap();
    assert!(output.has_audio());
    apply_ok(&mut g, vec![cast_create("tv2", "abc", "")]);
    let long = "x".repeat(jstream_protocol::MAX_CAST_TEXT + 1);
    for (edit, field) in [
        (cast_create("a", "", "TV"), "edits.0.kind.device_id"),
        (cast_create("b", &long, "TV"), "edits.0.kind.device_id"),
        (
            cast_create("c", "id", &long),
            "edits.0.kind.remote_device_name",
        ),
        (cast_create("d", "id\n", "TV"), "edits.0.kind.device_id"),
        (
            cast_create("e", "id", "TV\u{7}"),
            "edits.0.kind.remote_device_name",
        ),
    ] {
        let (got, _) = invalid_reason(apply_err(&mut g, vec![edit]));
        assert_eq!(got, field);
    }
    // A cast output has no RTMP target.
    let err = apply_err(
        &mut g,
        vec![Edit::OutputSetTarget {
            output_id: OutputId::new("tv"),
            target: target("rtmp://example.com/app"),
        }],
    );
    assert_eq!(invalid_reason(err).0, "edits.0.output_id");
}
