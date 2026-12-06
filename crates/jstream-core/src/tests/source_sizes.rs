//! Source sizes as runtime state (B12): `source.sizes` reports each
//! source's current size, and `source.size_changed` announces every change, from a live
//! source's frames, a stored frame, and a deletion.

use super::{add, batch, connected, create, drain, edits, query, webcam};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Edit, Event, ItemId, PixelSize, Query, QueryResult, Settings, SourceId, SourceKind, SourceSize,
};
use serde_json::json;

fn color(id: &str, width: u32, height: u32) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "color".into(),
        },
        settings: Settings(
            [
                ("color".to_owned(), json!("#ff8000ff")),
                ("width".to_owned(), json!(width)),
                ("height".to_owned(), json!(height)),
            ]
            .into_iter()
            .collect(),
        ),
        duplicated_from: None,
    }
}

fn size(width: u32, height: u32) -> Option<PixelSize> {
    Some(PixelSize { width, height })
}

fn changed(id: &str, size: Option<PixelSize>) -> Event {
    Event::SourceSizeChanged {
        source_id: SourceId::new(id),
        size,
        depth: None,
        duration_ms: None,
        objects: Vec::new(),
        textures: Vec::new(),
        error: None,
        warning: None,
    }
}

/// Only the size events, in order.
fn size_events(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .filter(|event| matches!(event, Event::SourceSizeChanged { .. }))
        .collect()
}

fn sizes(control: &dyn Control) -> Vec<SourceSize> {
    match query(control, Query::SourceSizes).expect("source.sizes") {
        QueryResult::SourceSizes { sources } => sources,
        other => panic!("not source.sizes: {other:?}"),
    }
}

