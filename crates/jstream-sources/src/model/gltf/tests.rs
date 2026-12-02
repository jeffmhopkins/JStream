//! The loader against small files built here: a `.glb` and `.gltf` with data URIs, so
//! every case is in the test and none needs a fixture on disk.

use super::{Ignored, LoadError, Resources, load, load_within};
use jstream_media::model::{
    AlphaMode, Model, ModelLimits, ModelTexture, TextureColor, TextureEncoding, TextureUse,
};
use serde_json::{Value, json};

/// Files a test's `.gltf` names, and a decoder that turns any bytes into a 2x2 image of
/// their first byte.
#[derive(Default)]
struct Files(Vec<(String, Vec<u8>)>);

impl Resources for Files {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        self.0
            .iter()
            .find(|(name, _)| name == uri)
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| LoadError(format!("no file {uri}")))
    }

    fn decode(&self, bytes: &[u8], _: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        let v = bytes.first().copied().unwrap_or(0);
        Ok((2, 2, vec![v; 16]))
    }
}

fn f32s(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn u16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// One triangle facing +z (toward the viewer) in glTF's y-up axes, counter-clockwise
/// seen from the front: its JSON, with `extra` merged in at the top, and its buffer.
fn triangle(extra: Value, with_normals: bool) -> (Value, Vec<u8>) {
    let mut bin = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let normals_at = bin.len();
    if with_normals {
        bin.extend(f32s(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]));
    }
    let indices_at = bin.len();
    bin.extend(u16s(&[0, 1, 2]));
    bin.extend([0, 0]);
    let mut attributes = json!({ "POSITION": 0 });
    let mut accessors = vec![json!({
        "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
        "min": [0, 0, 0], "max": [1, 1, 0]
    })];
    let mut views = vec![json!({ "buffer": 0, "byteOffset": 0, "byteLength": 36 })];
    if with_normals {
        attributes["NORMAL"] = json!(accessors.len());
        accessors.push(json!({
            "bufferView": views.len(), "componentType": 5126, "count": 3, "type": "VEC3"
        }));
        views.push(json!({ "buffer": 0, "byteOffset": normals_at, "byteLength": 36 }));
    }
    let index_accessor = accessors.len();
    accessors.push(json!({
        "bufferView": views.len(), "componentType": 5123, "count": 3, "type": "SCALAR"
    }));
    views.push(json!({ "buffer": 0, "byteOffset": indices_at, "byteLength": 6 }));
    let mut doc = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{ "attributes": attributes, "indices": index_accessor }] }],
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{ "byteLength": bin.len() }],
    });
    if let (Some(doc), Value::Object(extra)) = (doc.as_object_mut(), extra) {
        for (key, value) in extra {
            doc.insert(key, value);
        }
    }
    (doc, bin)
}

fn glb(doc: &Value, bin: &[u8]) -> Vec<u8> {
    let mut json = serde_json::to_vec(doc).expect("serialises");
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut bin = bin.to_vec();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::new();
    out.extend(0x4654_6C67u32.to_le_bytes());
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(0x4E4F_534Au32.to_le_bytes());
    out.extend(json);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(bin);
    out
}

fn load_glb(doc: &Value, bin: &[u8]) -> Result<(Model, Ignored), LoadError> {
    load(&glb(doc, bin), &mut Files::default())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// For each triangle, `(b − a) × (c − a)` against its first vertex's normal: positive
/// when the winding faces along the normal, the model's convention.
fn facing(model: &Model) -> Vec<f32> {
    let p = &model.primitives()[0];
    p.indices
        .chunks(3)
        .map(|t| {
            let at = |i: u32| p.vertices[i as usize];
            let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
            let e1 = [0, 1, 2].map(|i| b.position[i] - a.position[i]);
            let e2 = [0, 1, 2].map(|i| c.position[i] - a.position[i]);
            let cross = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            (0..3).map(|i| cross[i] * a.normal[i]).sum()
        })
        .collect()
}

#[test]
fn a_glb_triangle_lands_in_the_scenes_axes_facing_the_viewer() {
    let (doc, bin) = triangle(json!({}), true);
    let (model, ignored) = load_glb(&doc, &bin).expect("loads");
    assert_eq!(model.triangles(), 1);
    let p = &model.primitives()[0];
    // glTF's (0, 1, 0), up, is the scene's (0, -1, 0).
    assert!(p.vertices.iter().any(|v| v.position == [0.0, -1.0, 0.0]));
    assert!(p.vertices.iter().all(|v| v.normal == [0.0, 0.0, 1.0]));
    // Its winding was swapped with the flip, so it still faces along its normal.
    assert!(facing(&model)[0] > 0.0);
    assert_eq!(ignored, Ignored::default());
    // The default material: white, metallic and roughness 1.
    assert_eq!(model.materials()[0].metallic, 1.0);
}

/// ADR-0250: a primitive keeps its node's and its mesh's names, which a live texture
/// can name it by; a mesh two nodes draw is named by each node.
#[test]
fn a_primitive_keeps_its_node_and_mesh_names() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    doc["nodes"] = json!([
        { "mesh": 0, "name": "left screen" },
        { "mesh": 0, "name": "right screen", "translation": [2.0, 0.0, 0.0] },
        { "mesh": 0, "name": "" }
    ]);
    doc["meshes"][0]["name"] = json!("screen");
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    let names: Vec<Vec<&str>> = model
        .primitives()
        .iter()
        .map(|p| p.names.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(
        names,
        [
            vec!["left screen", "screen"],
            vec!["right screen", "screen"],
            vec!["screen"]
        ]
    );
}

#[test]
fn a_gltf_reads_a_data_uri_and_bakes_its_node_transforms() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        base64(&bin)
    ));
    doc["nodes"] = json!([
        { "children": [1], "translation": [10.0, 0.0, 0.0] },
        { "mesh": 0, "scale": [2.0, 2.0, 2.0] }
    ]);
    let json = serde_json::to_vec(&doc).expect("serialises");
    let (model, _) = load(&json, &mut Files::default()).expect("loads");
    let bounds = model.bounds();
    assert_eq!(bounds.min, [10.0, -2.0, 0.0]);
    assert_eq!(bounds.max, [12.0, 0.0, 0.0]);
}

#[test]
fn a_gltf_reads_a_buffer_file_beside_it_and_never_a_url() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["buffers"][0]["uri"] = json!("mesh%20data.bin");
    let json = serde_json::to_vec(&doc).expect("serialises");
    let mut files = Files(vec![("mesh data.bin".into(), bin)]);
    assert!(load(&json, &mut files).is_ok());
    doc["buffers"][0]["uri"] = json!("https://example.com/mesh.bin");
    let json = serde_json::to_vec(&doc).expect("serialises");
    let err = load(&json, &mut files).expect_err("a URL is not a file");
    assert!(err.0.contains("not a file beside the model"), "{err:?}");
}

#[test]
fn a_mirroring_node_keeps_its_faces_out() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["nodes"][0]["scale"] = json!([-1.0, 1.0, 1.0]);
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    assert!(facing(&model)[0] > 0.0);
    assert!(
        model.primitives()[0]
            .vertices
            .iter()
            .all(|v| v.normal == [0.0, 0.0, 1.0])
    );
}

#[test]
fn a_mesh_without_normals_gets_flat_ones() {
    let (doc, bin) = triangle(json!({}), false);
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    for v in &model.primitives()[0].vertices {
        assert!((v.normal[2] - 1.0).abs() < 1e-6, "{:?}", v.normal);
    }
}

#[test]
fn a_required_extension_it_lacks_is_refused_and_ignored_features_are_listed() {
    let (doc, bin) = triangle(
        json!({ "extensionsRequired": ["KHR_draco_mesh_compression"] }),
        true,
    );
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("KHR_draco_mesh_compression"), "{err:?}");
    let (doc, bin) = triangle(
        json!({ "cameras": [{}], "extensionsUsed": ["EXT_lights_ies"] }),
        true,
    );
    let (_, ignored) = load_glb(&doc, &bin).expect("loads");
    assert_eq!(
        ignored.0.into_iter().collect::<Vec<_>>(),
        vec!["cameras", "optional extensions (EXT_lights_ies)"]
    );
    // Each optional extension it doesn't read is named; lights by what they are.
    let (doc, bin) = triangle(
        json!({ "extensionsUsed": [
            "KHR_materials_clearcoat", "KHR_lights_punctual", "KHR_materials_unlit",
            "EXT_meshopt_compression", "KHR_materials_clearcoat"
        ] }),
        true,
    );
    let (_, ignored) = load_glb(&doc, &bin).expect("loads");
    assert_eq!(
        ignored.0.into_iter().collect::<Vec<_>>(),
        vec![
            "lights (KHR_lights_punctual) and optional extensions \
             (KHR_materials_clearcoat, EXT_meshopt_compression)"
        ]
    );
}

