//! The `model` kind: settings, live looks, the stand-in frame and reading a file through
//! the asset roots.

use std::path::PathBuf;

use jstream_media::model::Lighting;
use jstream_protocol::{AssetRoot, Reference, Settings};
use serde_json::{Value, json};

use super::{ModelKind, NATURAL_SIDE};
use crate::{AssetRoots, Context, Source, SourceError, SourceKind};

fn settings(overrides: Value) -> Settings {
    let mut settings: Settings = ModelKind::new()
        .descriptor()
        .params
        .iter()
        .map(|p| (p.id.clone(), p.default.clone()))
        .collect();
    if let Value::Object(map) = overrides {
        for (k, v) in map {
            settings.insert(k, v);
        }
    }
    settings
}

fn create(overrides: Value, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
    ModelKind::new().create(&settings(overrides), ctx)
}

#[test]
fn a_shape_is_a_model_with_a_square_stand_in() {
    let mut source = create(json!({ "shape": "sphere" }), &Context::default()).expect("a sphere");
    let shown = source.model().expect("a model");
    assert_eq!(shown.lighting, Lighting::Studio);
    assert_eq!(shown.model.materials()[0].roughness, 0.5);
    let frame = source
        .frame(jstream_media::MediaTime::zero(
            jstream_media::Timebase::MILLIS,
        ))
        .expect("a frame");
    assert_eq!(
        (frame.info().size.width(), frame.info().size.height()),
        (NATURAL_SIDE, NATURAL_SIDE)
    );
}

#[test]
fn no_file_is_no_model() {
    let source = create(json!({}), &Context::default()).expect("no file yet");
    assert!(source.model().is_none());
}