#[test]
fn sizes_follow_live_sources_stored_frames_and_deletes() {
    let engine = Engine::new();
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        edits(vec![
            create("a"),
            color("fill", 4, 2),
            // Not placed anywhere: a source the program doesn't show has a size too.
            color("spare", 8, 6),
            webcam(),
            add("a", "i1", "fill"),
            add("a", "i2", "webcam"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the sources were built in time");

    // The webcam is a capture, whose frames reach only the render thread: no size yet.
    assert_eq!(
        sizes(&control),
        vec![
            SourceSize {
                source_id: SourceId::new("fill"),
                size: size(4, 2),
                depth: None,
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
            SourceSize {
                source_id: SourceId::new("spare"),
                size: size(8, 6),
                depth: None,
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
            SourceSize {
                source_id: SourceId::new("webcam"),
                size: None,
                depth: None,
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
        ]
    );
    let mut announced = size_events(drain(&mut events));
    announced.sort_by_key(|event| format!("{event:?}"));
    assert_eq!(
        announced,
        vec![changed("fill", size(4, 2)), changed("spare", size(8, 6))]
    );

    // A rebuild at a new size is announced once; re-planning the same frame sends nothing.
    batch(
        &control,
        edits(vec![Edit::SourceSetSettings {
            source_id: SourceId::new("fill"),
            patch: Settings([("width".to_owned(), json!(16))].into_iter().collect()),
        }]),
    )
    .expect("resized");
    assert!(engine.settle_sources(), "rebuilt in time");
    engine.replan();
    assert_eq!(
        size_events(drain(&mut events)),
        vec![changed("fill", size(16, 2))]
    );

    // A stored frame gives the webcam its size, and wins over a live source's.
    engine
        .set_source_frame(&SourceId::new("webcam"), 2, 2, &[0; 16])
        .expect("frame");
    engine
        .set_source_frame(&SourceId::new("fill"), 3, 1, &[0; 12])
        .expect("frame");
    assert_eq!(
        size_events(drain(&mut events)),
        vec![changed("webcam", size(2, 2)), changed("fill", size(3, 1))]
    );

    // A deleted source loses its size, after the `state.changed` that deleted it.
    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("i1"),
            },
            Edit::SourceDelete {
                source_id: SourceId::new("fill"),
            },
        ]),
    )
    .expect("deleted");
    let after = drain(&mut events);
    assert!(
        matches!(
            after.as_slice(),
            [Event::StateChanged { .. }, Event::SourceSizeChanged { .. }]
        ),
        "{after:?}"
    );
    assert_eq!(size_events(after), vec![changed("fill", None)]);
    assert_eq!(
        sizes(&control)
            .into_iter()
            .map(|entry| entry.source_id)
            .collect::<Vec<_>>(),
        vec![SourceId::new("spare"), SourceId::new("webcam")]
    );
}

/// A media or image source with no file yet shows a transparent pixel, which is no
/// size: it reports none, so the Inspector's Scale is empty rather than 1 px's
/// percentage.
#[test]
fn a_source_with_no_file_reports_no_size() {
    let engine = Engine::new();
    let control = connected(&engine);
    let empty = |id: &str, kind: &str| Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin { kind: kind.into() },
        settings: Settings::default(),
        duplicated_from: None,
    };
    batch(
        &control,
        edits(vec![
            create("a"),
            empty("clip", "media"),
            empty("picture", "image"),
            color("fill", 4, 2),
            add("a", "i1", "clip"),
            add("a", "i2", "picture"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the sources were built in time");
    engine.replan();
    let mut reported: Vec<_> = sizes(&control)
        .into_iter()
        .map(|entry| (entry.source_id, entry.size, entry.error))
        .collect();
    reported.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    assert_eq!(
        reported,
        vec![
            (SourceId::new("clip"), None, None),
            (SourceId::new("fill"), size(4, 2), None),
            (SourceId::new("picture"), None, None),
        ]
    );
}

/// A 3D model's size is its bounds at 512 px for the larger of width and height, and it
/// reports its depth in the same pixels; a flat source has none.
#[test]
fn a_model_reports_its_depth_beside_its_size() {
    let engine = Engine::new();
    let control = connected(&engine);
    let mut events = control.events();
    let cube = Edit::SourceCreate {
        source_id: SourceId::new("cube"),
        name: "cube".into(),
        kind: SourceKind::Builtin {
            kind: "model".into(),
        },
        settings: Settings([("shape".to_owned(), json!("cube"))].into_iter().collect()),
        duplicated_from: None,
    };
    batch(&control, edits(vec![cube, color("fill", 4, 2)])).expect("created");
    assert!(engine.settle_sources(), "the sources were built in time");
    let mut reported = sizes(&control);
    reported.sort_by(|a, b| a.source_id.as_str().cmp(b.source_id.as_str()));
    assert_eq!(
        reported,
        vec![
            SourceSize {
                source_id: SourceId::new("cube"),
                size: size(512, 512),
                depth: Some(512),
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
            SourceSize {
                source_id: SourceId::new("fill"),
                size: size(4, 2),
                depth: None,
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
        ]
    );
    assert!(
        size_events(drain(&mut events)).contains(&Event::SourceSizeChanged {
            source_id: SourceId::new("cube"),
            size: size(512, 512),
            depth: Some(512),
            duration_ms: None,
            objects: Vec::new(),
            textures: Vec::new(),
            error: None,
            warning: None,
        }),
        "the model's first size carries its depth"
    );
}

/// Protocol 0.198: a model's objects are listed as fractions of its own box, which the
/// size and depth beside them scale, so the canvas can place each one.
#[test]
fn a_models_objects_are_fractions_of_its_box() {
    use jstream_media::model::{Bounds, Object};
    let whole = Bounds {
        min: [-2.0, 0.0, -1.0],
        max: [2.0, 4.0, 1.0],
    };
    let objects: std::sync::Arc<[Object]> = vec![
        Object {
            name: "hull".into(),
            bounds: Bounds {
                min: [-2.0, 1.0, -1.0],
                max: [0.0, 4.0, 1.0],
            },
        },
        Object {
            name: "flat".into(),
            bounds: Bounds {
                min: [2.0, 2.0, 0.0],
                max: [2.0, 2.0, 0.0],
            },
        },
    ]
    .into();
    let listed =
        crate::engine::model_objects(&Some((whole, objects, std::sync::Arc::from(Vec::new()))));
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].name, "hull");
    assert_eq!(listed[0].min, [0.0, 0.25, 0.0]);
    assert_eq!(listed[0].max, [0.5, 1.0, 1.0]);
    assert_eq!(listed[1].min, [1.0, 0.5, 0.5]);
    assert!(crate::engine::model_objects(&None).is_empty());
}

/// A model source pointed at `path`, by its absolute path.
fn model(id: &str, path: &std::path::Path) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin {
            kind: "model".into(),
        },
        settings: Settings(
            [(
                "file".to_owned(),
                json!({"type": "asset", "root": "absolute", "path": path.to_string_lossy()}),
            )]
            .into_iter()
            .collect(),
        ),
        duplicated_from: None,
    }
}

/// A file that fails to load is never only a log line: `source.sizes` and
/// `source.size_changed` say why, naming the file (protocol 0.202), and a fix clears it.
#[test]
fn a_source_whose_file_fails_to_load_reports_why() {
    let dir = std::env::temp_dir().join(format!("jstream-core-failed-load-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("made");
    let fbx = dir.join("ship.glb");
    std::fs::write(&fbx, b"Kaydara FBX Binary  \0").expect("written");
    let missing = dir.join("gone.glb");
    let engine = Engine::new();
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        edits(vec![model("ship", &fbx), model("gone", &missing)]),
    )
    .expect("created: the engine checks the file when it starts the source");
    assert!(engine.settle_sources(), "the sources were built in time");

    let reported = sizes(&control);
    let error = |id: &str| {
        reported
            .iter()
            .find(|s| s.source_id.as_str() == id)
            .and_then(|s| s.error.clone())
            .unwrap_or_default()
    };
    let ship = error("ship");
    assert!(ship.contains("ship.glb"), "names the file: {ship}");
    assert!(ship.contains("it is an FBX file, not glTF"), "{ship}");
    assert!(ship.contains("glTF 2.0"), "says what it reads: {ship}");
    let gone = error("gone");
    assert!(gone.contains("gone.glb"), "{gone}");
    assert!(gone.contains("no file is there"), "{gone}");

    let announced = size_events(drain(&mut events));
    for id in ["ship", "gone"] {
        assert!(
            announced.iter().any(|event| matches!(
                event,
                Event::SourceSizeChanged { source_id, error: Some(_), .. } if source_id.as_str() == id
            )),
            "{id}'s failure is announced: {announced:?}"
        );
    }

    // Pointing it at a shape starts it again, and the error goes.
    batch(
        &control,
        edits(vec![Edit::SourceSetSettings {
            source_id: SourceId::new("ship"),
            patch: Settings([("shape".to_owned(), json!("cube"))].into_iter().collect()),
        }]),
    )
    .expect("set");
    // At once, before the new build is back: the old file's error is gone, so a caller
    // waiting on the fix doesn't read it as the fix failing (#1877 review B2).
    let pending = sizes(&control);
    let ship = pending
        .iter()
        .find(|s| s.source_id.as_str() == "ship")
        .expect("listed");
    assert_eq!(ship.error, None, "cleared as the rebuild is queued");
    assert!(engine.settle_sources(), "rebuilt in time");
    let after = sizes(&control);
    let ship = after
        .iter()
        .find(|s| s.source_id.as_str() == "ship")
        .expect("listed");
    assert_eq!(ship.error, None);
    assert!(ship.size.is_some());
    assert!(
        size_events(drain(&mut events)).iter().any(|event| matches!(
            event,
            Event::SourceSizeChanged { source_id, error: None, size: Some(_), .. }
                if source_id.as_str() == "ship"
        )),
        "the recovery is announced"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// One triangle as a `.glb`: the JSON chunk and the binary chunk holding its positions.
fn triangle_glb() -> Vec<u8> {
    let positions: Vec<u8> = [0.0f32, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let mut json = serde_json::to_vec(&json!({
        "asset": { "version": "2.0" },
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
        "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                        "min": [0.0, 0.0, 0.0], "max": [2.0, 1.0, 0.0] }],
        "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
        "buffers": [{ "byteLength": 36 }],
    }))
    .expect("json");
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + positions.len();
    let mut glb = Vec::new();
    glb.extend(b"glTF");
    glb.extend(2u32.to_le_bytes());
    glb.extend(u32::try_from(total).expect("small").to_le_bytes());
    glb.extend(u32::try_from(json.len()).expect("small").to_le_bytes());
    glb.extend(b"JSON");
    glb.extend(&json);
    glb.extend(u32::try_from(positions.len()).expect("small").to_le_bytes());
    glb.extend(b"BIN\0");
    glb.extend(&positions);
    glb
}

/// A `.glb` named by its absolute path loads as one named under the collection's
/// folder does: the same model, the same size, no error.
#[test]
fn a_model_by_absolute_path_loads_as_a_collection_one_does() {
    let dir = std::env::temp_dir().join(format!("jstream-core-abs-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("made");
    std::fs::write(dir.join("tri.glb"), triangle_glb()).expect("written");
    let engine = Engine::new()
        .with_collection_file(dir.join("scenes.json"))
        .expect("collection file");
    let control = connected(&engine);
    let relative = Edit::SourceCreate {
        source_id: SourceId::new("rel"),
        name: "rel".into(),
        kind: SourceKind::Builtin {
            kind: "model".into(),
        },
        settings: Settings(
            [(
                "file".to_owned(),
                json!({"type": "asset", "root": "collection", "path": "tri.glb"}),
            )]
            .into_iter()
            .collect(),
        ),
        duplicated_from: None,
    };
    batch(
        &control,
        edits(vec![model("abs", &dir.join("tri.glb")), relative]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "built in time");
    let reported = sizes(&control);
    let of = |id: &str| {
        reported
            .iter()
            .find(|s| s.source_id.as_str() == id)
            .cloned()
            .expect("listed")
    };
    let (abs, rel) = (of("abs"), of("rel"));
    assert_eq!(abs.error, None, "{abs:?}");
    assert_eq!(abs.size, size(512, 256));
    assert_eq!((abs.size, abs.depth), (rel.size, rel.depth));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A source that started but stopped showing is never silent either: a page that
/// didn't load says why in `source.sizes` and `source.size_changed`, with no plan
/// needed to notice (the stats tick looks), and a later load that works clears it.
#[test]
fn a_page_that_does_not_load_reports_why_until_it_loads() {
    use jstream_browser::fake::FakeBrowser;

    let browser = FakeBrowser::new();
    let engine = Engine::new().with_browser(browser.clone());
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            create("a"),
            Edit::SourceCreate {
                source_id: SourceId::new("page"),
                name: "page".into(),
                kind: SourceKind::Builtin {
                    kind: "browser".into(),
                },
                settings: Settings(
                    [("url".to_owned(), json!("https://no-such-host.invalid/"))]
                        .into_iter()
                        .collect(),
                ),
                duplicated_from: None,
            },
            add("a", "i1", "page"),
        ]),
    )
    .expect("created");
    assert!(engine.settle_sources(), "the page was built in time");
    let page = browser.pages().first().cloned().expect("the page opened");
    let error = |control: &dyn Control| {
        sizes(control)
            .into_iter()
            .find(|s| s.source_id.as_str() == "page")
            .and_then(|s| s.error)
    };
    assert_eq!(error(&control), None, "nothing failed yet");
    let mut events = control.events();

    let why = jstream_browser::load_outcome(-105, 0);
    let jstream_browser::LoadOutcome::Failed(why) = why else {
        panic!("a failure: {why:?}");
    };
    page.set_load_failure(Some(&why));
    engine.emit_stats_tick();
    assert_eq!(error(&control).as_deref(), Some(why.as_str()));
    assert!(
        size_events(drain(&mut events)).iter().any(|event| matches!(
            event,
            Event::SourceSizeChanged { source_id, error: Some(e), .. }
                if source_id.as_str() == "page" && e.contains("host name wasn't found")
        )),
        "the failure is announced"
    );

    page.set_load_failure(None);
    engine.emit_stats_tick();
    assert_eq!(error(&control), None, "a load that works clears it");
    assert!(
        size_events(drain(&mut events)).iter().any(|event| matches!(
            event,
            Event::SourceSizeChanged { source_id, error: None, .. } if source_id.as_str() == "page"
        )),
        "the recovery is announced"
    );
}

/// Protocol 0.222: a model lists its named materials that have a
/// base-colour texture, with the texture's size, and leaves out the rest; since 0.224
/// their emissive and normal maps too, after the base colour's.
#[test]
fn a_model_lists_its_named_materials_textures() {
    use jstream_media::model::{
        Lighting, Material, Model, ModelTexture, ModelVertex, Primitive, TextureColor, TextureRef,
    };
    let triangle = |material| Primitive {
        vertices: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
            .into_iter()
            .map(|p| ModelVertex::new(p, [0.0, 0.0, 1.0], [0.0, 0.0]))
            .collect(),
        indices: vec![0, 1, 2],
        material,
        names: Vec::new(),
        morph: None,
    };
    let material = |name: &str, texture: Option<usize>| Material {
        name: name.into(),
        base_color_texture: texture.map(TextureRef::new),
        ..Material::default()
    };
    let glowing = Material {
        normal_texture: Some(TextureRef::new(1)),
        emissive_texture: Some(TextureRef::new(1)),
        ..material("screen", Some(0))
    };
    let texture =
        ModelTexture::new(4, 2, vec![255; 4 * 2 * 4], TextureColor::Srgb).expect("texture");
    let maps =
        ModelTexture::new(2, 2, vec![128; 2 * 2 * 4], TextureColor::Linear).expect("texture");
    let model = Model::new(
        (0..3).map(triangle).collect(),
        vec![material("plain", None), glowing, material("", Some(0))],
        vec![texture, maps],
    )
    .expect("model");
    let shown = jstream_sources::ShownModel {
        model: std::sync::Arc::new(model),
        lighting: Lighting::Studio,
        casts_shadows: true,
        receives_shadows: true,
        reflections: true,
        pose: None,
        textures: Vec::new(),
        reflection: None,
    };
    let known = crate::snapshot::model_objects(&shown);
    let listed = crate::engine::model_textures(&known);
    let listing = |map, width, height| jstream_protocol::MaterialTexture {
        material: "screen".into(),
        map,
        size: jstream_protocol::PixelSize { width, height },
    };
    assert_eq!(
        listed,
        [
            listing(jstream_protocol::TextureMap::BaseColor, 4, 2),
            listing(jstream_protocol::TextureMap::Emissive, 2, 2),
            listing(jstream_protocol::TextureMap::Normal, 2, 2),
        ]
    );
    assert!(
        crate::engine::model_objects(&known).is_empty(),
        "no named objects"
    );
}