#[test]
fn materials_and_textures_are_read() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([7, 7, 7, 7]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([{
        "name": "glass",
        "pbrMetallicRoughness": {
            "baseColorFactor": [1.0, 0.5, 0.25, 0.5],
            "baseColorTexture": { "index": 0 },
            "metallicFactor": 0.0,
            "roughnessFactor": 0.2
        },
        "emissiveFactor": [1.0, 0.0, 0.0],
        "alphaMode": "BLEND",
        "doubleSided": true,
        "extensions": {
            "KHR_materials_emissive_strength": { "emissiveStrength": 4.0 },
            "KHR_materials_unlit": {}
        }
    }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    let m = &model.materials()[0];
    assert_eq!(m.name, "glass");
    assert_eq!(m.base_color, [1.0, 0.5, 0.25, 0.5]);
    assert_eq!(m.alpha_mode, AlphaMode::Blend);
    assert_eq!(m.emissive, [4.0, 0.0, 0.0]);
    assert!(m.double_sided && m.unlit);
    assert_eq!(m.roughness, 0.2);
    let texture = m.base_color_texture.expect("a texture");
    assert_eq!(model.textures()[texture.texture].levels()[0], vec![7; 16]);
}

#[test]
fn an_accessor_past_its_view_is_refused() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["accessors"][0]["count"] = json!(30);
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("runs past"), "{err:?}");
}

#[test]
fn a_strip_becomes_triangles_that_face_the_same_way() {
    // A quad as a strip of four vertices: two triangles, both facing the viewer.
    let mut all = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]);
    all.extend(f32s(&[0.0, 0.0, 1.0].repeat(4)));
    let doc = json!({
        "asset": { "version": "2.0" },
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0, "NORMAL": 1 }, "mode": 5 }] }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3" }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 48 },
            { "buffer": 0, "byteOffset": 48, "byteLength": 48 }
        ],
        "buffers": [{ "byteLength": all.len() }],
    });
    let (model, _) = load_glb(&doc, &all).expect("loads");
    assert_eq!(model.triangles(), 2);
    assert!(facing(&model).iter().all(|f| *f > 0.0));
}

#[test]
fn garbage_is_an_error_not_a_panic() {
    let cases: [&[u8]; 4] = [
        b"",
        b"glTF",
        b"{\"nodes\": 3}",
        &[0x67, 0x6c, 0x54, 0x46, 2, 0, 0, 0, 255, 255, 255, 255],
    ];
    for bytes in cases {
        assert!(load(bytes, &mut Files::default()).is_err(), "{bytes:?}");
    }
}

#[test]
fn an_attribute_of_another_length_or_a_vec3_tangent_is_refused() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["accessors"][1]["count"] = json!(2);
    let err = load_glb(&doc, &bin).expect_err("a short NORMAL");
    assert!(err.0.contains("another length"), "{err:?}");
    let (mut doc, bin) = triangle(json!({}), true);
    // The normals' VEC3 accessor named as the tangents.
    doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"] = json!(1);
    let err = load_glb(&doc, &bin).expect_err("a VEC3 TANGENT");
    assert!(err.0.contains("has 3 components, not 4"), "{err:?}");
}

#[test]
fn a_hierarchy_that_fans_out_is_stopped_early() {
    let (mut doc, bin) = triangle(json!({}), true);
    // Each node names the next one twice: 2^20 instances of the last.
    let mut nodes: Vec<Value> = (0..20)
        .map(|i| json!({ "children": [i + 1, i + 1] }))
        .collect();
    nodes.push(json!({ "mesh": 0 }));
    doc["nodes"] = json!(nodes);
    let started = std::time::Instant::now();
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("node and primitive instances"), "{err:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn an_accessor_past_the_caps_is_refused_before_it_is_read() {
    let (mut doc, bin) = triangle(json!({}), true);
    // No buffer view: all zeros, which would allocate count elements.
    doc["accessors"][0] =
        json!({ "componentType": 5126, "count": 1_000_000_000u64, "type": "VEC3" });
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("limit is"), "{err:?}");
    // The same without indices, which would count every vertex into an index list.
    let (mut doc, bin) = triangle(json!({}), true);
    doc["accessors"][0] =
        json!({ "componentType": 5126, "count": 1_000_000_000u64, "type": "VEC3" });
    doc["meshes"][0]["primitives"][0]
        .as_object_mut()
        .expect("an object")
        .remove("indices");
    let err = load_glb(&doc, &bin).expect_err("refused unindexed");
    assert!(err.0.contains("limit is"), "{err:?}");
}

#[test]
fn empty_primitives_under_a_hierarchy_that_fans_out_are_stopped_early() {
    let (mut doc, bin) = triangle(json!({}), true);
    let empty = doc["accessors"].as_array().expect("an array").len();
    doc["accessors"]
        .as_array_mut()
        .expect("an array")
        .push(json!({ "componentType": 5126, "count": 0, "type": "VEC3" }));
    doc["meshes"][0]["primitives"] = json!(
        (0..200)
            .map(|_| json!({ "attributes": { "POSITION": empty } }))
            .collect::<Vec<_>>()
    );
    // 17 levels, each naming the next twice and holding the mesh: well under the node
    // cap's 100,000 nodes on its own, but 200 primitives on each.
    let mut nodes: Vec<Value> = (0..16)
        .map(|i| json!({ "mesh": 0, "children": [i + 1, i + 1] }))
        .collect();
    nodes.push(json!({ "mesh": 0 }));
    doc["nodes"] = json!(nodes);
    let started = std::time::Instant::now();
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("primitive instances"), "{err:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

/// Counts reads, to show a file named by many buffers is read once.
#[derive(Default)]
struct Reads(Vec<u8>, usize);

impl Resources for Reads {
    fn read(&mut self, _: &str) -> Result<Vec<u8>, LoadError> {
        self.1 += 1;
        Ok(self.0.clone())
    }

    fn decode(&self, _: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        Err(LoadError(format!("no image {name}")))
    }
}

#[test]
fn a_file_named_by_many_buffers_is_read_once() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["buffers"] = json!(
        (0..2000)
            .map(|_| json!({ "uri": "mesh.bin", "byteLength": bin.len() }))
            .collect::<Vec<_>>()
    );
    let json = serde_json::to_vec(&doc).expect("serialises");
    let mut reads = Reads(bin, 0);
    let (model, _) = load(&json, &mut reads).expect("loads");
    assert_eq!(model.triangles(), 1);
    assert_eq!(reads.1, 1);
}

/// Every read is a fresh file of 100 MiB.
struct Big;

impl Resources for Big {
    fn read(&mut self, _: &str) -> Result<Vec<u8>, LoadError> {
        Ok(vec![0; 100 * 1024 * 1024])
    }

    fn decode(&self, _: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        Err(LoadError(format!("no image {name}")))
    }
}

#[test]
fn the_buffers_together_are_capped() {
    let (mut doc, _) = triangle(json!({}), true);
    doc["buffers"] = json!(
        (0..20)
            .map(|i| json!({ "uri": format!("part{i}.bin"), "byteLength": 1 }))
            .collect::<Vec<_>>()
    );
    let json = serde_json::to_vec(&doc).expect("serialises");
    let err = load(&json, &mut Big).expect_err("refused");
    assert!(
        err.0.contains(
            "the size of the model's buffers is at least 600.0 MiB; the limit is 512.0 MiB"
        ),
        "{err:?}"
    );
    // A `.glb`'s binary chunk counts too: 100 MiB of it and five 100 MiB files are over.
    let (mut doc, mut bin) = triangle(json!({}), true);
    bin.resize(100 * 1024 * 1024, 0);
    let mut buffers = vec![json!({ "byteLength": bin.len() })];
    buffers.extend((0..5).map(|i| json!({ "uri": format!("part{i}.bin"), "byteLength": 1 })));
    doc["buffers"] = json!(buffers);
    let err = load(&glb(&doc, &bin), &mut Big).expect_err("refused with the chunk");
    assert!(
        err.0.contains(
            "the size of the model's buffers is at least 600.0 MiB; the limit is 512.0 MiB"
        ),
        "{err:?}"
    );
}