#[test]
fn the_look_is_live_and_the_shape_is_not() {
    let mut source = create(json!({ "shape": "cube" }), &Context::default()).expect("a cube");
    let before = source.model().expect("a model");
    source
        .update(&settings(json!({
            "shape": "cube",
            "color": "#ff0000",
            "metallic": 1.0,
            "roughness": 0.25,
            "lighting": "unlit",
            "double_sided": true,
        })))
        .expect("live");
    let after = source.model().expect("a model");
    assert_ne!(before.model.version(), after.model.version());
    let m = &after.model.materials()[0];
    assert_eq!(m.base_color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!((m.metallic, m.roughness, m.double_sided), (1.0, 0.25, true));
    assert_eq!(after.lighting, Lighting::Unlit);
    // The same settings again are the same model: nothing to upload.
    source
        .update(&settings(json!({
            "shape": "cube",
            "color": "#ff0000",
            "metallic": 1.0,
            "roughness": 0.25,
            "lighting": "unlit",
            "double_sided": true,
        })))
        .expect("live");
    assert_eq!(
        source.model().expect("a model").model.version(),
        after.model.version()
    );
    let err = source
        .update(&settings(json!({ "shape": "sphere" })))
        .expect_err("not live");
    assert!(matches!(err, SourceError::NotLive { param } if param == "shape"));
}

#[test]
fn bad_settings_are_refused() {
    for bad in [
        json!({ "shape": "teapot" }),
        json!({ "shape": "cube", "roughness": 2.0 }),
        json!({ "shape": "cube", "lighting": "noir" }),
        json!({ "shape": "cube", "color": "red" }),
        json!({ "shape": "cube", "transparency": "glass" }),
    ] {
        assert!(
            matches!(
                create(bad.clone(), &Context::default()),
                Err(SourceError::Setting { .. })
            ),
            "{bad}"
        );
    }
}

/// A shape's `transparency` is its material's alpha mode, live: opaque (as shapes were
/// drawn, and what settings saved before it read as), blend or a cutout at half alpha.
#[test]
fn a_shapes_transparency_is_its_alpha_mode() {
    use jstream_media::model::AlphaMode;
    let mode =
        |source: &dyn Source| source.model().expect("a model").model.materials()[0].alpha_mode;
    let mut source = create(json!({ "shape": "plane" }), &Context::default()).expect("a plane");
    assert_eq!(mode(source.as_ref()), AlphaMode::Opaque);
    for (value, want) in [
        ("blend", AlphaMode::Blend),
        ("cutout", AlphaMode::Mask { cutoff: 0.5 }),
        ("opaque", AlphaMode::Opaque),
    ] {
        source
            .update(&settings(
                json!({ "shape": "plane", "transparency": value }),
            ))
            .expect("live");
        assert_eq!(mode(source.as_ref()), want, "{value}");
    }
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The texture slots and `reflection` name what the
/// model shows and reflects, live, each slot with what it is on, in slot order, an
/// empty slot left out; a texture or reflection that isn't a source reference is
/// refused.
#[test]
fn texture_and_reflection_name_sources_live() {
    let source_ref = |id: &str| {
        Reference::Source {
            source_id: id.into(),
        }
        .to_value()
    };
    let mut source = create(json!({ "shape": "cube" }), &Context::default()).expect("a cube");
    let shown = source.model().expect("a model");
    assert!(shown.textures.is_empty());
    assert_eq!(shown.reflection, None);
    let named = settings(json!({
        "shape": "cube",
        "texture": source_ref("cam"),
        "texture_material": "screen",
        "texture_3": source_ref("page"),
        "texture_material_3": "",
        "texture_material_2": "left",
        "texture_region_3": "0.5, 0 0.5 0.25",
        "texture_map_3": "emissive",
        "reflection": source_ref("sky"),
    }));
    source.update(&named).expect("the maps are live");
    let shown = source.model().expect("a model");
    let textures: Vec<String> = shown
        .textures
        .iter()
        .map(|t| {
            format!(
                "{} {:?} {:?} {}",
                t.source.as_str(),
                t.on,
                t.region,
                t.map.as_str()
            )
        })
        .collect();
    assert_eq!(
        textures,
        [
            r#"cam Some("screen") None base_color"#,
            "page None Some([0.5, 0.0, 0.5, 0.25]) emissive"
        ]
    );
    assert_eq!(shown.reflection.as_ref().map(|id| id.as_str()), Some("sky"));
    for (id, value) in [
        ("texture", json!("cam")),
        ("texture_16", json!("cam")),
        ("texture_material_2", json!(2)),
        ("texture_region", json!("0 0 1")),
        ("texture_region_4", json!("0.5 0 0.6 1")),
        ("texture_region_5", json!("0 0 0 1")),
        ("texture_map", json!("glow")),
        ("texture_map_7", json!(1)),
        ("reflection", json!(3)),
    ] {
        let err = create(json!({ "shape": "cube", id: value }), &Context::default())
            .err()
            .expect("refused");
        assert!(
            matches!(&err, SourceError::Setting { param, .. } if param == id),
            "{err:?}"
        );
    }
}

/// The kind offers sixteen texture slots, each a live source, what it is on,
/// its region and the map it takes the place of, all in the group
/// `Textures`, the first two as before.
#[test]
fn the_kind_offers_sixteen_texture_slots() {
    let kind = super::ModelKind::new();
    let params = &kind.descriptor().params;
    let ids: Vec<&str> = params.iter().map(|p| p.id.as_str()).collect();
    let first = ids
        .iter()
        .position(|id| *id == "texture")
        .expect("a texture");
    assert_eq!(ids[first + 1], "texture_material");
    assert_eq!(ids[first + 2], "texture_region");
    assert_eq!(ids[first + 3], "texture_map");
    assert_eq!(ids[first + 4], "texture_2");
    assert_eq!(ids[first + 63], "texture_map_16");
    assert_eq!(ids[first + 64], "reflection");
    assert!(
        params[first..first + 64]
            .iter()
            .all(|p| p.live && p.group.as_deref() == Some("Textures"))
    );
}

fn folder(name: &str) -> Temp {
    let dir = std::env::temp_dir().join(format!("jstream-model-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("set")).expect("a temp folder");
    Temp(dir)
}

/// A `.gltf` of one triangle whose buffer is a file beside it.
fn write_triangle(dir: &std::path::Path, buffer_uri: &str) {
    let mut bin: Vec<u8> = [0.0f32, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    bin.extend([0u8; 0]);
    let doc = json!({
        "asset": { "version": "2.0" },
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
        "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" }],
        "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
        "buffers": [{ "uri": buffer_uri, "byteLength": 36 }],
    });
    std::fs::write(
        dir.join("set/tri.gltf"),
        serde_json::to_vec(&doc).expect("json"),
    )
    .expect("written");
    std::fs::write(dir.join("set/tri.bin"), bin).expect("written");
}

fn file(path: &str) -> Value {
    Reference::Asset {
        root: AssetRoot::Collection,
        path: path.into(),
    }
    .to_value()
}

#[test]
fn a_gltf_reads_its_buffer_beside_it_under_the_same_root() {
    let temp = folder("beside");
    write_triangle(&temp.0, "tri.bin");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let mut source = create(json!({ "file": file("set/tri.gltf") }), &ctx).expect("loads");
    let shown = source.model().expect("a model");
    assert_eq!(shown.model.triangles(), 1);
    // Twice as wide as it is tall: 512 by 256.
    let frame = source
        .frame(jstream_media::MediaTime::zero(
            jstream_media::Timebase::MILLIS,
        ))
        .expect("a frame");
    assert_eq!(
        (frame.info().size.width(), frame.info().size.height()),
        (NATURAL_SIDE, NATURAL_SIDE / 2)
    );
}

/// A file's materials keep their own metalness and roughness until Override file
/// surface is on, which puts the settings' on every material, live.
#[test]
fn override_surface_puts_metallic_and_roughness_on_a_files_materials() {
    let temp = folder("surface");
    write_triangle(&temp.0, "tri.bin");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let shiny = |on: bool| {
        json!({
            "file": file("set/tri.gltf"),
            "metallic": 0.3,
            "roughness": 0.1,
            "override_surface": on,
        })
    };
    let mut source = create(shiny(false), &ctx).expect("loads");
    let own = source.model().expect("a model").model.materials()[0].clone();
    // glTF's default material: metalness and roughness of 1.
    assert_eq!((own.metallic, own.roughness), (1.0, 1.0));
    source.update(&settings(shiny(true))).expect("live");
    let shown = source.model().expect("a model");
    for m in shown.model.materials() {
        assert_eq!((m.metallic, m.roughness), (0.3, 0.1));
        assert!(m.metallic_roughness_texture.is_none());
    }
    source.update(&settings(shiny(false))).expect("live");
    let back = source.model().expect("a model").model.materials()[0].clone();
    assert_eq!((back.metallic, back.roughness), (1.0, 1.0), "its own again");
    let err = source
        .update(&settings(
            json!({ "file": file("set/tri.gltf"), "override_surface": 1 }),
        ))
        .expect_err("not a bool");
    assert!(matches!(err, SourceError::Setting { param, .. } if param == "override_surface"));
}

#[test]
fn a_gltf_cant_reach_outside_its_root() {
    let temp = folder("escape");
    write_triangle(&temp.0, "../../outside.bin");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let Err(err) = create(json!({ "file": file("set/tri.gltf") }), &ctx) else {
        panic!("refused")
    };
    assert!(
        matches!(
            &err,
            SourceError::Model { reason, .. } if reason.contains("`..`")
        ),
        "{err:?}"
    );
}

#[test]
fn a_file_that_isnt_a_model_names_itself() {
    let temp = folder("garbage");
    std::fs::write(temp.0.join("set/bad.glb"), b"not a model").expect("written");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let Err(err) = create(json!({ "file": file("set/bad.glb") }), &ctx) else {
        panic!("refused")
    };
    assert!(
        matches!(&err, SourceError::Model { path, .. } if path == "set/bad.glb"),
        "{err:?}"
    );
}

/// A `.gltf` of one triangle on a node that a clip `slide` moves 4 along x over 2 s.
fn write_sliding(dir: &std::path::Path) {
    let bin: Vec<u8> = [
        0.0f32, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0, 0.0, // positions
        0.0, 2.0, // times
        0.0, 0.0, 0.0, 4.0, 0.0, 0.0, // translations
    ]
    .iter()
    .flat_map(|v| v.to_le_bytes())
    .collect();
    let doc = json!({
        "asset": { "version": "2.0" },
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5126, "count": 2, "type": "SCALAR" },
            { "bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3" }
        ],
        "bufferViews": [
            { "buffer": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 8 },
            { "buffer": 0, "byteOffset": 44, "byteLength": 24 }
        ],
        "buffers": [{ "uri": "slide.bin", "byteLength": 68 }],
        "animations": [{
            "name": "slide",
            "samplers": [{ "input": 1, "output": 2 }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }]
        }]
    });
    std::fs::write(
        dir.join("set/slide.gltf"),
        serde_json::to_vec(&doc).expect("json"),
    )
    .expect("written");
    std::fs::write(dir.join("set/slide.bin"), bin).expect("written");
}

