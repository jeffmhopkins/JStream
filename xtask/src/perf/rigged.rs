//! The rigged and morphed model `perf3d --rigged` shows in place of its built-in shapes
//! (#1986): a tube one unit tall and half a unit across, its rings weighed between two
//! joints, the upper of which bends it back and forth, with one morph target that swells
//! its middle, weighed in and out by the same clip. Every vertex is skinned and morphed
//! in every pass that draws it, which is the cost #1986 step 3 would move into one pass a
//! frame. Written as a binary glTF, the smallest file the loader takes for it.

use serde_json::{Value, json};

/// The clip the model plays, by its name in the file.
pub const CLIP: &str = "flex";
/// The file's name in the run folder.
pub const FILE: &str = "rigged.glb";

/// Rings up the tube, and vertices around each ring.
const RINGS: u32 = 48;
const AROUND: u32 = 48;
/// How far the upper joint turns the tube at the clip's middle, in radians.
const BEND: f32 = 0.7;
/// How far the morph target pushes the middle ring out, in model units.
const SWELL: f32 = 0.12;

/// The model as a `.glb`.
pub fn glb() -> Vec<u8> {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    // Appends `bytes` as a view and an accessor described by `accessor`; returns its index.
    let mut add = |bytes: &[u8], mut accessor: Value| {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend_from_slice(bytes);
        accessor["bufferView"] = json!(views.len() - 1);
        accessors.push(accessor);
        accessors.len() - 1
    };
    let (mut positions, mut normals, mut joints, mut weights, mut swell) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ring in 0..=RINGS {
        // From -0.5 at the bottom to 0.5 at the top.
        let y = ring as f32 / RINGS as f32 - 0.5;
        // The upper joint's share: none below the middle's lower edge, all above its
        // upper one, smooth between.
        let t = ((y + 0.15) / 0.3).clamp(0.0, 1.0);
        let upper = t * t * (3.0 - 2.0 * t);
        let out = SWELL * (1.0 - (y * 2.0).abs()).max(0.0);
        for k in 0..AROUND {
            let a = k as f32 / AROUND as f32 * std::f32::consts::TAU;
            let (s, c) = a.sin_cos();
            positions.extend([0.25 * c, y, 0.25 * s]);
            normals.extend([c, 0.0, s]);
            joints.extend([0u16, 1, 0, 0]);
            weights.extend([1.0 - upper, upper, 0.0, 0.0]);
            swell.extend([out * c, 0.0, out * s]);
        }
    }
    let mut indices = Vec::new();
    for ring in 0..RINGS {
        for k in 0..AROUND {
            let a = ring * AROUND + k;
            let b = ring * AROUND + (k + 1) % AROUND;
            let (c, d) = (a + AROUND, b + AROUND);
            indices.extend([a, c, b, b, c, d].map(|i| i as u16));
        }
    }
    let count = positions.len() / 3;
    let position = add(
        &f32s(&positions),
        json!({"componentType": 5126, "count": count, "type": "VEC3",
               "min": [-0.25, -0.5, -0.25], "max": [0.25, 0.5, 0.25]}),
    );
    let normal = add(
        &f32s(&normals),
        json!({"componentType": 5126, "count": count, "type": "VEC3"}),
    );
    let joint = add(
        &u16s(&joints),
        json!({"componentType": 5123, "count": count, "type": "VEC4"}),
    );
    let weight = add(
        &f32s(&weights),
        json!({"componentType": 5126, "count": count, "type": "VEC4"}),
    );
    let swollen = add(
        &f32s(&swell),
        json!({"componentType": 5126, "count": count, "type": "VEC3",
               "min": [-SWELL, 0.0, -SWELL], "max": [SWELL, 0.0, SWELL]}),
    );
    let index = add(
        &u16s(&indices),
        json!({"componentType": 5123, "count": indices.len(), "type": "SCALAR"}),
    );
    // The joints stand at the bottom and the middle: each's inverse bind matrix moves
    // its rest place back to the origin (column-major).
    let mut inverse = Vec::new();
    for y in [0.5f32, 0.0] {
        let mut m = [0.0f32; 16];
        for i in [0, 5, 10, 15] {
            m[i] = 1.0;
        }
        m[13] = y;
        inverse.extend(m);
    }
    let inverse = add(
        &f32s(&inverse),
        json!({"componentType": 5126, "count": 2, "type": "MAT4"}),
    );
    let times = add(
        &f32s(&[0.0, 1.0, 2.0]),
        json!({"componentType": 5126, "count": 3, "type": "SCALAR", "min": [0.0], "max": [2.0]}),
    );
    let (s, c) = (BEND / 2.0).sin_cos();
    let turns = add(
        &f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, s, c, 0.0, 0.0, 0.0, 1.0]),
        json!({"componentType": 5126, "count": 3, "type": "VEC4"}),
    );
    let swells = add(
        &f32s(&[0.0, 1.0, 0.0]),
        json!({"componentType": 5126, "count": 3, "type": "SCALAR"}),
    );
    let doc = json!({
        "asset": {"version": "2.0", "generator": "jstream xtask perf3d"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [
            {"mesh": 0, "skin": 0},
            {"translation": [0.0, -0.5, 0.0], "children": [2]},
            {"translation": [0.0, 0.5, 0.0]},
        ],
        "skins": [{"joints": [1, 2], "inverseBindMatrices": inverse}],
        "meshes": [{
            "primitives": [{
                "attributes": {"POSITION": position, "NORMAL": normal,
                               "JOINTS_0": joint, "WEIGHTS_0": weight},
                "indices": index,
                "material": 0,
                "targets": [{"POSITION": swollen}],
            }],
            "weights": [0.0],
        }],
        "materials": [{"pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.5}}],
        "animations": [{
            "name": CLIP,
            "samplers": [
                {"input": times, "output": turns},
                {"input": times, "output": swells},
            ],
            "channels": [
                {"sampler": 0, "target": {"node": 2, "path": "rotation"}},
                {"sampler": 1, "target": {"node": 0, "path": "weights"}},
            ],
        }],
        "buffers": [{"byteLength": 0}],
        "bufferViews": views,
        "accessors": accessors,
    });
    let mut doc = doc;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let mut text = serde_json::to_vec(&doc).unwrap_or_default();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

fn f32s(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn u16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    /// The file is a binary glTF whose chunks add up to its length.
    #[test]
    fn the_rigged_model_is_a_whole_glb() {
        let glb = super::glb();
        let word = |at: usize| u32::from_le_bytes(glb[at..at + 4].try_into().expect("4 bytes"));
        assert_eq!(&glb[..4], b"glTF");
        assert_eq!(word(8) as usize, glb.len());
        let text = word(12) as usize;
        assert_eq!(&glb[16..20], b"JSON");
        let doc: serde_json::Value =
            serde_json::from_slice(&glb[20..20 + text]).expect("its JSON parses");
        assert_eq!(doc["animations"][0]["name"], super::CLIP);
        let bin = word(20 + text) as usize;
        assert_eq!(&glb[24 + text..28 + text], b"BIN\0");
        assert_eq!(28 + text + bin, glb.len());
        assert_eq!(doc["buffers"][0]["byteLength"], bin);
        if let Some(path) = std::env::var_os("JSTREAM_DUMP_RIGGED") {
            std::fs::write(path, &glb).expect("dumped");
        }
    }
}