#[test]
fn two_spellings_of_one_file_are_read_once() {
    let (mut doc, bin) = triangle(json!({}), true);
    doc["buffers"] = json!([
        { "uri": "mesh.bin", "byteLength": bin.len() },
        { "uri": "%6Desh.bin", "byteLength": bin.len() },
    ]);
    let json = serde_json::to_vec(&doc).expect("serialises");
    let mut reads = Reads(bin, 0);
    load(&json, &mut reads).expect("loads");
    assert_eq!(reads.1, 1);
}

/// Counts decodes, to show the texture cap stops before decoding any.
#[derive(Default)]
struct Counting(std::sync::atomic::AtomicUsize);

impl Resources for Counting {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, _: &[u8], _: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok((2, 2, vec![9; 16]))
    }
}

#[test]
fn the_texture_cap_stops_before_decoding_past_it() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([7, 7, 7, 7]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let n = 65;
    doc["images"] = json!(
        (0..n)
            .map(|_| json!({ "bufferView": image_view }))
            .collect::<Vec<_>>()
    );
    doc["textures"] = json!((0..n).map(|i| json!({ "source": i })).collect::<Vec<_>>());
    doc["materials"] = json!(
        (0..n)
            .map(|i| json!({ "pbrMetallicRoughness": { "baseColorTexture": { "index": i } } }))
            .collect::<Vec<_>>()
    );
    let primitive = doc["meshes"][0]["primitives"][0].clone();
    doc["meshes"][0]["primitives"] = json!(
        (0..n)
            .map(|i| {
                let mut p = primitive.clone();
                p["material"] = json!(i);
                p
            })
            .collect::<Vec<_>>()
    );
    let mut counting = Counting::default();
    let err = load(&glb(&doc, &bin), &mut counting).expect_err("refused");
    assert!(
        err.0
            .contains("texture count is over 64 (its file holds 65 images); the limit is 64"),
        "{err:?}"
    );
    // Images are decoded once every material is read, so none was.
    assert_eq!(counting.0.into_inner(), 0);
}

#[test]
fn a_file_uri_stays_below_the_models_folder() {
    let (mut doc, bin) = triangle(json!({}), true);
    let mut files = Files(vec![("parts/mesh.bin".into(), bin)]);
    doc["buffers"][0]["uri"] = json!("parts/mesh.bin");
    let json = serde_json::to_vec(&doc).expect("serialises");
    assert!(load(&json, &mut files).is_ok());
    for uri in [
        "../mesh.bin",
        "parts/../../mesh.bin",
        "/etc/passwd",
        "C:/Windows/win.ini",
        "C:mesh.bin",
        "%2E%2E/mesh.bin",
        "parts\\mesh.bin",
        "CON",
    ] {
        doc["buffers"][0]["uri"] = json!(uri);
        let json = serde_json::to_vec(&doc).expect("serialises");
        let err = load(&json, &mut files).expect_err(uri);
        assert!(
            err.0.contains("not a file beside the model"),
            "{uri}: {err:?}"
        );
    }
}

/// Appends `bytes` to the buffer as a new view and an accessor over it, and returns the
/// accessor's index.
fn add_accessor(doc: &mut Value, bin: &mut Vec<u8>, bytes: &[u8], accessor: Value) -> usize {
    let view = add_view(doc, bin, bytes);
    let mut accessor = accessor;
    accessor["bufferView"] = json!(view);
    let accessors = doc["accessors"].as_array_mut().expect("accessors");
    accessors.push(accessor);
    accessors.len() - 1
}

#[test]
fn an_animated_node_keeps_its_mesh_in_its_own_space_and_poses_it() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    doc["nodes"] = json!([{ "mesh": 0, "translation": [0.0, 1.0, 0.0] }]);
    let times = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 2.0]),
        json!({ "componentType": 5126, "count": 2, "type": "SCALAR" }),
    );
    let moves = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 1.0, 0.0, 4.0, 1.0, 0.0]),
        json!({ "componentType": 5126, "count": 2, "type": "VEC3" }),
    );
    doc["animations"] = json!([{
        "name": "slide",
        "samplers": [{ "input": times, "output": moves }],
        "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }]
    }]);
    let (model, ignored) = load_glb(&doc, &bin).expect("loads");
    assert!(ignored.0.is_empty(), "{ignored:?}");
    let rig = model.rig().expect("a rig");
    assert_eq!(rig.clip("slide"), Some(0));
    assert_eq!(rig.clips()[0].duration, 2.0);
    // The vertices stay in the node's space, placed by its slot.
    let v = &model.primitives()[0].vertices;
    assert_eq!(v[1].position, [1.0, 0.0, 0.0]);
    assert_eq!((v[1].joints, v[1].weights), ([0; 4], [1.0, 0.0, 0.0, 0.0]));
    // The bounds are the rest pose's: one up in glTF, so up the canvas.
    assert_eq!(model.bounds().min, [0.0, -2.0, 0.0]);
    assert_eq!(model.bounds().max, [1.0, -1.0, 0.0]);
    // Halfway through, the node has slid 2 along x.
    let posed = rig.pose(0, 1.0);
    let at = jstream_media::model::rig::skin(&posed, v[0].joints, v[0].weights, v[0].position);
    assert_eq!(at, [2.0, -1.0, 0.0]);
}

#[test]
fn a_skinned_mesh_is_placed_by_its_joints() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    // Node 0 holds the mesh and the skin; nodes 1 and 2 are its joints, the second one
    // up from the first.
    doc["nodes"] = json!([
        { "mesh": 0, "skin": 0 },
        { "children": [2] },
        { "translation": [0.0, 1.0, 0.0] }
    ]);
    doc["scenes"] = json!([{ "nodes": [0, 1] }]);
    let joints = add_accessor(
        &mut doc,
        &mut bin,
        &u16s(&[0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0]),
        json!({ "componentType": 5123, "count": 3, "type": "VEC4" }),
    );
    // The first two vertices half on each joint; the third all on the second.
    let weights = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
        json!({ "componentType": 5126, "count": 3, "type": "VEC4" }),
    );
    let mut undo_second = [0.0f32; 16];
    for i in [0, 5, 10, 15] {
        undo_second[i] = 1.0;
    }
    let mut inverse = undo_second.to_vec();
    undo_second[13] = -1.0;
    inverse.extend(undo_second);
    let inverse = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&inverse),
        json!({ "componentType": 5126, "count": 2, "type": "MAT4" }),
    );
    doc["skins"] = json!([{ "joints": [1, 2], "inverseBindMatrices": inverse }]);
    doc["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"] = json!(joints);
    doc["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = json!(weights);
    let (model, ignored) = load_glb(&doc, &bin).expect("loads");
    assert!(ignored.0.is_empty(), "{ignored:?}");
    let rig = model.rig().expect("a rig");
    assert_eq!(rig.slots(), 2);
    let v = &model.primitives()[0].vertices;
    assert_eq!(v[0].weights, [0.5, 0.5, 0.0, 0.0]);
    assert_eq!(v[2].joints[0], 1);
    // At rest every joint's slot is the identity: the mesh stands as it was bound.
    assert_eq!(model.bounds().min, [0.0, -1.0, 0.0]);
    assert_eq!(model.bounds().max, [1.0, 0.0, 0.0]);
    // A joint that isn't in the scene is refused.
    doc["scenes"] = json!([{ "nodes": [0] }]);
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("isn't in the scene"), "{err:?}");
}

/// Decodes any bytes to a 64 x 32 image of their first byte.
struct Wide;

impl Resources for Wide {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, bytes: &[u8], _: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        let v = bytes.first().copied().unwrap_or(0);
        Ok((64, 32, vec![v; 64 * 32 * 4]))
    }

    fn size(&self, _: &[u8]) -> Option<(u32, u32)> {
        Some((64, 32))
    }
}