/// A clip picked by its number plays as one picked by its name, a number past the
/// file's last stands it at rest, and at speed 0 the position holds the clip where it
/// says: what a value binding from a channel drives.
#[test]
fn a_clip_is_picked_by_its_number_and_held_where_its_position_says() {
    use jstream_media::{MediaTime, Timebase};
    let temp = folder("numbered");
    write_sliding(&temp.0);
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let ms = |t: i64| MediaTime::new(t, Timebase::MILLIS);
    let pose = |source: &mut Box<dyn Source>, t: i64| {
        source.frame(ms(t)).expect("a frame");
        source.model().expect("a model").pose.map(|p| p[0][12])
    };
    let play = |more: Value| {
        let mut base = json!({ "file": file("set/slide.gltf") });
        for (k, v) in more.as_object().expect("an object") {
            base[k] = v.clone();
        }
        settings(base)
    };
    let mut source = create(json!({ "file": file("set/slide.gltf") }), &ctx).expect("loads");
    source
        .update(&play(json!({ "animation_clip": 1 })))
        .expect("live");
    let slid = pose(&mut source, 1000).expect("posed");
    assert!((slid - 2.0).abs() < 1e-5, "{slid}");
    // Held at three quarters of its 2 s, whatever the clock says.
    source
        .update(&play(json!({
            "animation_clip": 1,
            "animation_speed": 0.0,
            "animation_position": 0.75,
        })))
        .expect("live");
    for t in [0, 1000, 7000] {
        let held = pose(&mut source, t).expect("posed");
        assert!((held - 3.0).abs() < 1e-5, "{held} at {t}");
    }
    assert_eq!(source.next_change(ms(7000)), None, "nothing moves");
    // Past the last clip: at rest.
    source
        .update(&play(json!({ "animation_clip": 2 })))
        .expect("live");
    let rest = pose(&mut source, 1000).expect("a rig at rest");
    assert!(rest.abs() < 1e-5, "{rest}");
    for bad in [
        json!({ "animation_clip": -1 }),
        json!({ "animation_clip": 0.5 }),
        json!({ "animation_position": 1.5 }),
    ] {
        assert!(source.update(&play(bad.clone())).is_err(), "{bad}");
    }
}

