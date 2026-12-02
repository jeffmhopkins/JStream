//! A nested 3D scene with a size of its own (ADR-0316): its camera sees the box of that
//! size centred on the canvas, its ground and its model's own layer drawn with its
//! pixels. Each test draws the program with `video.snapshot`; a missing software adapter
//! skips it, and fails it when `CI` is set.

use super::{batch, connected, edits, query};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{Canvas, Edit, Query, QueryResult, SceneCamera};
use serde_json::{Value, json};

/// The program's pixel at `(x, y)` on the 1920x1080 canvas, or `None` without an
/// adapter.
fn pixel(control: &dyn Control, x: u32, y: u32) -> Option<[u8; 4]> {
    let result = match query(control, Query::VideoSnapshot) {
        Ok(result) => result,
        Err(error) if error.protocol().is_some_and(crate::snapshot::is_no_adapter) => {
            if std::env::var_os("CI").is_some() {
                panic!("CI has no wgpu adapter: {error}");
            }
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!("jstream-core: skipping nested 3D GPU test, no adapter: {error}\n"),
            );
            return None;
        }
        Err(error) => panic!("video.snapshot failed: {error}"),
    };
    let QueryResult::VideoSnapshot { png, .. } = result else {
        panic!("not a snapshot: {result:?}");
    };
    let bytes = crate::snapshot::decode_base64(&png).expect("png is base64");
    let (width, height, rgba) = crate::snapshot::decode_png(&bytes).expect("png decodes");
    let (x, y) = (x * width / 1920, y * height / 1080);
    let i = (y as usize * width as usize + x as usize) * 4;
    Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
}

fn edit(value: Value) -> Edit {
    serde_json::from_value(value).expect("an edit")
}

fn geometry(cx: f32, cy: f32, w: f32, h: f32, d: f32) -> Value {
    json!({"center": [cx, cy], "size": [w, h], "depth": d, "fit_mode": "stretch"})
}

/// The program showing scene `monitor` at its middle, 480 × 540 over the canvas's
/// 960 × 540 middle, with `options` set on it. `monitor` is 3D through the framing
/// camera, with a grass ground below the horizon, a red card over the canvas's left
/// quarter and a magenta cube, 200 px each way, its own layer's, high on the left at
/// (720, 300).
fn shown(options: Value) -> (Engine, crate::InProcessControl) {
    let engine = Engine::new();
    let control = connected(&engine);
    let camera = serde_json::to_value(SceneCamera::framing(Canvas::DEFAULT)).expect("a camera");
    let mut list = vec![
        edit(json!({"type": "scene.create", "scene_id": "program", "name": "Program"})),
        edit(json!({"type": "scene.create", "scene_id": "monitor", "name": "Monitor"})),
        edit(json!({"type": "scene.set_camera", "scene_id": "monitor", "camera": camera})),
        edit(
            json!({"type": "source.create", "source_id": "sky", "name": "Sky",
                    "kind": {"type": "builtin", "kind": "light"},
                    "settings": {"type": "environment", "ground_surface": "grass"}}),
        ),
        edit(
            json!({"type": "item.add", "scene_id": "monitor", "item_id": "sky",
                    "source_id": "sky"}),
        ),
        edit(
            json!({"type": "source.create", "source_id": "red", "name": "Red",
                    "kind": {"type": "builtin", "kind": "color"},
                    "settings": {"color": "#ff0000ff", "width": 480, "height": 1080}}),
        ),
        edit(
            json!({"type": "item.add", "scene_id": "monitor", "item_id": "red",
                    "source_id": "red", "geometry": geometry(240.0, 540.0, 480.0, 1080.0, 0.0)}),
        ),
        edit(
            json!({"type": "source.create", "source_id": "cube", "name": "Cube",
                    "kind": {"type": "builtin", "kind": "model"},
                    "settings": {"shape": "cube", "color": "#ff00ff", "lighting": "unlit"}}),
        ),
        edit(
            json!({"type": "item.add", "scene_id": "monitor", "item_id": "cube",
                    "source_id": "cube", "geometry": geometry(720.0, 300.0, 200.0, 200.0, 200.0)}),
        ),
        edit(
            json!({"type": "source.create", "source_id": "mon", "name": "Monitor",
                    "kind": {"type": "scene", "scene_id": "monitor"}}),
        ),
        edit(
            json!({"type": "item.add", "scene_id": "program", "item_id": "mon",
                    "source_id": "mon", "geometry": geometry(960.0, 540.0, 480.0, 540.0, 0.0)}),
        ),
    ];
    if let Value::Object(mut options) = options {
        options.insert("type".into(), json!("scene.set_options"));
        options.insert("scene_id".into(), json!("monitor"));
        list.push(edit(Value::Object(options)));
    }
    batch(&control, edits(list)).expect("built");
    assert!(engine.settle_sources(), "the sources were built in time");
    (engine, control)
}

fn is_magenta(p: [u8; 4]) -> bool {
    p[0] > p[1].saturating_add(60) && p[2] > p[1].saturating_add(60)
}

fn is_grass(p: [u8; 4]) -> bool {
    p[1] > p[0] && p[1] > p[2]
}

/// Sized 960 × 1080, the monitor shows the canvas's middle half: the cube, drawn in its
/// own layer of the scene's pixels, where that box has it, the ground below the
/// horizon, and none of the red card outside the box. Without a size, the same scene
/// shows its whole canvas, the red card down its left edge and the cube further right.
#[test]
fn a_nested_3d_scene_shows_its_box_with_its_ground_and_models() {
    let (_engine, control) = shown(json!({"size": {"width": 960, "height": 1080}}));
    // The box's x 240 of 960, y 300 of 1080, in the monitor at 720..1200, 270..810.
    let Some(cube) = pixel(&control, 840, 437) else {
        return;
    };
    assert!(is_magenta(cube), "the cube where the box has it: {cube:?}");
    let left = pixel(&control, 726, 400).expect("drawn");
    assert!(left[0] < 60, "no red card inside the box: {left:?}");
    let ground = pixel(&control, 960, 790).expect("drawn");
    assert!(is_grass(ground), "the ground below the horizon: {ground:?}");
    drop(control);

    let (_engine, control) = shown(json!(null));
    let left = pixel(&control, 726, 400).expect("drawn");
    assert!(
        left[0] > 200 && left[1] < 40,
        "the red card down the left: {left:?}"
    );
    let cube = pixel(&control, 840, 437).expect("drawn");
    assert!(!is_magenta(cube), "the cube is further right: {cube:?}");
    let cube = pixel(&control, 900, 420).expect("drawn");
    assert!(
        is_magenta(cube),
        "the cube where the canvas has it: {cube:?}"
    );
    let ground = pixel(&control, 960, 790).expect("drawn");
    assert!(is_grass(ground), "the ground below the horizon: {ground:?}");
}