/// Refuses an image whose first byte is 0, after a wait for the first of them, so the
/// later one fails first; decodes any other as [`Wide`] does.
struct Failing;

impl Resources for Failing {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        match bytes {
            [0, 1, ..] => {
                std::thread::sleep(std::time::Duration::from_millis(50));
                Err(LoadError(format!("{name} is broken")))
            }
            [0, ..] => Err(LoadError(format!("{name} is broken"))),
            _ => Wide.decode(bytes, name),
        }
    }

    fn size(&self, bytes: &[u8]) -> Option<(u32, u32)> {
        Wide.size(bytes)
    }
}

/// A file of `images`, each one material's base colour, every image its own bytes.
fn textured(images: &[[u8; 4]]) -> Vec<u8> {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let mut list = Vec::new();
    for image in images {
        let at = bin.len();
        bin.extend(image);
        let views = doc["bufferViews"].as_array_mut().expect("an array");
        views.push(json!({ "buffer": 0, "byteOffset": at, "byteLength": 4 }));
        list.push(json!({ "bufferView": views.len() - 1 }));
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!(list);
    doc["textures"] = json!(
        (0..images.len())
            .map(|i| json!({ "source": i }))
            .collect::<Vec<_>>()
    );
    doc["materials"] = json!(
        (0..images.len())
            .map(|i| json!({ "pbrMetallicRoughness": { "baseColorTexture": { "index": i } } }))
            .collect::<Vec<_>>()
    );
    let primitive = doc["meshes"][0]["primitives"][0].clone();
    doc["meshes"][0]["primitives"] = json!(
        (0..images.len())
            .map(|i| {
                let mut p = primitive.clone();
                p["material"] = json!(i);
                p
            })
            .collect::<Vec<_>>()
    );
    glb(&doc, &bin)
}

/// Textures are built on several threads, and come out in the file's order, each as
/// one built alone would be. Of two that fail, the error is the first's in that order,
/// though the second failed sooner.
#[test]
fn textures_built_at_once_keep_their_order_and_the_first_error() {
    let images: Vec<[u8; 4]> = (1..=8).map(|v| [v * 20, 0, 0, 0]).collect();
    let (model, _) = load(&textured(&images), &mut Failing).expect("loads");
    assert_eq!(model.textures().len(), 8);
    for (texture, image) in model.textures().iter().zip(&images) {
        let mut alone = ModelTexture::new(64, 32, vec![image[0]; 64 * 32 * 4], TextureColor::Srgb)
            .expect("a texture");
        alone.compress(TextureUse::Color);
        assert_eq!(*texture, alone);
    }
    let broken = [
        [9, 9, 9, 9],
        [0, 1, 0, 0],
        [9, 9, 9, 9],
        [0, 2, 0, 0],
        [9, 9, 9, 9],
    ];
    for _ in 0..4 {
        let err = load(&textured(&broken), &mut Failing).expect_err("refused");
        assert_eq!(err.0, "image 1 is broken");
    }
}

/// Decodes as [`Wide`] does, but says each image's header is `.0` texels square (or
/// can't be read, for `None`), and counts the most decodes under way at once.
struct Headers(
    Option<u32>,
    std::sync::atomic::AtomicUsize,
    std::sync::atomic::AtomicUsize,
);

impl Headers {
    fn new(side: Option<u32>) -> Self {
        Self(side, Default::default(), Default::default())
    }
}

impl Resources for Headers {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        use std::sync::atomic::Ordering::SeqCst;
        let now = self.1.fetch_add(1, SeqCst) + 1;
        self.2.fetch_max(now, SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(20));
        self.1.fetch_sub(1, SeqCst);
        Wide.decode(bytes, name)
    }

    fn size(&self, _: &[u8]) -> Option<(u32, u32)> {
        self.0.map(|side| (side, side))
    }
}

/// Decodes run at once only while what they hold, twice their headers' RGBA size,
/// stays within the memory limit: an image past it alone, or whose header can't be
/// read, is decoded while no other is. The textures are the same either way (#1942).
#[test]
fn decodes_at_once_hold_no_more_than_the_memory_limit() {
    use std::sync::atomic::Ordering::SeqCst;
    let file = textured(&[[9, 9, 9, 9]; 8]);
    let mib = |n: u64| ModelLimits {
        bytes: n << 20,
        ..ModelLimits::DEFAULT
    };
    // 16384 square is 1 GiB of RGBA, 2 GiB held: past 512 MiB alone.
    let mut alone = Headers::new(Some(16384));
    let (model, _) = load_within(&file, &mut alone, mib(512)).expect("loads");
    assert_eq!(model.textures().len(), 8);
    assert_eq!(alone.2.load(SeqCst), 1, "one at a time");
    let mut unknown = Headers::new(None);
    let (same, _) = load_within(&file, &mut unknown, mib(512)).expect("loads");
    assert_eq!(unknown.2.load(SeqCst), 1, "one at a time");
    assert_eq!(same.textures(), model.textures());
    // 2048 square is 16 MiB, 32 MiB held: two fit 64 MiB, and three don't.
    let mut two = Headers::new(Some(2048));
    let (same, _) = load_within(&file, &mut two, mib(64)).expect("loads");
    assert!(two.2.load(SeqCst) <= 2, "{} at once", two.2.load(SeqCst));
    assert_eq!(same.textures(), model.textures());
}

/// Panics decoding an image whose first byte is 0, after a wait so others are under
/// way; any other decodes as [`Wide`] does. Every header says 16384 texels square.
struct Panicking;

impl Resources for Panicking {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        std::thread::sleep(std::time::Duration::from_millis(10));
        assert_ne!(bytes.first(), Some(&0), "a decoder bug");
        Wide.decode(bytes, name)
    }

    fn size(&self, _: &[u8]) -> Option<(u32, u32)> {
        Some((16384, 16384))
    }
}

/// A decoder that panics unwinds the load, as before decodes were counted, rather than
/// leaving the others waiting for memory it never gives back.
#[test]
fn a_decoder_panic_unwinds_rather_than_hangs() {
    let file = textured(&[[9, 9, 9, 9], [0, 0, 0, 0], [9, 9, 9, 9], [9, 9, 9, 9]]);
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let loaded = std::panic::catch_unwind(|| load(&file, &mut Panicking).map(|_| ()));
        done.send(loaded.is_err()).expect("the test waits");
    });
    let panicked = ended
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the load ends");
    assert!(panicked, "the panic reaches the caller");
}

/// Past the slack the memory limit leaves textures while they are read, the file is
/// refused at the texture that takes them past it, as when built one after another.
#[test]
fn textures_past_the_slack_are_refused_in_order() {
    let file = textured(&[[9, 9, 9, 9]; 6]);
    // Each texture is 64 x 32 of BC3, 2768 bytes with its mips. Four times 8 KiB holds
    // all six (and halving fits them in 8 KiB after); four times 3000 bytes holds four.
    let (model, _) = load_within(
        &file,
        &mut Wide,
        ModelLimits {
            bytes: 8 << 10,
            ..ModelLimits::DEFAULT
        },
    )
    .expect("loads");
    assert_eq!(model.textures().len(), 6);
    let err = load_within(
        &file,
        &mut Wide,
        ModelLimits {
            bytes: 3000,
            ..ModelLimits::DEFAULT
        },
    )
    .expect_err("refused");
    assert!(err.0.contains("textures take at least"), "{err:?}");
}

/// The source's `texture_size` caps a texture's longer side: one past it is halved
/// (each texel the mean of four) until it fits, keeping its shape; one within it is
/// kept as it is.
#[test]
fn a_texture_past_the_side_asked_is_halved_until_it_fits() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([9, 9, 9, 9]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let side = |max_side: u32| {
        let limits = ModelLimits {
            texture_side: max_side,
            compress_textures: false,
            ..ModelLimits::DEFAULT
        };
        let (model, _) = load_within(&glb(&doc, &bin), &mut Wide, limits).expect("loads");
        let texture = &model.textures()[0];
        assert_eq!(texture.levels()[0][0], 9, "the texels are kept");
        (texture.width(), texture.height())
    };
    assert_eq!(side(4096), (64, 32));
    assert_eq!(side(64), (64, 32));
    assert_eq!(side(16), (16, 8));
    assert_eq!(side(20), (16, 8));
}