#[test]
fn an_animation_plays_on_the_media_clock_loops_or_holds_and_a_wrong_name_is_refused() {
    use jstream_media::{MediaTime, Timebase};
    let temp = folder("slide");
    write_sliding(&temp.0);
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let ms = |t: i64| MediaTime::new(t, Timebase::MILLIS);
    // Where the clip has slid the node at `t` ms: its slot's translation along x.
    let slid = |source: &mut Box<dyn Source>, t: i64| {
        source.frame(ms(t)).expect("a frame");
        source.model().expect("a model").pose.expect("posed")[0][12]
    };
    let mut source = create(
        json!({ "file": file("set/slide.gltf"), "animation": "slide" }),
        &ctx,
    )
    .expect("loads");
    assert!((slid(&mut source, 1000) - 2.0).abs() < 1e-5);
    // Looped: 3 s is 1 s into the second pass.
    assert!((slid(&mut source, 3000) - 2.0).abs() < 1e-5);
    assert!(source.next_change(ms(3000)).is_some());
    // Twice as fast, held at its end.
    source
        .update(&settings(json!({
            "file": file("set/slide.gltf"),
            "animation": "slide",
            "animation_speed": 2.0,
            "animation_loop": false,
        })))
        .expect("live");
    assert!((slid(&mut source, 500) - 2.0).abs() < 1e-5);
    assert!((slid(&mut source, 5000) - 4.0).abs() < 1e-5);
    assert_eq!(source.next_change(ms(5000)), None);
    // Held, the same pose again is the one shown, not a copy of it.
    let held = source.model().expect("a model").pose.expect("posed");
    source.frame(ms(6000)).expect("a frame");
    let again = source.model().expect("a model").pose.expect("posed");
    assert!(std::sync::Arc::ptr_eq(&held, &again));
    // No animation stands it at rest.
    let mut still = create(json!({ "file": file("set/slide.gltf") }), &ctx).expect("loads");
    still.frame(ms(1000)).expect("a frame");
    let rest = still.model().expect("a model").pose.expect("at rest");
    assert_eq!(rest[0][12], 0.0);
    // The source's own descriptor names the file's animations.
    let mut described = ModelKind::new().descriptor().clone();
    still.describe(&mut described);
    let animation = described.param("animation").expect("the setting");
    assert!(
        animation
            .description
            .as_deref()
            .is_some_and(|d| d.ends_with("This file's animations: slide.")),
        "{animation:?}"
    );
    // A name the file lacks is refused with the names it has.
    let err = create(
        json!({ "file": file("set/slide.gltf"), "animation": "walk" }),
        &ctx,
    )
    .err()
    .expect("refused");
    assert!(err.to_string().contains("it has slide"), "{err}");
}