/// glTF's second texture coordinates and `KHR_texture_transform`: a texture names the
/// set it reads, and the extension moves its coordinates and may name another set.
#[test]
fn a_texture_reads_its_set_through_its_transform() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let uv0 = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]),
        json!({ "componentType": 5126, "count": 3, "type": "VEC2" }),
    );
    let uv1 = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.5, 0.5, 0.75, 0.5, 0.5, 0.75]),
        json!({ "componentType": 5126, "count": 3, "type": "VEC2" }),
    );
    let image_at = bin.len();
    bin.extend([7, 7, 7, 7]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] = json!(uv0);
    doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_1"] = json!(uv1);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    doc["extensionsUsed"] = json!(["KHR_texture_transform"]);
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    let quarter_turn = std::f32::consts::FRAC_PI_2;
    doc["materials"] = json!([{
        "pbrMetallicRoughness": {
            "baseColorTexture": { "index": 0, "texCoord": 1 },
            "metallicRoughnessTexture": {
                "index": 0,
                "extensions": { "KHR_texture_transform": {
                    "offset": [0.25, 0.5], "rotation": quarter_turn, "scale": [2.0, 3.0],
                    "texCoord": 1
                } }
            }
        },
        "occlusionTexture": { "index": 0, "texCoord": 2 }
    }]);
    let (model, ignored) = load_glb(&doc, &bin).expect("loads");
    let p = &model.primitives()[0];
    assert!(
        p.vertices
            .iter()
            .any(|v| v.uv == [1.0, 0.0] && v.uv1 == [0.75, 0.5])
    );
    let m = &model.materials()[0];
    let base = m.base_color_texture.expect("a base texture");
    assert_eq!(
        (base.set, base.transform),
        (1, jstream_media::model::UV_IDENTITY)
    );
    // T × R × S: u' = cos·2u + sin·3v + 0.25, v' = −sin·2u + cos·3v + 0.5.
    let surface = m.metallic_roughness_texture.expect("a surface texture");
    assert_eq!(surface.set, 1);
    let want = [0.0, 3.0, 0.25, -2.0, 0.0, 0.5];
    for (got, want) in surface.transform.iter().zip(want) {
        assert!((got - want).abs() < 1e-6, "{:?}", surface.transform);
    }
    // A third set isn't read: the first is, and that is listed.
    assert_eq!(m.occlusion_texture.expect("occlusion").set, 0);
    assert_eq!(
        ignored.0.into_iter().collect::<Vec<_>>(),
        vec!["texture coordinate sets past the second"]
    );

    // A mesh without a second set reads its first there.
    let attributes = &mut doc["meshes"][0]["primitives"][0]["attributes"];
    attributes
        .as_object_mut()
        .expect("attributes")
        .remove("TEXCOORD_1");
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    assert!(model.primitives()[0].vertices.iter().all(|v| v.uv1 == v.uv));
}

/// The engine's model limits refuse a file past any of them, naming the limit set, and
/// the defaults load it.
#[test]
fn a_model_past_the_limits_set_is_refused() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([9, 9, 9, 9]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let file = glb(&doc, &bin);
    let load = |limits: ModelLimits| load_within(&file, &mut Wide, limits).map(|_| ());
    load(ModelLimits::DEFAULT).expect("within the defaults");
    let refused = |limits: ModelLimits, says: &str| {
        let err = load(limits).expect_err("past a limit");
        assert!(err.0.contains(says), "{err:?} should say {says}");
    };
    refused(
        ModelLimits {
            triangles: 0,
            ..ModelLimits::DEFAULT
        },
        "triangle count is at least 1; the limit is 0. Raise the limit in Settings > 3D rendering > 3D model limits",
    );
    refused(
        ModelLimits {
            textures: 0,
            ..ModelLimits::DEFAULT
        },
        "texture count is over 0",
    );
    // The triangle's buffer alone is more than 64 bytes.
    refused(
        ModelLimits {
            bytes: 64,
            ..ModelLimits::DEFAULT
        },
        "the limit is 0.0 MiB",
    );
}

/// A model whose textures are past its memory limit loads with its largest textures
/// halved until it fits, rather than not at all, and says how many halvings it took.
#[test]
fn textures_past_the_memory_limit_are_halved_until_the_model_fits() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([9, 9, 9, 9]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let file = glb(&doc, &bin);
    let raw = ModelLimits {
        compress_textures: false,
        ..ModelLimits::DEFAULT
    };
    let (whole, ignored) = load_within(&file, &mut Wide, raw).expect("loads");
    assert_eq!(ignored.1, 0, "nothing halved within the defaults");
    assert_eq!(whole.textures()[0].width(), 64);
    // 64 x 32 RGBA with its mips is about 11 KiB; 4 KiB leaves room for 32 x 16 (about
    // 2.7 KiB) and the triangle.
    let (fitted, ignored) = load_within(
        &file,
        &mut Wide,
        ModelLimits {
            bytes: 4 << 10,
            ..raw
        },
    )
    .expect("loads, smaller");
    let texture = &fitted.textures()[0];
    assert_eq!((texture.width(), texture.height()), (32, 16));
    assert_eq!(ignored.1, 1);
    assert_eq!(
        texture.levels(),
        &whole.textures()[0].levels()[1..],
        "its own mips, with none filtered again"
    );
    // Past four times the limit, the file is refused before anything is shrunk.
    let err = load_within(
        &file,
        &mut Wide,
        ModelLimits {
            bytes: 2 << 10,
            ..raw
        },
    )
    .expect_err("too far past");
    assert!(err.0.contains("before they are shrunk"), "{err:?}");
}

/// Issue: a model in a format the loader doesn't read must say which format it is and
/// which it reads, not fail as broken glTF.
#[test]
fn a_model_in_another_format_names_it_and_the_formats_read() {
    let cases: [(&[u8], &str); 11] = [
        (b"Kaydara FBX Binary  \0\x1a\0", "an FBX file"),
        (b"; FBX 7.4.0 project file\n", "an FBX file"),
        (
            b"# Blender OBJ\nmtllib a.mtl\nv 0 0 0\n",
            "a Wavefront OBJ file",
        ),
        (b"v 0 0 0\nv 1 0 0\nf 1 2 3\n", "a Wavefront OBJ file"),
        (b"BLENDER-v300", "a Blender (.blend) file"),
        (b"solid cube\nfacet normal 0 0 1\n", "an STL file"),
        (b"ply\nformat ascii 1.0\n", "a PLY file"),
        (b"<?xml version=\"1.0\"?><COLLADA>", "a COLLADA (.dae) file"),
        (b"\x89PNG\r\n\x1a\n", "an image, not a model"),
        // A 3DS file opens with its version chunk, or else its editor chunk.
        (b"MM\x10\0\0\0\x02\0\x0a\0", "a 3DS file"),
        (b"MM\x10\0\0\0\x3d\x3d\x0a\0", "a 3DS file"),
    ];
    for (bytes, format) in cases {
        let err = load(bytes, &mut Files::default()).expect_err("refused");
        assert!(err.0.contains(format), "{format}: {err:?}");
        assert!(err.0.contains(".glb"), "names what it reads: {err:?}");
    }
}

#[test]
fn an_empty_cut_short_or_corrupt_file_says_so() {
    let err = load(b"", &mut Files::default()).expect_err("refused");
    assert_eq!(err.0, "the file is empty");
    // A `.glb` whose header promises more bytes than it has.
    let (doc, bin) = triangle(json!({}), true);
    let whole = glb(&doc, &bin);
    let err = load(&whole[..whole.len() / 2], &mut Files::default()).expect_err("refused");
    assert!(err.0.contains("cut short"), "{err:?}");
    assert!(err.0.contains(&format!("{} bytes", whole.len())), "{err:?}");
    // JSON that breaks off.
    let err =
        load(b"{\"asset\": {\"version\": \"2.0\"", &mut Files::default()).expect_err("refused");
    assert!(err.0.contains("corrupt or cut short"), "{err:?}");
    // Bytes that are no format at all.
    let err = load(&[7, 1, 200, 3, 0, 9], &mut Files::default()).expect_err("refused");
    assert!(err.0.contains("neither a .glb nor .gltf"), "{err:?}");
}