/// `source.restart` plays a clip again from its start, so one that doesn't loop and was
/// held at its end plays once more; `source.seek` plays it on from a point (#2169).
#[test]
fn a_restart_plays_the_clip_again_and_a_seek_plays_it_on_from_a_point() {
    use jstream_media::{MediaTime, Timebase};
    let temp = folder("replay");
    write_sliding(&temp.0);
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let ms = |t: i64| MediaTime::new(t, Timebase::MILLIS);
    let slid = |source: &mut Box<dyn Source>, t: i64| {
        source.frame(ms(t)).expect("a frame");
        source.model().expect("a model").pose.expect("posed")[0][12]
    };
    let mut source = create(
        json!({ "file": file("set/slide.gltf"), "animation": "slide", "animation_loop": false }),
        &ctx,
    )
    .expect("loads");
    // Held at its end long after it played.
    assert!((slid(&mut source, 10_000) - 4.0).abs() < 1e-5);
    assert_eq!(source.next_change(ms(10_000)), None);
    // Restarted at 10 s: at its start, moving again, and half way 1 s later.
    source.restart(ms(10_000));
    assert!(slid(&mut source, 10_000).abs() < 1e-5);
    assert!(source.next_change(ms(10_000)).is_some());
    assert!((slid(&mut source, 11_000) - 2.0).abs() < 1e-5);
    assert!((slid(&mut source, 20_000) - 4.0).abs() < 1e-5);
    // Sought to 0.5 s in at 30 s: a quarter of the way, then on from there.
    source.seek(ms(30_000), ms(500));
    assert!((slid(&mut source, 30_000) - 1.0).abs() < 1e-5);
    assert!((slid(&mut source, 31_000) - 3.0).abs() < 1e-5);
}

/// `texture_size` is one of its four choices: anything else is refused, naming them.
#[test]
fn a_texture_size_must_be_one_of_its_choices() {
    let mut ok = settings(json!({}));
    for size in ["full", "2048", "1024", "512"] {
        ok.insert("texture_size", json!(size));
        assert!(super::texture_side(&ok).is_ok(), "{size}");
    }
    let mut before = ok.clone();
    before.0.remove("texture_size");
    assert_eq!(
        super::texture_side(&before).expect("saved before it existed"),
        jstream_media::model::MAX_TEXTURE_SIDE
    );
    ok.insert("texture_size", json!("256"));
    let err = super::texture_side(&ok).expect_err("refused");
    assert!(err.to_string().contains("`512`"), "{err}");
}