#[test]
fn a_gltf_1_file_is_refused_by_its_version() {
    let (doc, _) = triangle(json!({ "asset": { "version": "1.0" } }), true);
    let json = serde_json::to_vec(&doc).expect("serialises");
    let err = load(&json, &mut Files::default()).expect_err("refused");
    assert!(
        err.0.contains("glTF 1.0, and only glTF 2.0 is read"),
        "{err:?}"
    );
    let mut old = glb(&json!({}), &[]);
    old[4] = 1;
    let err = load(&old, &mut Files::default()).expect_err("refused");
    assert!(err.0.contains("glTF 1.0 binary"), "{err:?}");
}

#[test]
fn a_required_extension_names_what_is_read_instead() {
    let (doc, bin) = triangle(
        json!({ "extensionsRequired": ["KHR_draco_mesh_compression", "EXT_meshopt_compression"] }),
        true,
    );
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(
        err.0
            .contains("extensions KHR_draco_mesh_compression, EXT_meshopt_compression"),
        "{err:?}"
    );
    assert!(err.0.contains("it reads KHR_materials_unlit"), "{err:?}");
}

#[test]
fn a_missing_buffer_or_image_file_names_the_part_and_the_file() {
    let (mut doc, _) = triangle(json!({}), true);
    doc["buffers"][0]["uri"] = json!("parts/tri.bin");
    let json = serde_json::to_vec(&doc).expect("serialises");
    let err = load(&json, &mut Files::default()).expect_err("refused");
    assert_eq!(err.0, "buffer 0 (`parts/tri.bin`): no file parts/tri.bin");
    let (mut doc, bin) = triangle(json!({}), true);
    doc["images"] = json!([{ "uri": "wood.png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert_eq!(err.0, "image 0 (`wood.png`): no file wood.png");
}

#[test]
fn a_file_with_nothing_to_draw_says_so() {
    let doc = json!({ "asset": { "version": "2.0" }, "nodes": [{}] });
    let json = serde_json::to_vec(&doc).expect("serialises");
    let err = load(&json, &mut Files::default()).expect_err("refused");
    assert!(err.0.contains("no triangles to draw"), "{err:?}");
}

/// Every cap error names the value, the cap and what to do (where the caps are set).
#[test]
fn a_cap_error_names_the_value_the_limit_and_the_fix() {
    let err = LoadError::over_cap("the model's triangle count", "at least 2000001", 2_000_000);
    assert_eq!(
        err.0,
        format!(
            "the model's triangle count is at least 2000001; the limit is 2000000. {}",
            super::cap_hint()
        )
    );
}

/// Textures that push a model over its memory say which setting fits it: the source's
/// Texture size, one step below the side it keeps now.
#[test]
fn a_model_over_its_memory_by_textures_names_the_texture_size_setting() {
    let full = super::texture_hint(jstream_media::model::MAX_TEXTURE_SIDE);
    assert!(
        full.contains("Texture size to \"At most 2048 px\""),
        "{full}"
    );
    assert!(super::texture_hint(2048).contains("At most 1024 px"));
    assert!(super::texture_hint(1024).contains("At most 512 px"));
    let least = super::texture_hint(512);
    assert!(least.contains("even at 512 px"), "{least}");
}

/// glTF 2.0 §3.7.2.2 (ADR-0275): a primitive's morph targets are blended in by the
/// node's weights, else the mesh's.
#[test]
fn morph_targets_take_their_default_weights() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let delta = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
        json!({ "componentType": 5126, "count": 3, "type": "VEC3" }),
    );
    // A second target nobody weighs, of the wrong length: never read.
    let short = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[9.0, 9.0, 9.0]),
        json!({ "componentType": 5126, "count": 1, "type": "VEC3" }),
    );
    doc["meshes"][0]["primitives"][0]["targets"] =
        json!([{ "POSITION": delta }, { "POSITION": short }]);
    doc["meshes"][0]["weights"] = json!([0.5, 0.0]);
    let top = |doc: &Value, bin: &[u8]| -> f32 {
        let (model, _) = load_glb(doc, bin).expect("loads");
        // The scene's y is down: the top vertex is the most negative.
        model.primitives()[0]
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min)
    };
    assert_eq!(top(&doc, &bin), -1.5);
    // The node's own weights win over the mesh's.
    doc["nodes"][0]["weights"] = json!([1.0, 0.0]);
    assert_eq!(top(&doc, &bin), -2.0);
    // No weights at all: the base shape.
    doc["nodes"][0]
        .as_object_mut()
        .expect("a node")
        .remove("weights");
    doc["meshes"][0]
        .as_object_mut()
        .expect("a mesh")
        .remove("weights");
    assert_eq!(top(&doc, &bin), -1.0);

    // A weighted target of another length than POSITION is refused.
    doc["meshes"][0]["weights"] = json!([0.0, 1.0]);
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("morph target"), "{err:?}");
}

/// The highest point of `model`'s first primitive under `palette` (the scene's y is
/// down: the most negative y).
fn top_under(model: &Model, palette: &[jstream_media::model::rig::Mat4]) -> f32 {
    let p = &model.primitives()[0];
    (0..p.vertices.len())
        .map(|i| p.posed(i, palette, model.rig().map(|r| &**r))[1])
        .fold(f32::INFINITY, f32::min)
}

/// A triangle whose top vertex one morph target raises by 1, with an animation that
/// moves its weight from 0 to 1 over a second; `with_normals` as [`triangle`] has it.
fn blinking_triangle(with_normals: bool) -> (Value, Vec<u8>) {
    let (mut doc, mut bin) = triangle(json!({}), with_normals);
    let delta = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
        json!({ "componentType": 5126, "count": 3, "type": "VEC3" }),
    );
    doc["meshes"][0]["primitives"][0]["targets"] = json!([{ "POSITION": delta }]);
    doc["meshes"][0]["weights"] = json!([0.25]);
    let times = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 1.0]),
        json!({ "componentType": 5126, "count": 2, "type": "SCALAR" }),
    );
    let values = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0, 1.0]),
        json!({ "componentType": 5126, "count": 2, "type": "SCALAR" }),
    );
    doc["animations"] = json!([{
        "name": "blink",
        "channels": [{ "sampler": 0, "target": { "node": 0, "path": "weights" } }],
        "samplers": [{ "input": times, "output": values }],
    }]);
    (doc, bin)
}

/// ADR-0278: a node whose weights an animation moves keeps its morph targets apart: its
/// vertices hold the shape with no weight, its rest pose takes its default weights, and
/// its clip blends the targets in as it plays.
#[test]
fn an_animation_of_morph_weights_blends_the_targets_as_it_plays() {
    for with_normals in [true, false] {
        let (doc, bin) = blinking_triangle(with_normals);
        let (model, ignored) = load_glb(&doc, &bin).expect("loads");
        assert!(ignored.0.is_empty(), "{ignored:?}");
        let rig = model.rig().expect("rigged");
        assert_eq!(rig.morphs().len(), 1);
        assert_eq!(rig.morphs()[0].rest, vec![0.25]);
        let p = &model.primitives()[0];
        let morph = p.morph.as_ref().expect("kept apart");
        assert_eq!(morph.targets, 1);
        assert_eq!(morph.deltas.len(), p.vertices.len());
        // The vertices hold the base shape; the rest pose takes the mesh's weight.
        let base = p
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        assert_eq!(base, -1.0);
        assert_eq!(top_under(&model, &rig.rest()), -1.25);
        let clip = rig.clip("blink").expect("the clip");
        assert_eq!(top_under(&model, &rig.pose(clip, 0.5)), -1.5);
        assert_eq!(top_under(&model, &rig.pose(clip, 1.0)), -2.0);
    }
}

/// A weights channel on a node whose mesh has no morph targets moves nothing, and a
/// node no animation's weights move takes its default weights at load, rigged or not.
#[test]
fn weights_an_animation_doesnt_move_are_blended_at_load() {
    let (mut doc, bin) = blinking_triangle(true);
    doc["meshes"][0]["primitives"][0]
        .as_object_mut()
        .expect("a primitive")
        .remove("targets");
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    assert!(model.rig().expect("rigged").morphs().is_empty());
    assert!(model.primitives()[0].morph.is_none());

    let (mut doc, mut bin) = blinking_triangle(true);
    // The animation moves a node's translation instead: the weight is baked in.
    let moves = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[0.0; 6]),
        json!({ "componentType": 5126, "count": 2, "type": "VEC3" }),
    );
    doc["animations"][0]["channels"][0]["target"]["path"] = json!("translation");
    doc["animations"][0]["samplers"][0]["output"] = json!(moves);
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    assert!(model.primitives()[0].morph.is_none());
    let base = model.primitives()[0]
        .vertices
        .iter()
        .map(|v| v.position[1])
        .fold(f32::INFINITY, f32::min);
    assert_eq!(base, -1.25);
}

/// Animated targets past the cap, or of another length than POSITION, are refused.
#[test]
fn animated_morph_targets_that_dont_fit_are_refused() {
    let (mut doc, mut bin) = blinking_triangle(true);
    let short = add_accessor(
        &mut doc,
        &mut bin,
        &f32s(&[9.0, 9.0, 9.0]),
        json!({ "componentType": 5126, "count": 1, "type": "VEC3" }),
    );
    // Even a target no weight is given for is read, as a clip may weigh it.
    doc["meshes"][0]["primitives"][0]["targets"]
        .as_array_mut()
        .expect("targets")
        .push(json!({ "POSITION": short }));
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("of another length"), "{err:?}");

    let (mut doc, bin) = blinking_triangle(true);
    let target = doc["meshes"][0]["primitives"][0]["targets"][0].clone();
    doc["meshes"][0]["primitives"][0]["targets"] = json!(vec![target; 65]);
    let err = load_glb(&doc, &bin).expect_err("refused");
    assert!(err.0.contains("65 morph targets"), "{err:?}");
}

/// Adds a buffer view over `bytes` and returns its index.
fn add_view(doc: &mut Value, bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let views = doc["bufferViews"].as_array_mut().expect("views");
    views.push(json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len() }));
    let view = views.len() - 1;
    bin.extend_from_slice(bytes);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    view
}

/// glTF 2.0 §3.6.2.3: a sparse accessor's indices name the elements its values replace,
/// over the base view's or over zeros when it has none.
#[test]
fn a_sparse_accessor_replaces_the_elements_it_names() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let indices_view = add_view(&mut doc, &mut bin, &[2]);
    let values_view = add_view(&mut doc, &mut bin, &f32s(&[0.0, 2.0, 0.0]));
    doc["accessors"][0]["sparse"] = json!({
        "count": 1,
        "indices": { "bufferView": indices_view, "componentType": 5121 },
        "values": { "bufferView": values_view },
    });
    doc["accessors"][0]["max"] = json!([1, 2, 0]);
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    let p = &model.primitives()[0];
    // The third vertex moved from (0, 1, 0) to (0, 2, 0), y flipped into the scene.
    assert!(p.vertices.iter().any(|v| v.position == [0.0, -2.0, 0.0]));
    assert!(p.vertices.iter().any(|v| v.position == [1.0, 0.0, 0.0]));
    assert!(!p.vertices.iter().any(|v| v.position == [0.0, -1.0, 0.0]));

    // With no base view, the elements it doesn't name are zeros.
    doc["accessors"][0]
        .as_object_mut()
        .expect("an accessor")
        .remove("bufferView");
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    let positions: Vec<_> = model.primitives()[0]
        .vertices
        .iter()
        .map(|v| v.position)
        .collect();
    assert_eq!(
        positions.iter().filter(|p| **p == [0.0, 0.0, 0.0]).count(),
        2
    );
    assert!(positions.contains(&[0.0, -2.0, 0.0]));
}

#[test]
fn a_sparse_accessor_with_bad_indices_is_refused() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let values_view = add_view(&mut doc, &mut bin, &f32s(&[0.0; 12]));
    for (indices, kind, count, says) in [
        // Not increasing.
        (u16s(&[2, 1]), 5123, 2, "increasing"),
        // Past the accessor's count.
        (u16s(&[0, 3]), 5123, 2, "increasing"),
        // A float can't index.
        (f32s(&[0.0]), 5126, 1, "unsigned integer"),
        // More values than the accessor has elements.
        (u16s(&[0, 1, 2, 3]), 5123, 4, "not 1 to its count"),
        // Indices past their view.
        (u16s(&[0]), 5123, 2, "runs past"),
    ] {
        let (mut doc, mut bin) = (doc.clone(), bin.clone());
        let view = add_view(&mut doc, &mut bin, &indices);
        doc["accessors"][0]["sparse"] = json!({
            "count": count,
            "indices": { "bufferView": view, "componentType": kind },
            "values": { "bufferView": values_view },
        });
        let err = load_glb(&doc, &bin).expect_err("refused");
        assert!(err.0.contains(says), "{says}: {err:?}");
    }
}