#[test]
fn a_gltf_whose_buffer_file_is_missing_says_which_and_where_it_must_be() {
    let temp = folder("missing");
    write_triangle(&temp.0, "gone.bin");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let Err(err) = create(json!({ "file": file("set/tri.gltf") }), &ctx) else {
        panic!("refused")
    };
    assert_eq!(
        err.to_string(),
        "asset `set/tri.gltf` is not a model JStream can draw: buffer 0 (`gone.bin`): asset \
         `set/gone.bin` could not be read: no file is there (it may have been moved, renamed \
         or deleted). A .gltf's .bin and image files must be beside it, at the paths it \
         names; or export a .glb, which holds them inside it."
    );
}

#[test]
fn a_model_in_another_format_names_the_file_and_the_format() {
    let temp = folder("fbx");
    std::fs::write(temp.0.join("set/ship.glb"), b"Kaydara FBX Binary  \0").expect("written");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let Err(err) = create(json!({ "file": file("set/ship.glb") }), &ctx) else {
        panic!("refused")
    };
    let text = err.to_string();
    assert!(
        text.starts_with(
            "asset `set/ship.glb` is not a model JStream can draw: it is an FBX file, not glTF."
        ),
        "{text}"
    );
}

#[test]
fn a_model_with_parts_it_doesnt_draw_warns() {
    let temp = folder("warns");
    write_triangle(&temp.0, "tri.bin");
    let path = temp.0.join("set/tri.gltf");
    let mut doc: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    doc["cameras"] = json!([{}]);
    std::fs::write(&path, serde_json::to_vec(&doc).expect("json")).expect("written");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let source = create(json!({ "file": file("set/tri.gltf") }), &ctx).expect("loads");
    assert_eq!(
        source.warning().as_deref(),
        Some("The file's cameras are not drawn: JStream doesn't read them.")
    );
    let shape = create(json!({ "shape": "cube" }), &Context::default()).expect("a cube");
    assert_eq!(shape.warning(), None);
}

/// `object_poses` moves a named object live, its offset in the pixels the
/// stand-in reports the model in.
#[test]
fn an_object_pose_moves_a_named_object_live_in_the_models_pixels() {
    let temp = folder("poses");
    write_triangle(&temp.0, "tri.bin");
    // Name the node, so the triangle is an object.
    let path = temp.0.join("set/tri.gltf");
    let mut doc: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    doc["nodes"][0]["name"] = json!("Tri");
    std::fs::write(&path, serde_json::to_vec(&doc).expect("json")).expect("written");
    let ctx = Context {
        assets: AssetRoots {
            collection: Some(temp.0.clone()),
            app: None,
        },
        ..Context::default()
    };
    let mut source = create(json!({ "file": file("set/tri.gltf") }), &ctx).expect("loads");
    let rest = source.model().expect("a model");
    assert_eq!(rest.model.objects()[0].name, "Tri");
    let xs = |shown: &crate::ShownModel| -> Vec<f32> {
        shown.model.primitives()[0]
            .vertices
            .iter()
            .map(|v| v.position[0])
            .collect()
    };
    // Two units wide is 512 px, so 256 px is one unit.
    let moved = settings(json!({
        "file": file("set/tri.gltf"),
        "object_poses": { "Tri": { "offset": [256.0, 0.0, 0.0] } },
    }));
    source.update(&moved).expect("live");
    let posed = source.model().expect("a model");
    for (a, b) in xs(&rest).iter().zip(xs(&posed)) {
        assert!((b - a - 1.0).abs() < 1e-5, "{a} -> {b}");
    }
    assert_eq!(posed.model.bounds(), rest.model.bounds());
    // An unknown name moves nothing.
    let other = settings(json!({
        "file": file("set/tri.gltf"),
        "object_poses": { "Nope": { "offset": [256.0, 0.0, 0.0] } },
    }));
    source.update(&other).expect("live");
    assert_eq!(xs(&source.model().expect("a model")), xs(&rest));
}