/// Compressed as it loads (ADR-0269), a texture counts against the memory limit as the
/// blocks it is held in: a colour texture with alpha as BC3 and a normal map as BC5, each
/// a quarter of its RGBA8, so a limit that halves them as RGBA8 keeps them whole.
#[test]
fn compressed_textures_count_as_their_blocks() {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([9, 9, 9, 9]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([{
        "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } },
        "normalTexture": { "index": 0 }
    }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let file = glb(&doc, &bin);
    let raw = ModelLimits {
        compress_textures: false,
        ..ModelLimits::DEFAULT
    };
    let (whole, _) = load_within(&file, &mut Wide, raw).expect("loads");
    let (packed, _) = load_within(&file, &mut Wide, ModelLimits::DEFAULT).expect("loads");
    // One image read two ways: as colour and as a normal map.
    assert_eq!(packed.textures().len(), 2);
    let (colour, normals) = (&packed.textures()[0], &packed.textures()[1]);
    // `Wide`'s texels are 9 in every channel, alpha too.
    assert_eq!(colour.encoding(), TextureEncoding::Bc3);
    assert_eq!(normals.encoding(), TextureEncoding::Bc5);
    assert_eq!(whole.textures()[0].encoding(), TextureEncoding::Rgba8);
    // Level 0 of 64 x 32: 128 blocks of 16 bytes.
    assert_eq!(colour.levels()[0].len(), 128 * 16);
    assert_eq!(normals.levels()[0].len(), 128 * 16);
    assert!(colour.bytes() * 3 < whole.textures()[0].bytes());
    // 8 KiB halves the two RGBA8 textures (about 22 KiB) but holds both compressed.
    let tight = ModelLimits {
        bytes: 8 << 10,
        ..ModelLimits::DEFAULT
    };
    let (_, halved) = load_within(
        &file,
        &mut Wide,
        ModelLimits {
            compress_textures: false,
            ..tight
        },
    )
    .expect("loads, smaller");
    assert!(halved.1 > 0);
    let (kept, halvings) = load_within(&file, &mut Wide, tight).expect("loads");
    assert_eq!(halvings.1, 0, "nothing halved");
    assert_eq!(kept.textures()[0].width(), 64);
}

/// Decodes with the image source's own decoders, as the engine does.
struct Decoders(crate::Limits);

impl Resources for Decoders {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        let decoded = crate::image::decode::decode(bytes, name, &self.0)
            .map_err(|err| LoadError(err.to_string()))?;
        let rgba = decoded.frames.into_iter().next().expect("a frame").0;
        Ok((decoded.width, decoded.height, rgba))
    }
}

/// A `side`-square RGB PNG with detail in it, so it compresses and decodes as a
/// painted texture does: a normal map's bumps, or colour bands with grain.
fn detailed_png(side: u32, seed: u32, normal: bool) -> Vec<u8> {
    let mut texels = Vec::with_capacity((side * side * 3) as usize);
    for y in 0..side {
        for x in 0..side {
            let grain = (x.wrapping_mul(374_761_393)
                ^ y.wrapping_mul(668_265_263)
                ^ seed.wrapping_mul(2_246_822_519))
            .wrapping_mul(3_266_489_917)
                >> 28;
            texels.extend(if normal {
                [(96 + x % 64 + grain) as u8, (96 + y % 64) as u8, 250]
            } else {
                [
                    ((x / 8 + seed) % 256) as u8 ^ grain as u8,
                    (y / 8 % 256) as u8,
                    ((x + y) / 16 % 256) as u8,
                ]
            });
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, side, side);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(&texels).expect("written");
    writer.finish().expect("finished");
    png
}

/// How long a model of 21 textures of 2048 texels a side (6 of them normal maps) takes
/// to load, with its textures compressed and without: the measure behind the loader's
/// threads and tables. Run it in a release build:
/// `cargo test --release -p jstream-sources textured_model_load_time -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check: prints times"]
#[allow(
    clippy::print_stderr,
    reason = "the times are the measurement; --nocapture shows them"
)]
fn textured_model_load_time() {
    const TEXTURES: usize = 21;
    const NORMALS: usize = 6;
    let (mut doc, mut bin) = triangle(json!({}), true);
    let mut images = Vec::new();
    for i in 0..TEXTURES {
        let png = detailed_png(2048, i as u32, i < NORMALS);
        let at = bin.len();
        bin.extend(&png);
        bin.resize(bin.len().next_multiple_of(4), 0);
        let views = doc["bufferViews"].as_array_mut().expect("an array");
        views.push(json!({ "buffer": 0, "byteOffset": at, "byteLength": png.len() }));
        images.push(json!({ "bufferView": views.len() - 1, "mimeType": "image/png" }));
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!(images);
    doc["textures"] = json!(
        (0..TEXTURES)
            .map(|i| json!({ "source": i }))
            .collect::<Vec<_>>()
    );
    // A material for each colour texture, the first six with a normal map.
    let materials: Vec<Value> = (NORMALS..TEXTURES)
        .map(|i| {
            let mut m = json!({ "pbrMetallicRoughness": { "baseColorTexture": { "index": i } } });
            if i - NORMALS < NORMALS {
                m["normalTexture"] = json!({ "index": i - NORMALS });
            }
            m
        })
        .collect();
    let primitive = doc["meshes"][0]["primitives"][0].clone();
    doc["meshes"][0]["primitives"] = json!(
        (0..materials.len())
            .map(|m| {
                let mut p = primitive.clone();
                p["material"] = json!(m);
                p
            })
            .collect::<Vec<_>>()
    );
    doc["materials"] = json!(materials);
    let file = glb(&doc, &bin);
    let roomy = ModelLimits {
        bytes: 4 << 30,
        ..ModelLimits::DEFAULT
    };
    for compress_textures in [false, true] {
        let started = std::time::Instant::now();
        let (model, _) = load_within(
            &file,
            &mut Decoders(crate::Limits::default()),
            ModelLimits {
                compress_textures,
                ..roomy
            },
        )
        .expect("loads");
        let bytes: u64 = model.textures().iter().map(|t| t.bytes()).sum();
        eprintln!(
            "compressed {compress_textures}: {:.2} s, {} textures, {} MiB",
            started.elapsed().as_secs_f64(),
            model.textures().len(),
            bytes >> 20
        );
    }
}

/// Decodes any bytes to a 4x4 picture whose first column is opaque red and the rest
/// transparent green: a transparent texel whose colour isn't the one beside it.
struct Edged;

impl Resources for Edged {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, LoadError> {
        Err(LoadError(format!("no file {uri}")))
    }

    fn decode(&self, _: &[u8], _: &str) -> Result<(u32, u32, Vec<u8>), LoadError> {
        let row = [
            [255, 0, 0, 255],
            [0, 255, 0, 0],
            [0, 255, 0, 0],
            [0, 255, 0, 0],
        ];
        Ok((4, 4, row.concat().repeat(4)))
    }
}

/// A blended or masked material's base colour takes, in each transparent texel, the
/// colour that shows near it, so filtering adds no colour to the edges it shows (and a
/// texture halved to fit weighs each colour by its alpha). An opaque material shows
/// every texel's colour, so its texture keeps the file's, from the same image.
#[test]
fn a_see_through_base_colour_adds_no_colour_to_its_edges() {
    let file = |mode: &str, side: u32| {
        let (mut doc, mut bin) = triangle(json!({}), true);
        let image_at = bin.len();
        bin.extend([1, 2, 3, 4]);
        let views = doc["bufferViews"].as_array_mut().expect("an array");
        views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
        let image_view = views.len() - 1;
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
        doc["textures"] = json!([{ "source": 0 }]);
        doc["materials"] = json!([{
            "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } },
            "alphaMode": mode
        }]);
        doc["meshes"][0]["primitives"][0]["material"] = json!(0);
        let limits = ModelLimits {
            texture_side: side,
            compress_textures: false,
            ..ModelLimits::DEFAULT
        };
        let (model, _) = load_within(&glb(&doc, &bin), &mut Edged, limits).expect("loads");
        model.textures()[0].levels().to_vec()
    };
    let green = |levels: &[Vec<u8>]| {
        levels
            .iter()
            .flat_map(|level| level.chunks_exact(4))
            .any(|texel| texel[1] > 0)
    };
    for mode in ["BLEND", "MASK"] {
        for side in [4096, 2] {
            let levels = file(mode, side);
            assert!(!green(&levels), "{mode} at {side}: {levels:?}");
        }
    }
    // Halved to 2x2, each texel of the left column is half red: red at alpha 127.
    assert_eq!(file("BLEND", 2)[0][..4], [255, 0, 0, 127]);
    let opaque = file("OPAQUE", 4096);
    assert_eq!(
        opaque[0][4..8],
        [0, 255, 0, 0],
        "an opaque material's own colour"
    );
}

/// A file of one image read as two materials' base colour, one opaque and one
/// blended, each on its own primitive.
fn shared_image(byte: u8) -> Vec<u8> {
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([byte; 4]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["textures"] = json!([{ "source": 0 }]);
    doc["materials"] = json!([
        { "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } },
        { "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } }, "alphaMode": "BLEND" }
    ]);
    let primitive = doc["meshes"][0]["primitives"][0].clone();
    let (mut first, mut second) = (primitive.clone(), primitive);
    first["material"] = json!(0);
    second["material"] = json!(1);
    doc["meshes"][0]["primitives"] = json!([first, second]);
    glb(&doc, &bin)
}

/// The model holds an image read opaque and blended once when filling its transparent
/// texels changed nothing, twice when it did; the texture cap counts it once either way.
#[test]
fn an_image_read_opaque_and_blended_is_held_once_when_alike() {
    let limits = |textures: usize| ModelLimits {
        textures,
        compress_textures: false,
        ..ModelLimits::DEFAULT
    };
    let refs = |model: &Model| -> Vec<usize> {
        model
            .materials()
            .iter()
            .map(|m| m.base_color_texture.expect("a texture").texture)
            .collect()
    };
    // Opaque white: nothing to fill, so one texture.
    let (model, _) = load_within(&shared_image(255), &mut Wide, limits(1)).expect("loads");
    assert_eq!(model.textures().len(), 1);
    assert_eq!(refs(&model), [0, 0]);
    // Edged has transparent texels: the blended one is filled, the opaque one not.
    let (model, _) = load_within(&shared_image(1), &mut Edged, limits(1)).expect("loads");
    assert_eq!(model.textures().len(), 2);
    assert_eq!(refs(&model), [0, 1]);
}

/// A texture's sampler wrap modes are read (clamp, mirror, else repeat).
#[test]
fn a_textures_wrap_modes_are_read() {
    use jstream_media::model::Wrap;
    let (mut doc, mut bin) = triangle(json!({}), true);
    let image_at = bin.len();
    bin.extend([9, 9, 9, 255]);
    let views = doc["bufferViews"].as_array_mut().expect("an array");
    views.push(json!({ "buffer": 0, "byteOffset": image_at, "byteLength": 4 }));
    let image_view = views.len() - 1;
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    doc["samplers"] = json!([{ "wrapS": 33071, "wrapT": 33648 }]);
    doc["textures"] = json!([{ "source": 0, "sampler": 0 }, { "source": 0 }]);
    doc["materials"] = json!([{
        "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } },
        "emissiveTexture": { "index": 1 }
    }]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let (model, _) = load_glb(&doc, &bin).expect("loads");
    let m = &model.materials()[0];
    assert_eq!(
        m.base_color_texture.expect("a texture").wrap,
        [Wrap::Clamp, Wrap::Mirror]
    );
    assert_eq!(
        m.emissive_texture.expect("a texture").wrap,
        [Wrap::Repeat; 2]
    );
}
