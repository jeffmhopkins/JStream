//! A glTF 2.0 loader for the `model` source, on `serde_json`, so
//! it adds no dependency.
//!
//! It reads a `.glb` (its JSON chunk and binary chunk) or a `.gltf` whose buffers and
//! images are `data:` URIs or files beside it in the same asset root, and builds a static
//! [`Model`] of the default scene: every mesh instance with its node's world transform
//! baked in, in the scene's axes (glTF's y up becomes y down, and each triangle's winding
//! is swapped to match). A file with skins or animations is rigged instead: its meshes stay
//! in their nodes' or skins' own space, placed by a [`Rig`]'s palette, with its animations
//! as the rig's clips. Morph targets take their default weights, but those of a node an
//! animation moves the weights of, which the rig's clips blend in as they play. Cameras and
//! lights are ignored (each kind logged once); a required extension the loader lacks is an
//! error naming it.
//!
//! Every failure is a [`SourceError::Model`](crate::SourceError) naming the file and
//! said for a person: what is wrong and what to do. A file in another format is named
//! by its first bytes (FBX, OBJ, Blender, USD, STL, PLY, COLLADA, 3DS, a ZIP or an
//! image) with [`READS`]; an empty file, a `.glb` cut short, broken JSON, glTF 1.0, no
//! triangles, a missing required extension, a missing buffer or image file and a URL
//! each say so. A cap error gives the value, the limit and [`cap_hint`]. A file the
//! model names must pass `check_asset_path` as a relative path, so it stays below the
//! model's folder.
//!
//! The [`ModelLimits`](jstream_media::model::ModelLimits) are checked as the model is
//! built, not after: triangles and bytes as each primitive is added, the texture count
//! before any image is decoded, an accessor's count before it is read, a primitive's
//! vertex count before anything is built from it, and at most 100,000 node and
//! primitive instances, so a hierarchy that names the same children many times stops
//! early. Buffers naming the same file share one read, and all buffers together hold at
//! most the memory limit. Textures may take up to four times the memory limit while
//! they are built, the first past it refused, and are then fitted: the largest is
//! halved, dropping its top mip level, until the model fits. With `compress_textures`
//! on, each texture is block compressed once as it loads, and the limit counts the
//! compressed bytes.
//!
//! Images decode, mip and compress after every material is read, on a thread per core,
//! several at once only while those under way (each counted at twice its RGBA size) fit
//! the memory limit; they come out in the file's order, the first error in that order
//! the one reported.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use jstream_media::model::rig::{
    self, Channel, Clip, Interpolation, MorphWeights, Path, Rest, Rig, RigNode, Slot,
};
use jstream_media::model::{
    AlphaMode, MAX_TRIANGLES, MORPH_DELTA_BYTES, Material, Model, ModelLimits, ModelTexture,
    ModelVertex, Morph, Primitive, TextureAlpha, TextureColor, TextureRef, TextureUse, UV_IDENTITY,
    VERTEX_BYTES, Wrap, compute_tangents,
};
use jstream_protocol::{AssetRoot, check_asset_path};
use serde::Deserialize;

/// Extensions the loader understands. Any other the file *requires* is refused.
const SUPPORTED: [&str; 3] = [
    "KHR_materials_unlit",
    "KHR_materials_emissive_strength",
    "KHR_texture_transform",
];

const GLB_MAGIC: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

/// Why a file isn't a model the loader can build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadError(pub(crate) String);

impl LoadError {
    fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }

    /// `what` is `actual`, past `limit`: the cap and the value both named, and what to
    /// do about it.
    fn over_cap(what: &str, actual: impl std::fmt::Display, limit: impl std::fmt::Display) -> Self {
        Self(format!(
            "{what} is {actual}; the limit is {limit}. {}",
            cap_hint()
        ))
    }

    /// The same error, saying which part of the file it was about.
    fn about(self, part: impl std::fmt::Display) -> Self {
        Self(format!("{part}: {}", self.0))
    }
}

/// What to do when a model's textures take more memory than the limit, at
/// `max_side`, the longest side its source's Texture size setting lets them keep: set
/// a smaller one or raise the engine's Model memory, else shrink the textures in the
/// file.
fn texture_hint(max_side: u32) -> String {
    let smaller = [2048, 1024, 512].into_iter().find(|&side| side < max_side);
    match smaller {
        Some(side) => format!(
            "A texture pushed it over: set the source's Texture size to \"At most {side} px\" \
             (or smaller), or raise Settings > 3D rendering > 3D model limits > Model memory, \
             or shrink the textures in the file."
        ),
        None => "A texture pushed it over, even at 512 px: raise Settings > 3D rendering > \
                 3D model limits > Model memory, or shrink or remove textures in the file, or \
                 simplify the model."
            .to_owned(),
    }
}

/// What a cap error tells the reader to do: where the engine's limits are set, else
/// make the model smaller.
pub(crate) fn cap_hint() -> &'static str {
    "Raise the limit in Settings > 3D rendering > 3D model limits, or simplify the model or \
     shrink its textures to bring it under the limit."
}

/// `bytes` in MiB, to one decimal.
fn mib(bytes: u64) -> String {
    crate::source::mib_text(bytes)
}

/// What the formats the loader reads are, for an error about a file that isn't one.
pub(crate) const READS: &str = "The model source reads glTF 2.0 only: a .glb file, or a \
     .gltf file with its .bin and image files beside it. Export or convert the model to \
     .glb (most 3D tools, Blender among them, export glTF 2.0).";

/// What another kind of file is, read from its first bytes, so a model in a format the
/// loader doesn't read says which it is rather than failing as broken glTF.
pub(crate) fn other_format(bytes: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(b"Kaydara FBX Binary") || text.starts_with("; FBX") {
        return Some("an FBX file");
    }
    if starts(b"BLENDER") {
        return Some("a Blender (.blend) file");
    }
    if starts(b"PXR-USDC") || text.starts_with("#usda") {
        return Some("a USD file");
    }
    if starts(b"PK\x03\x04") {
        return Some("a ZIP archive (a .usdz, .3mf or zipped model)");
    }
    if starts(b"\x89PNG") || starts(b"\xFF\xD8\xFF") || starts(b"GIF8") {
        return Some("an image, not a model (an image source shows it)");
    }
    if starts(b"glTF") {
        return None;
    }
    if text.starts_with("ply") {
        return Some("a PLY file");
    }
    if text.starts_with("solid ") || text.starts_with("solid\n") {
        return Some("an STL file");
    }
    if text.starts_with("<?xml") || text.starts_with("<COLLADA") {
        return Some(if text.contains("COLLADA") {
            "a COLLADA (.dae) file"
        } else {
            "an XML file"
        });
    }
    // A 3DS file's main chunk (`MM`) starts with its version chunk (0x0002) or its
    // editor chunk (0x3D3D).
    if starts(b"MM") && bytes.len() > 6 && matches!(bytes[6], 0x02 | 0x3D) {
        return Some("a 3DS file");
    }
    // OBJ is lines of `v`, `vn`, `vt`, `f`, `o`, `g`, `mtllib` and `#` comments.
    if !text.starts_with('{') && !text.starts_with('[') {
        let obj = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .is_some_and(|line| {
                [
                    "v ", "vn ", "vt ", "f ", "o ", "g ", "mtllib ", "usemtl ", "s ",
                ]
                .iter()
                .any(|word| line.starts_with(word))
            });
        if obj {
            return Some("a Wavefront OBJ file");
        }
    }
    None
}

type Result<T> = std::result::Result<T, LoadError>;

/// How the loader gets the files a `.gltf` names: a relative URI, resolved against the
/// file's own folder, read through the asset roots by the caller. Images are decoded on
/// several threads at once, so it is `Sync`.
pub(crate) trait Resources: Sync {
    /// The bytes of the file at `uri`, relative to the model file.
    fn read(&mut self, uri: &str) -> Result<Vec<u8>>;
    /// Decodes a PNG or JPEG into straight RGBA8: width, height and pixels.
    fn decode(&self, bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>)>;
    /// The width and height of the image in `bytes`, read from its header without
    /// decoding it, so [`build_textures`] can tell what decoding it will hold; `None`
    /// when the header can't be read, and the image is decoded while no other is.
    fn size(&self, _bytes: &[u8]) -> Option<(u32, u32)> {
        None
    }
}

/// What the loader ignored, so the caller can log each once: each phrase names what the
/// file holds that isn't drawn, an optional extension by its name.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Ignored(
    pub(crate) BTreeSet<String>,
    /// How many times a texture was halved so the model fits its memory limit.
    pub(crate) u32,
);

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Document {
    #[serde(default)]
    asset: Option<AssetDef>,
    #[serde(default)]
    extensions_used: Vec<String>,
    #[serde(default)]
    extensions_required: Vec<String>,
    #[serde(default)]
    scene: Option<usize>,
    #[serde(default)]
    scenes: Vec<SceneDef>,
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    meshes: Vec<Mesh>,
    #[serde(default)]
    accessors: Vec<Accessor>,
    #[serde(default)]
    buffer_views: Vec<BufferView>,
    #[serde(default)]
    buffers: Vec<Buffer>,
    #[serde(default)]
    materials: Vec<MaterialDef>,
    #[serde(default)]
    textures: Vec<Texture>,
    #[serde(default)]
    samplers: Vec<TextureSampler>,
    #[serde(default)]
    images: Vec<Image>,
    #[serde(default)]
    skins: Vec<SkinDef>,
    #[serde(default)]
    animations: Vec<AnimationDef>,
    #[serde(default)]
    cameras: Vec<serde_json::Value>,
}

/// The file's `asset` block: only its glTF version is read.
#[derive(Deserialize, Default)]
struct AssetDef {
    #[serde(default)]
    version: String,
}

#[derive(Deserialize, Default)]
struct SceneDef {
    #[serde(default)]
    nodes: Vec<usize>,
}

#[derive(Deserialize, Default)]
struct Node {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    children: Vec<usize>,
    #[serde(default)]
    mesh: Option<usize>,
    #[serde(default)]
    matrix: Option<[f64; 16]>,
    #[serde(default)]
    translation: Option<[f64; 3]>,
    #[serde(default)]
    rotation: Option<[f64; 4]>,
    #[serde(default)]
    scale: Option<[f64; 3]>,
    #[serde(default)]
    weights: Option<Vec<f64>>,
    #[serde(default)]
    skin: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SkinDef {
    #[serde(default)]
    joints: Vec<usize>,
    #[serde(default)]
    inverse_bind_matrices: Option<usize>,
}

#[derive(Deserialize, Default)]
struct AnimationDef {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    channels: Vec<ChannelDef>,
    #[serde(default)]
    samplers: Vec<SamplerDef>,
}

#[derive(Deserialize, Default)]
struct ChannelDef {
    sampler: usize,
    target: TargetDef,
}

#[derive(Deserialize, Default)]
struct TargetDef {
    #[serde(default)]
    node: Option<usize>,
    path: String,
}

#[derive(Deserialize, Default)]
struct SamplerDef {
    input: usize,
    output: usize,
    #[serde(default)]
    interpolation: Option<String>,
}

#[derive(Deserialize, Default)]
struct Mesh {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    primitives: Vec<PrimitiveDef>,
    #[serde(default)]
    weights: Option<Vec<f64>>,
}

#[derive(Deserialize, Default)]
struct PrimitiveDef {
    attributes: BTreeMap<String, usize>,
    #[serde(default)]
    indices: Option<usize>,
    #[serde(default)]
    material: Option<usize>,
    #[serde(default = "triangles")]
    mode: u32,
    /// Each morph target's attribute deltas, by attribute name.
    #[serde(default)]
    targets: Vec<BTreeMap<String, usize>>,
}

/// The most morph targets of one primitive with a weight that are blended in at load.
const MAX_WEIGHTED_TARGETS: usize = 64;

fn triangles() -> u32 {
    4
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Accessor {
    #[serde(default)]
    buffer_view: Option<usize>,
    #[serde(default)]
    byte_offset: usize,
    component_type: u32,
    #[serde(default)]
    normalized: bool,
    count: usize,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    sparse: Option<Sparse>,
}

/// A sparse accessor's replaced elements: `count` indices into the accessor, each with
/// its new value (glTF 2.0 §3.6.2.3).
#[derive(Deserialize, Default)]
struct Sparse {
    count: usize,
    indices: SparseIndices,
    values: SparseValues,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SparseIndices {
    buffer_view: usize,
    #[serde(default)]
    byte_offset: usize,
    component_type: u32,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SparseValues {
    buffer_view: usize,
    #[serde(default)]
    byte_offset: usize,
}

/// Where a run of elements lies in a buffer view, and how each is stored.
struct Run {
    view: usize,
    byte_offset: usize,
    /// The view's own stride, if it may have one (a sparse run is tightly packed).
    strided: bool,
    count: usize,
    component_type: u32,
    components: usize,
    normalized: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct BufferView {
    buffer: usize,
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
    #[serde(default)]
    byte_stride: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Buffer {
    #[serde(default)]
    uri: Option<String>,
    byte_length: usize,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct TextureInfo {
    index: usize,
    #[serde(default)]
    tex_coord: usize,
    #[serde(default)]
    scale: Option<f32>,
    #[serde(default)]
    strength: Option<f32>,
    #[serde(default)]
    extensions: TextureInfoExtensions,
}

#[derive(Deserialize, Default)]
struct TextureInfoExtensions {
    #[serde(default, rename = "KHR_texture_transform")]
    transform: Option<TextureTransform>,
}

/// glTF's `KHR_texture_transform`: the texture's coordinates scaled, then rotated, then
/// offset, and maybe read from another set.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextureTransform {
    #[serde(default)]
    offset: [f32; 2],
    #[serde(default)]
    rotation: f32,
    #[serde(default = "unit_scale")]
    scale: [f32; 2],
    #[serde(default)]
    tex_coord: Option<usize>,
}

fn unit_scale() -> [f32; 2] {
    [1.0, 1.0]
}

impl TextureTransform {
    /// As a [`TextureRef::transform`]: `T × R × S`, with the extension's rotation
    /// matrix (counter-clockwise in its v-down coordinates).
    fn matrix(&self) -> [f32; 6] {
        let (sin, cos) = self.rotation.sin_cos();
        let ([ox, oy], [sx, sy]) = (self.offset, self.scale);
        [cos * sx, sin * sy, ox, -sin * sx, cos * sy, oy]
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pbr {
    #[serde(default = "white")]
    base_color_factor: [f32; 4],
    #[serde(default)]
    base_color_texture: Option<TextureInfo>,
    #[serde(default = "one")]
    metallic_factor: f32,
    #[serde(default = "one")]
    roughness_factor: f32,
    #[serde(default)]
    metallic_roughness_texture: Option<TextureInfo>,
}

impl Default for Pbr {
    fn default() -> Self {
        Self {
            base_color_factor: white(),
            base_color_texture: None,
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            metallic_roughness_texture: None,
        }
    }
}

fn white() -> [f32; 4] {
    [1.0; 4]
}

fn one() -> f32 {
    1.0
}

fn half() -> f32 {
    0.5
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MaterialDef {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    pbr_metallic_roughness: Pbr,
    #[serde(default)]
    normal_texture: Option<TextureInfo>,
    #[serde(default)]
    occlusion_texture: Option<TextureInfo>,
    #[serde(default)]
    emissive_texture: Option<TextureInfo>,
    #[serde(default)]
    emissive_factor: [f32; 3],
    #[serde(default)]
    alpha_mode: Option<String>,
    #[serde(default = "half")]
    alpha_cutoff: f32,
    #[serde(default)]
    double_sided: bool,
    #[serde(default)]
    extensions: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize, Default)]
struct Texture {
    #[serde(default)]
    source: Option<usize>,
    #[serde(default)]
    sampler: Option<usize>,
}

/// A texture sampler: only its wrap modes are read. Its filters are left to the
/// renderer, which filters every texture linearly through its mips.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct TextureSampler {
    #[serde(default)]
    wrap_s: Option<u32>,
    #[serde(default)]
    wrap_t: Option<u32>,
}

/// A glTF wrap mode: 33071 clamps to the edge, 33648 mirrors, and 10497 (the default)
/// or any other value repeats.
fn wrap(mode: Option<u32>) -> Wrap {
    match mode {
        Some(33071) => Wrap::Clamp,
        Some(33648) => Wrap::Mirror,
        _ => Wrap::Repeat,
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Image {
    #[serde(default)]
    uri: Option<String>,
    #[serde(default)]
    buffer_view: Option<usize>,
}

/// A `.glb`'s JSON chunk and its binary chunk, if it has one.
type Chunks<'a> = (&'a [u8], Option<&'a [u8]>);

/// Splits a `.glb` into its JSON and binary chunks, or returns `None` for a file that
/// isn't one (so it is read as `.gltf` JSON).
fn split_glb(bytes: &[u8]) -> Result<Option<Chunks<'_>>> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if word(0) != Some(GLB_MAGIC) {
        return Ok(None);
    }
    if let Some(version) = word(4).filter(|&v| v != 2) {
        return Err(LoadError::new(format!(
            "it is a glTF {version}.0 binary file, and only glTF 2.0 is read. Re-export it \
             as glTF 2.0 (.glb)"
        )));
    }
    let declared = word(8).unwrap_or(0) as usize;
    if bytes.len() < 12 || declared > bytes.len() {
        return Err(LoadError::new(format!(
            "the file is cut short: its header says {declared} bytes, but it has {}. It \
             may not have finished copying or downloading",
            bytes.len()
        )));
    }
    let total = declared;
    let mut at = 12;
    let (mut json, mut bin) = (None, None);
    while at + 8 <= total {
        let (Some(length), Some(kind)) = (word(at), word(at + 4)) else {
            break;
        };
        let start = at + 8;
        let end = start
            .checked_add(length as usize)
            .filter(|&end| end <= total)
            .ok_or_else(|| {
                LoadError::new("a chunk runs past the end of the file: it is cut short or corrupt")
            })?;
        match kind {
            CHUNK_JSON if json.is_none() => json = Some(&bytes[start..end]),
            CHUNK_BIN if bin.is_none() => bin = Some(&bytes[start..end]),
            _ => {}
        }
        at = end;
    }
    let json = json.ok_or_else(|| LoadError::new("the .glb has no JSON chunk: it is corrupt"))?;
    Ok(Some((json, bin)))
}

/// The optional extensions the file uses that the loader doesn't read, by name, as one
/// phrase: `KHR_lights_punctual` is the file's lights. `None` when it reads them all.
fn unread_extensions(used: &[String]) -> Option<String> {
    let mut lights = false;
    let mut names: Vec<&str> = Vec::new();
    for ext in used {
        if ext == "KHR_lights_punctual" {
            lights = true;
        } else if !SUPPORTED.contains(&ext.as_str()) && !names.contains(&ext.as_str()) {
            names.push(ext);
        }
    }
    // Plural either way, as the source's warning reads "The file's … are not drawn".
    let extensions =
        (!names.is_empty()).then(|| format!("optional extensions ({})", names.join(", ")));
    match (lights, extensions) {
        (false, None) => None,
        (true, None) => Some("lights (KHR_lights_punctual)".to_owned()),
        (false, Some(extensions)) => Some(extensions),
        (true, Some(extensions)) => Some(format!("lights (KHR_lights_punctual) and {extensions}")),
    }
}

/// Builds a model from the bytes of a `.glb` or `.gltf` file.
#[cfg(test)]
pub(crate) fn load(bytes: &[u8], resources: &mut dyn Resources) -> Result<(Model, Ignored)> {
    load_within(bytes, resources, ModelLimits::DEFAULT)
}

/// [`load`], refusing a model past `limits` and halving each texture until neither side
/// is past `limits.texture_side` (each held to its ceiling), as the engine's settings
/// and the source's `texture_size` ask.
pub(crate) fn load_within(
    bytes: &[u8],
    resources: &mut dyn Resources,
    limits: ModelLimits,
) -> Result<(Model, Ignored)> {
    let limits = limits.capped();
    if bytes.is_empty() {
        return Err(LoadError::new("the file is empty"));
    }
    if let Some(format) = other_format(bytes) {
        return Err(LoadError::new(format!("it is {format}, not glTF. {READS}")));
    }
    let (json, bin) = match split_glb(bytes)? {
        Some((json, bin)) => (json, bin),
        None => (bytes, None),
    };
    let doc: Document = serde_json::from_slice(json).map_err(|err| {
        if json.trim_ascii_start().first() == Some(&b'{') {
            LoadError::new(format!(
                "its glTF JSON is broken ({err}): the file is corrupt or cut short"
            ))
        } else {
            LoadError::new(format!(
                "it is neither a .glb nor .gltf JSON, so it is another kind of file or \
                 corrupt. {READS}"
            ))
        }
    })?;
    if let Some(version) = doc.asset.as_ref().map(|a| a.version.as_str())
        && !version.is_empty()
        && !version.starts_with("2.")
    {
        return Err(LoadError::new(format!(
            "it is glTF {version}, and only glTF 2.0 is read. Re-export it as glTF 2.0 (.glb)"
        )));
    }
    let missing: Vec<&str> = doc
        .extensions_required
        .iter()
        .map(String::as_str)
        .filter(|ext| !SUPPORTED.contains(ext))
        .collect();
    if !missing.is_empty() {
        return Err(LoadError::new(format!(
            "it requires the glTF {} {}, which JStream can't read (it reads {}). \
             Export it again without {}",
            if missing.len() == 1 {
                "extension"
            } else {
                "extensions"
            },
            missing.join(", "),
            SUPPORTED.join(" and "),
            if missing.len() == 1 { "it" } else { "them" },
        )));
    }
    let mut ignored = Ignored::default();
    if !doc.cameras.is_empty() {
        ignored.0.insert("cameras".into());
    }
    if let Some(unread) = unread_extensions(&doc.extensions_used) {
        ignored.0.insert(unread);
    }
    let buffers = load_buffers(&doc, bin, resources, limits.bytes)?;
    let roots = roots(&doc)?;
    // A file with skins or animations is rigged, when its scene
    // is a tree small enough for a rig.
    let rig = if doc.skins.is_empty() && doc.animations.is_empty() {
        None
    } else {
        let mut tree = tree(&doc, &roots);
        if let Some(tree) = &mut tree {
            // The nodes whose morph weights a clip moves.
            tree.animated = doc
                .animations
                .iter()
                .flat_map(|a| &a.channels)
                .filter(|c| c.target.path == "weights")
                .filter_map(|c| c.target.node)
                .collect();
        }
        if tree.is_none() {
            ignored
                .0
                .insert("skins and animations of a scene too large or not a tree".into());
        }
        tree
    };
    let mut builder = Builder {
        doc: &doc,
        buffers: &buffers,
        resources,
        textures: Vec::new(),
        texture_of: BTreeMap::new(),
        limits,
        materials: BTreeMap::new(),
        material_list: Vec::new(),
        primitives: Vec::new(),
        ignored: &mut ignored,
        triangles: 0,
        bytes: 0,
        visits: 0,
        rig,
    };
    for root in roots {
        builder.node(root, IDENTITY, 0)?;
    }
    let rig = match builder.rig.take() {
        Some(tree) => Some(Arc::new(builder.finish_rig(tree)?)),
        None => None,
    };
    let Builder {
        textures,
        material_list,
        primitives,
        bytes,
        resources,
        ..
    } = builder;
    let images: Vec<usize> = textures.iter().map(|p| p.image).collect();
    let textures = build_textures(textures, &buffers, &*resources, &limits)?;
    let (mut textures, material_list) = merge_alike(textures, &images, material_list);
    ignored.1 = fit_textures(
        &mut textures,
        limits.bytes.saturating_sub(bytes),
        limits.bytes,
    )?;
    let model =
        Model::rigged(primitives, material_list, textures, rig).map_err(|err| match err {
            jstream_media::model::ModelError::Empty => LoadError::new(
                "it has no triangles to draw: its scene has no meshes, or only points and lines",
            ),
            jstream_media::model::ModelError::TooLarge { what, got, limit } => {
                LoadError::over_cap(&format!("its count of {what}"), got, limit)
            }
            other => LoadError::new(format!("it is not a valid model: {other}")),
        })?;
    Ok((model, ignored))
}

/// Keeps one of the textures built from the same image that came out the same (a base
/// colour read both opaque and blended whose image has no transparent texel to fill),
/// and points `materials` at it, so the model holds and counts it once.
fn merge_alike(
    built: Vec<ModelTexture>,
    images: &[usize],
    mut materials: Vec<Material>,
) -> (Vec<ModelTexture>, Vec<Material>) {
    let mut kept: Vec<ModelTexture> = Vec::with_capacity(built.len());
    let mut kept_images: Vec<usize> = Vec::with_capacity(built.len());
    let mut to = Vec::with_capacity(built.len());
    for (texture, &image) in built.into_iter().zip(images) {
        let same = kept
            .iter()
            .zip(&kept_images)
            .position(|(k, &i)| i == image && *k == texture);
        to.push(same.unwrap_or_else(|| {
            kept.push(texture);
            kept_images.push(image);
            kept.len() - 1
        }));
    }
    for m in &mut materials {
        for slot in [
            &mut m.base_color_texture,
            &mut m.metallic_roughness_texture,
            &mut m.normal_texture,
            &mut m.occlusion_texture,
            &mut m.emissive_texture,
        ]
        .into_iter()
        .flatten()
        {
            slot.texture = to[slot.texture];
        }
    }
    (kept, materials)
}

/// The default scene's root nodes.
fn roots(doc: &Document) -> Result<Vec<usize>> {
    Ok(
        match doc
            .scene
            .or(if doc.scenes.is_empty() { None } else { Some(0) })
        {
            Some(scene) => doc
                .scenes
                .get(scene)
                .ok_or_else(|| LoadError::new(format!("the default scene {scene} doesn't exist")))?
                .nodes
                .clone(),
            // No scene: every node no other node names as a child.
            None => {
                let children: BTreeSet<usize> =
                    doc.nodes.iter().flat_map(|n| n.children.clone()).collect();
                (0..doc.nodes.len())
                    .filter(|i| !children.contains(i))
                    .collect()
            }
        },
    )
}

/// A rig being built: the scene's nodes, parents first, and the palette slots handed
/// out so far.
struct Tree {
    nodes: Vec<RigNode>,
    /// Each glTF node's place in `nodes`, for those in the scene.
    rig_of: Vec<Option<usize>>,
    slots: Vec<Slot>,
    /// The slot of each mesh node that isn't skinned, by its glTF index.
    node_slot: BTreeMap<usize, u16>,
    /// The first slot of each skin's joints, by the skin's index.
    skin_base: BTreeMap<usize, u16>,
    /// The glTF nodes an animation moves the morph weights of.
    animated: BTreeSet<usize>,
    /// The weight sets handed out so far, one for each of those nodes that draws a mesh
    /// with morph targets.
    morphs: Vec<MorphWeights>,
}

/// The scene's nodes as a rig's tree, parents first: `None` when a node is reached
/// twice (the scene isn't a tree), it holds a node that doesn't exist, or it has more
/// nodes than a rig may.
fn tree(doc: &Document, roots: &[usize]) -> Option<Tree> {
    let mut nodes = Vec::new();
    let mut rig_of = vec![None; doc.nodes.len()];
    let mut stack: Vec<(usize, Option<usize>, usize)> =
        roots.iter().rev().map(|&r| (r, None, 0)).collect();
    while let Some((index, parent, depth)) = stack.pop() {
        let node = doc.nodes.get(index)?;
        if rig_of[index].is_some() || depth > MAX_DEPTH || nodes.len() >= rig::MAX_NODES {
            return None;
        }
        let here = nodes.len();
        rig_of[index] = Some(here);
        let rest = match node.matrix {
            Some(m) => Rest::Matrix(m),
            None => Rest::Trs {
                translation: node.translation.unwrap_or([0.0; 3]),
                rotation: node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
                scale: node.scale.unwrap_or([1.0; 3]),
            },
        };
        nodes.push(RigNode { parent, rest });
        for &child in node.children.iter().rev() {
            stack.push((child, Some(here), depth + 1));
        }
    }
    Some(Tree {
        nodes,
        rig_of,
        slots: Vec::new(),
        node_slot: BTreeMap::new(),
        skin_base: BTreeMap::new(),
        animated: BTreeSet::new(),
        morphs: Vec::new(),
    })
}

/// Where a mesh's vertices are kept.
#[derive(Clone, Copy)]
enum Placed {
    /// In the model's space, its node's world transform baked in.
    Baked,
    /// In its node's own space, placed by the node's palette slot.
    Rigid(u16),
    /// In its skin's bind space, placed by the joints' slots from this one on.
    Skinned { base: u16, joints: usize },
}

/// Reads every buffer once: two entries that name the same file share its bytes, and all
/// of them together may hold no more than a model may, so a short list can't
/// read one big file over and over.
fn load_buffers(
    doc: &Document,
    bin: Option<&[u8]>,
    resources: &mut dyn Resources,
    max_bytes: u64,
) -> Result<Vec<Rc<[u8]>>> {
    let mut out: Vec<Rc<[u8]>> = Vec::with_capacity(doc.buffers.len());
    // Keyed by the decoded name, so `a.bin` and `%61.bin` are one read.
    let mut read: BTreeMap<String, Rc<[u8]>> = BTreeMap::new();
    let mut total: u64 = 0;
    let mut count = |bytes: &[u8]| {
        total = total.saturating_add(bytes.len() as u64);
        if total > max_bytes {
            return Err(LoadError::over_cap(
                "the size of the model's buffers",
                format!("at least {}", mib(total)),
                mib(max_bytes),
            ));
        }
        Ok(())
    };
    for (index, buffer) in doc.buffers.iter().enumerate() {
        let bytes: Rc<[u8]> = match &buffer.uri {
            Some(uri) => {
                let key = if uri.starts_with("data:") {
                    uri.clone()
                } else {
                    percent_decode(uri)
                };
                match read.get(&key) {
                    Some(bytes) => Rc::clone(bytes),
                    None => {
                        let bytes: Rc<[u8]> = read_uri(uri, resources)
                            .map_err(|err| err.about(format_args!("buffer {index} (`{uri}`)")))?
                            .into();
                        count(&bytes)?;
                        read.insert(key, Rc::clone(&bytes));
                        bytes
                    }
                }
            }
            None if index == 0 => {
                let bytes: Rc<[u8]> = bin
                    .ok_or_else(|| {
                        LoadError::new(
                            "buffer 0 has no URI and the file no binary chunk: it is corrupt",
                        )
                    })?
                    .into();
                // The `.glb`'s own binary chunk counts toward the total too.
                count(&bytes)?;
                bytes
            }
            None => return Err(LoadError::new(format!("buffer {index} has no URI"))),
        };
        if bytes.len() < buffer.byte_length {
            return Err(LoadError::new(format!(
                "buffer {index} has {} bytes, fewer than its byteLength of {}: it is cut \
                 short, or not the file this model was saved with",
                bytes.len(),
                buffer.byte_length
            )));
        }
        out.push(bytes);
    }
    Ok(out)
}

fn read_uri(uri: &str, resources: &mut dyn Resources) -> Result<Vec<u8>> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (header, payload) = data
            .split_once(',')
            .ok_or_else(|| LoadError::new("a data URI has no comma"))?;
        if !header.ends_with(";base64") {
            return Err(LoadError::new("a data URI is not base64"));
        }
        return base64(payload).ok_or_else(|| LoadError::new("a data URI's base64 is not valid"));
    }
    if uri.contains("://") {
        return Err(LoadError::new(format!(
            "`{uri}` is not a file beside the model"
        )));
    }
    let path = percent_decode(uri);
    // A file the model names is relative to it and stays below its folder: no `..`, no
    // absolute or drive path, no `:` and no device name, whatever root the model is in.
    check_asset_path(AssetRoot::Collection, &path).map_err(|reason| {
        LoadError::new(format!("`{uri}` is not a file beside the model: {reason}"))
    })?;
    resources.read(&path)
}

fn percent_decode(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = uri.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Standard base64, padding optional, whitespace skipped.
fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        if c == b'=' {
            break;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A column-major 4x4 matrix, as glTF stores them.
type Mat4 = [f64; 16];

const IDENTITY: Mat4 = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    std::array::from_fn(|i| {
        let (c, r) = (i / 4, i % 4);
        (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum()
    })
}

const UNIT: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

fn local(node: &Node) -> Mat4 {
    if let Some(m) = node.matrix {
        return m;
    }
    let [tx, ty, tz] = node.translation.unwrap_or([0.0; 3]);
    let [x, y, z, w] = node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let [sx, sy, sz] = node.scale.unwrap_or([1.0; 3]);
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
    ];
    [
        r[0] * sx,
        r[1] * sx,
        r[2] * sx,
        0.0,
        r[3] * sy,
        r[4] * sy,
        r[5] * sy,
        0.0,
        r[6] * sz,
        r[7] * sz,
        r[8] * sz,
        0.0,
        tx,
        ty,
        tz,
        1.0,
    ]
}

fn point(m: &Mat4, p: [f32; 3]) -> [f64; 3] {
    let p = p.map(f64::from);
    std::array::from_fn(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r])
}

fn direction(m: &[f64; 9], v: [f32; 3]) -> [f64; 3] {
    let v = v.map(f64::from);
    std::array::from_fn(|r| m[r] * v[0] + m[3 + r] * v[1] + m[6 + r] * v[2])
}

fn linear(m: &Mat4) -> [f64; 9] {
    [m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]]
}

fn determinant(m: &[f64; 9]) -> f64 {
    m[0] * (m[4] * m[8] - m[7] * m[5]) - m[3] * (m[1] * m[8] - m[7] * m[2])
        + m[6] * (m[1] * m[5] - m[4] * m[2])
}

/// The inverse transpose of a 3x3 (column-major), for normals; the identity when it is
/// singular.
fn normal_matrix(m: &[f64; 9]) -> [f64; 9] {
    let det = determinant(m);
    if det.abs() < 1e-300 || !det.is_finite() {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    }
    let a = |r: usize, c: usize| m[c * 3 + r];
    // cofactor(r, c) / det, stored column-major: element (r, c) of the inverse transpose.
    let cof = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        a(r1, c1) * a(r2, c2) - a(r1, c2) * a(r2, c1)
    };
    std::array::from_fn(|i| {
        let (c, r) = (i / 3, i % 3);
        cof(r, c) / det
    })
}

fn normalize(v: [f64; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length < 1e-30 || !length.is_finite() {
        return [0.0, 0.0, 1.0];
    }
    v.map(|c| (c / length) as f32)
}

/// glTF's y up to the scene's y down.
fn flip(v: [f32; 3]) -> [f32; 3] {
    [v[0], -v[1], v[2]]
}

struct Builder<'a> {
    doc: &'a Document,
    buffers: &'a [Rc<[u8]>],
    resources: &'a mut dyn Resources,
    /// The textures the materials read, built once every material is read
    /// ([`build_textures`]).
    textures: Vec<Pending>,
    /// Each image already named, by its index and how it is read.
    texture_of: BTreeMap<(usize, Role), usize>,
    /// How large a model it builds; the longest side a texture keeps: one longer is
    /// halved until it fits.
    limits: ModelLimits,
    /// Each glTF material already built (`None` for the default material).
    materials: BTreeMap<Option<usize>, usize>,
    material_list: Vec<Material>,
    primitives: Vec<Primitive>,
    ignored: &'a mut Ignored,
    /// What the model holds so far, checked against the model caps as it grows, so a
    /// file that would pass them only after building something huge is stopped early.
    triangles: usize,
    /// The bytes of its vertices and indices so far, which must fit the memory limit.
    bytes: u64,
    /// Node instances visited: a hierarchy that names the same children many times fans
    /// out, and every instance of every mesh costs time even when it adds nothing.
    visits: usize,
    /// The rig, for a file with skins or animations.
    rig: Option<Tree>,
}

/// The most node and primitive instances a scene may expand to.
const MAX_NODE_VISITS: usize = 100_000;

/// The most elements an accessor may hold: a list of the most triangles a model may have,
/// with room for a strip's two leading indices.
const MAX_ACCESSOR_COUNT: usize = 3 * MAX_TRIANGLES + 2;

/// How deep a node hierarchy may go: a cycle in a malformed file stops here.
const MAX_DEPTH: usize = 64;

impl Builder<'_> {
    /// Refuses a model past its memory limit.
    fn check_bytes(&self) -> Result<()> {
        if self.bytes > self.limits.bytes {
            return Err(LoadError::over_cap(
                "the memory the model takes",
                format!("at least {}", mib(self.bytes)),
                mib(self.limits.bytes),
            ));
        }
        Ok(())
    }

    fn node(&mut self, index: usize, parent: Mat4, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(LoadError::new(
                "the node hierarchy is deeper than 64, or has a cycle",
            ));
        }
        self.visit()?;
        let node = self
            .doc
            .nodes
            .get(index)
            .ok_or_else(|| LoadError::new(format!("node {index} doesn't exist")))?;
        let world = multiply(&parent, &local(node));
        if let Some(mesh) = node.mesh {
            let placed = self.placed(index, node.skin)?;
            let name = node.name.clone();
            let weights = node.weights.clone();
            let morph = self.morph_set(index, mesh, weights.as_deref())?;
            self.mesh(mesh, &world, placed, name, (weights, morph))?;
        }
        for &child in &node.children {
            self.node(child, world, depth + 1)?;
        }
        Ok(())
    }

    /// Counts one more node or primitive instance, and stops a scene that expands past
    /// [`MAX_NODE_VISITS`] of them, even when each adds nothing.
    fn visit(&mut self) -> Result<()> {
        self.visits += 1;
        if self.visits > MAX_NODE_VISITS {
            return Err(LoadError::new(format!(
                "the scene expands to more than {MAX_NODE_VISITS} node and primitive instances"
            )));
        }
        Ok(())
    }

    /// Where the mesh of node `index`, maybe skinned by `skin`, keeps its vertices,
    /// handing out its palette slots the first time.
    fn placed(&mut self, index: usize, skin: Option<usize>) -> Result<Placed> {
        let Some(tree) = self.rig.as_mut() else {
            if skin.is_some() {
                self.ignored.0.insert("skins".into());
            }
            return Ok(Placed::Baked);
        };
        let too_many = || {
            LoadError::new(format!(
                "the model's rig needs more than {} palette slots",
                rig::MAX_SLOTS
            ))
        };
        if let Some(skin) = skin {
            let def = self
                .doc
                .skins
                .get(skin)
                .ok_or_else(|| LoadError::new(format!("skin {skin} doesn't exist")))?;
            if def.joints.len() > rig::MAX_JOINTS {
                return Err(LoadError::new(format!(
                    "skin {skin} has {} joints, more than the {} a skin may have",
                    def.joints.len(),
                    rig::MAX_JOINTS
                )));
            }
            if let Some(&base) = tree.skin_base.get(&skin) {
                return Ok(Placed::Skinned {
                    base,
                    joints: def.joints.len(),
                });
            }
            let inverse = match def.inverse_bind_matrices {
                Some(accessor) => {
                    let values = self.read(accessor, 16, false)?;
                    if values.len() < def.joints.len() * 16 || values.iter().any(|v| !v.is_finite())
                    {
                        return Err(LoadError::new(format!(
                            "skin {skin}'s inverse bind matrices don't match its joints"
                        )));
                    }
                    values
                }
                None => IDENTITY.repeat(def.joints.len()),
            };
            let tree = self.rig.as_mut().expect("a rig");
            let base = u16::try_from(tree.slots.len()).map_err(|_| too_many())?;
            for (j, &joint) in def.joints.iter().enumerate() {
                let node = tree.rig_of.get(joint).copied().flatten().ok_or_else(|| {
                    LoadError::new(format!(
                        "skin {skin} names node {joint}, which isn't in the scene"
                    ))
                })?;
                tree.slots.push(Slot {
                    node,
                    inverse_bind: std::array::from_fn(|i| inverse[j * 16 + i]),
                });
            }
            if tree.slots.len() > rig::MAX_SLOTS {
                return Err(too_many());
            }
            tree.skin_base.insert(skin, base);
            return Ok(Placed::Skinned {
                base,
                joints: def.joints.len(),
            });
        }
        if let Some(&slot) = tree.node_slot.get(&index) {
            return Ok(Placed::Rigid(slot));
        }
        let node = tree.rig_of[index].expect("a node in the scene's tree");
        let slot = u16::try_from(tree.slots.len()).map_err(|_| too_many())?;
        if usize::from(slot) >= rig::MAX_SLOTS {
            return Err(too_many());
        }
        tree.slots.push(Slot {
            node,
            inverse_bind: IDENTITY,
        });
        tree.node_slot.insert(index, slot);
        Ok(Placed::Rigid(slot))
    }

    /// The weight set node `index`, drawing mesh `mesh` with its own `weights` if it
    /// has them, has for its morph targets, handed out now: its index and
    /// how many targets it weighs. `None` when no animation moves the node's weights,
    /// the file isn't rigged, or the mesh has no targets: its targets then take their
    /// default weights at load.
    fn morph_set(
        &mut self,
        index: usize,
        mesh: usize,
        weights: Option<&[f64]>,
    ) -> Result<Option<(usize, usize)>> {
        let Some(tree) = &mut self.rig else {
            return Ok(None);
        };
        let (true, Some(node), Some(m)) = (
            tree.animated.contains(&index),
            tree.rig_of.get(index).copied().flatten(),
            self.doc.meshes.get(mesh),
        ) else {
            return Ok(None);
        };
        let targets = m
            .primitives
            .iter()
            .map(|p| p.targets.len())
            .max()
            .unwrap_or(0);
        if targets == 0 {
            return Ok(None);
        }
        if targets > rig::MAX_MORPH_TARGETS {
            return Err(LoadError::new(format!(
                "mesh {mesh} has {targets} morph targets an animation moves, more than the {} a model may",
                rig::MAX_MORPH_TARGETS
            )));
        }
        let given = weights.or(m.weights.as_deref()).unwrap_or(&[]);
        if given.iter().any(|w| !w.is_finite()) {
            return Err(LoadError::new(format!(
                "mesh {mesh} has a morph weight that isn't finite"
            )));
        }
        // A target past the weights given weighs nothing at rest.
        let rest = (0..targets)
            .map(|t| given.get(t).map_or(0.0, |&w| w as f32))
            .collect();
        tree.morphs.push(MorphWeights { node, rest });
        Ok(Some((tree.morphs.len() - 1, targets)))
    }

    /// The rig, with the file's animations as its clips.
    fn finish_rig(&mut self, tree: Tree) -> Result<Rig> {
        let mut clips = Vec::new();
        for (a, animation) in self.doc.animations.iter().enumerate() {
            let mut channels = Vec::new();
            for c in &animation.channels {
                let path = match c.target.path.as_str() {
                    "translation" => Path::Translation,
                    "rotation" => Path::Rotation,
                    "scale" => Path::Scale,
                    "weights" => Path::Weights,
                    _ => continue,
                };
                // A channel on a node outside the scene moves nothing drawn.
                let Some(node) = c
                    .target
                    .node
                    .and_then(|n| tree.rig_of.get(n).copied().flatten())
                else {
                    continue;
                };
                // Weights of a node that draws no morph targets move nothing.
                if path == Path::Weights && !tree.morphs.iter().any(|m| m.node == node) {
                    continue;
                }
                let sampler = animation.samplers.get(c.sampler).ok_or_else(|| {
                    LoadError::new(format!(
                        "animation {a} names sampler {} it doesn't have",
                        c.sampler
                    ))
                })?;
                let interpolation = match sampler.interpolation.as_deref() {
                    None | Some("LINEAR") => Interpolation::Linear,
                    Some("STEP") => Interpolation::Step,
                    Some("CUBICSPLINE") => Interpolation::CubicSpline,
                    Some(other) => {
                        return Err(LoadError::new(format!(
                            "animation {a} has the interpolation {other}"
                        )));
                    }
                };
                // A weights key holds one value a target, which the rig checks.
                let width = match path {
                    Path::Rotation => 4,
                    Path::Weights => 1,
                    _ => 3,
                };
                channels.push(Channel {
                    node,
                    path,
                    interpolation,
                    times: self.floats(sampler.input, 1)?,
                    values: self.floats(sampler.output, width)?,
                });
            }
            clips.push(Clip {
                name: animation
                    .name
                    .clone()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| format!("animation {a}")),
                channels,
                duration: 0.0,
            });
        }
        Rig::with_morphs(tree.nodes, tree.slots, tree.morphs, clips)
            .map_err(|err| LoadError::new(err.to_string()))
    }

    /// Adds the primitives of mesh `index`, drawn for the node named `node` with that
    /// node's morph `weights`, if it has its own, or with its weight set `morph` (its
    /// index and target count) when a clip moves them.
    fn mesh(
        &mut self,
        index: usize,
        world: &Mat4,
        placed: Placed,
        node: Option<String>,
        (weights, morph): (Option<Vec<f64>>, Option<(usize, usize)>),
    ) -> Result<()> {
        let mesh = self
            .doc
            .meshes
            .get(index)
            .ok_or_else(|| LoadError::new(format!("mesh {index} doesn't exist")))?;
        // What a live texture can name its primitives by.
        let names: Vec<String> = node
            .into_iter()
            .chain(mesh.name.clone())
            .filter(|name| !name.is_empty())
            .collect();
        let linear = linear(world);
        let normals = normal_matrix(&linear);
        // A mirroring transform turns triangles inside out; swap them back. A skin's
        // joints place its mesh, not its node.
        let mirrored = !matches!(placed, Placed::Skinned { .. }) && determinant(&linear) < 0.0;
        for p in &mesh.primitives {
            self.visit()?;
            let order: Vec<u32> = match p.mode {
                4..=6 => {
                    let count = self.accessor_count(p.attributes.get("POSITION"))?;
                    // Refuse a vertex count past the caps before anything is built from it.
                    let bytes = (count as u64).saturating_mul(VERTEX_BYTES);
                    if count > MAX_ACCESSOR_COUNT {
                        return Err(LoadError::over_cap(
                            &format!("the vertex count of a primitive of mesh {index}"),
                            count,
                            MAX_ACCESSOR_COUNT,
                        ));
                    }
                    if self.bytes.saturating_add(bytes) > self.limits.bytes {
                        return Err(LoadError::over_cap(
                            "the memory the model takes",
                            format!("at least {}", mib(self.bytes.saturating_add(bytes))),
                            mib(self.limits.bytes),
                        ));
                    }
                    let raw = match p.indices {
                        Some(i) => self.indices(i)?,
                        None => (0..count as u32).collect(),
                    };
                    triangulate(&raw, p.mode)
                }
                _ => {
                    self.ignored.0.insert("points and lines".into());
                    continue;
                }
            };
            if order.is_empty() {
                // Nothing to draw.
                continue;
            }
            let mut positions = self.floats(
                *p.attributes.get("POSITION").ok_or_else(|| {
                    LoadError::new(format!("a primitive of mesh {index} has no POSITION"))
                })?,
                3,
            )?;
            let count = positions.len() / 3;
            let mut normal_data = match p.attributes.get("NORMAL") {
                Some(&a) => Some(self.floats(a, 3)?),
                None => None,
            };
            let mut tangent_data = match p.attributes.get("TANGENT") {
                Some(&a) => Some(self.floats(a, 4)?),
                None => None,
            };
            // Animated weights keep the targets apart, for the clip to blend in;
            // else the node's weights, else the mesh's, are blended in now,
            // and none weighs nothing.
            let deltas = match morph {
                Some((_, targets)) => Some(self.morph_deltas(index, &p.targets, targets, count)?),
                None => {
                    let weights = weights
                        .as_deref()
                        .or(mesh.weights.as_deref())
                        .unwrap_or(&[]);
                    self.morph(
                        index,
                        &p.targets,
                        weights,
                        (&mut positions, &mut normal_data, &mut tangent_data),
                    )?;
                    None
                }
            };
            let uv_data = match p.attributes.get("TEXCOORD_0") {
                Some(&a) => Some(self.floats(a, 2)?),
                None => None,
            };
            let uv1_data = match p.attributes.get("TEXCOORD_1") {
                Some(&a) => Some(self.floats(a, 2)?),
                None => None,
            };
            let color_data = match p.attributes.get("COLOR_0") {
                Some(&a) => Some(self.colors(a)?),
                None => None,
            };
            let skin = match placed {
                Placed::Skinned { base, joints } => {
                    let (Some(&j), Some(&w)) =
                        (p.attributes.get("JOINTS_0"), p.attributes.get("WEIGHTS_0"))
                    else {
                        return Err(LoadError::new(format!(
                            "a skinned primitive of mesh {index} has no JOINTS_0 or WEIGHTS_0"
                        )));
                    };
                    let names = self.read(j, 4, false)?;
                    let weights = self.floats(w, 4)?;
                    if names.len() != count * 4 || weights.len() != count * 4 {
                        return Err(LoadError::new(format!(
                            "a primitive of mesh {index} has a JOINTS_0 or WEIGHTS_0 of another length than its POSITION"
                        )));
                    }
                    if let Some(bad) = names.iter().find(|&&n| n < 0.0 || n as usize >= joints) {
                        return Err(LoadError::new(format!(
                            "a primitive of mesh {index} names joint {bad} of its skin's {joints}"
                        )));
                    }
                    Some((base, names, weights))
                }
                _ => None,
            };
            // Every attribute has one element per vertex.
            for (name, data, n) in [
                ("NORMAL", &normal_data, 3),
                ("TANGENT", &tangent_data, 4),
                ("TEXCOORD_0", &uv_data, 2),
                ("TEXCOORD_1", &uv1_data, 2),
                ("COLOR_0", &color_data, 4),
            ] {
                if data.as_ref().is_some_and(|d| d.len() != count * n) {
                    return Err(LoadError::new(format!(
                        "a primitive of mesh {index} has a {name} of another length than its POSITION"
                    )));
                }
            }
            let triangles = order.len() / 3;
            // Flat normals give each corner its own vertex, so count the larger.
            let vertices = count.max(order.len());
            let targets = morph.map_or(0, |(_, t)| t) as u64;
            let bytes = vertices as u64 * VERTEX_BYTES
                + order.len() as u64 * 4
                + vertices as u64 * targets * MORPH_DELTA_BYTES;
            self.triangles = self.triangles.saturating_add(triangles);
            self.bytes = self.bytes.saturating_add(bytes);
            if self.triangles > self.limits.triangles {
                return Err(LoadError::over_cap(
                    "the model's triangle count",
                    format!("at least {}", self.triangles),
                    self.limits.triangles,
                ));
            }
            self.check_bytes()?;
            if order.iter().any(|&i| i as usize >= count) {
                return Err(LoadError::new(format!(
                    "a primitive of mesh {index} names a vertex it doesn't have"
                )));
            }
            let mut vertices: Vec<ModelVertex> = (0..count)
                .map(|i| {
                    fn at(data: &[f32], i: usize, n: usize) -> &[f32] {
                        &data[i * n..i * n + n]
                    }
                    let raw = [positions[i * 3], positions[i * 3 + 1], positions[i * 3 + 2]];
                    // A rigged mesh keeps its own space: its palette slots place it.
                    let (pos, normals, linear, mirrored) = match placed {
                        Placed::Baked => (point(world, raw), normals, linear, mirrored),
                        _ => (raw.map(f64::from), UNIT, UNIT, false),
                    };
                    let normal = normal_data
                        .as_ref()
                        .map(|d| {
                            normalize(direction(
                                &normals,
                                [at(d, i, 3)[0], at(d, i, 3)[1], at(d, i, 3)[2]],
                            ))
                        })
                        .unwrap_or([0.0, 0.0, 1.0]);
                    let tangent = tangent_data.as_ref().map_or([1.0, 0.0, 0.0, 1.0], |d| {
                        let t = at(d, i, 4);
                        let dir = normalize(direction(&linear, [t[0], t[1], t[2]]));
                        let flipped = flip(dir);
                        // A mirroring transform flips the bitangent's handedness.
                        let w = if mirrored { -t[3] } else { t[3] };
                        [flipped[0], flipped[1], flipped[2], w]
                    });
                    let (joints, weights) = match (&placed, &skin) {
                        (Placed::Rigid(slot), _) => ([*slot, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                        (_, Some((base, names, weights))) => {
                            let w = at(weights, i, 4);
                            let sum: f32 = w.iter().sum();
                            let joints = std::array::from_fn(|k| base + names[i * 4 + k] as u16);
                            if sum > 0.0 {
                                (joints, std::array::from_fn(|k| w[k] / sum))
                            } else {
                                // No weight at all: the first joint holds it.
                                (joints, [1.0, 0.0, 0.0, 0.0])
                            }
                        }
                        _ => ([0; 4], [0.0; 4]),
                    };
                    let uv = uv_data
                        .as_ref()
                        .map_or([0.0, 0.0], |d| [at(d, i, 2)[0], at(d, i, 2)[1]]);
                    // A texture that reads the second set where a mesh has none reads
                    // its first.
                    let uv1 = uv1_data
                        .as_ref()
                        .map_or(uv, |d| [at(d, i, 2)[0], at(d, i, 2)[1]]);
                    let color = color_data.as_ref().map_or([1.0; 4], |d| {
                        let c = at(d, i, 4);
                        [c[0], c[1], c[2], c[3]]
                    });
                    ModelVertex {
                        position: flip(pos.map(|c| c as f32)),
                        normal: flip(normal),
                        tangent,
                        uv,
                        uv1,
                        color,
                        joints,
                        weights,
                    }
                })
                .collect();
            let mut indices = Vec::with_capacity(order.len());
            for t in order.chunks_exact(3) {
                // Flipping y turns each triangle over, and a mirror turns it over again.
                if mirrored {
                    indices.extend([t[0], t[1], t[2]]);
                } else {
                    indices.extend([t[0], t[2], t[1]]);
                }
            }
            // The deltas in the scene's axes (y down), as the vertices are.
            let mut deltas = deltas.map(|d| {
                d.into_iter()
                    .map(|parts| parts.map(|v| [v[0], -v[1], v[2]]))
                    .collect::<Vec<_>>()
            });
            if normal_data.is_none() {
                if let (Some(d), Some((_, targets))) = (&mut deltas, morph) {
                    *d = flat_deltas(d, targets, count, &indices);
                }
                (vertices, indices) = flat(vertices, &indices);
            }
            let material = self.material(p.material)?;
            let mut primitive = Primitive {
                vertices,
                indices,
                material,
                names: names.clone(),
                morph: deltas.zip(morph).map(|(deltas, (set, targets))| Morph {
                    set,
                    targets,
                    deltas,
                }),
            };
            if tangent_data.is_none() {
                compute_tangents(&mut primitive);
            }
            self.primitives.push(primitive);
        }
        Ok(())
    }

    /// Blends a primitive's morph targets into its attributes, each by its weight
    /// (glTF 2.0 §3.7.2.2): its position, normal and tangent deltas, the tangent's `w`
    /// kept. A target with no weight, or a weight of 0, adds nothing and isn't read.
    fn morph(
        &self,
        mesh: usize,
        targets: &[BTreeMap<String, usize>],
        weights: &[f64],
        (positions, normals, tangents): (&mut [f32], &mut Option<Vec<f32>>, &mut Option<Vec<f32>>),
    ) -> Result<()> {
        let weighted: Vec<(&BTreeMap<String, usize>, f64)> = targets
            .iter()
            .zip(weights)
            .filter(|(_, w)| **w != 0.0)
            .map(|(t, &w)| (t, w))
            .collect();
        if weighted.is_empty() {
            return Ok(());
        }
        if weighted.len() > MAX_WEIGHTED_TARGETS {
            return Err(LoadError::new(format!(
                "a primitive of mesh {mesh} has {} morph targets with a weight, more than the {MAX_WEIGHTED_TARGETS} a model may blend",
                weighted.len()
            )));
        }
        if weighted.iter().any(|(_, w)| !w.is_finite()) {
            return Err(LoadError::new(format!(
                "mesh {mesh} has a morph weight that isn't finite"
            )));
        }
        let count = positions.len() / 3;
        for (target, weight) in weighted {
            let weight = weight as f32;
            for (name, data, width) in [
                ("POSITION", Some(&mut *positions), 3),
                ("NORMAL", normals.as_deref_mut(), 3),
                ("TANGENT", tangents.as_deref_mut(), 4),
            ] {
                // An attribute of another length is refused once the primitive is read.
                let (Some(&accessor), Some(data)) =
                    (target.get(name), data.filter(|d| d.len() == count * width))
                else {
                    continue;
                };
                // A tangent's delta has no w: it moves the direction, not the handedness.
                let deltas = self.floats(accessor, 3)?;
                if deltas.len() != count * 3 {
                    return Err(LoadError::new(format!(
                        "a morph target of mesh {mesh} has a {name} of another length than its POSITION"
                    )));
                }
                for (i, delta) in deltas.chunks_exact(3).enumerate() {
                    for c in 0..3 {
                        data[i * width + c] += weight * delta[c];
                    }
                }
            }
        }
        if positions.iter().any(|v| !v.is_finite()) {
            return Err(LoadError::new(format!(
                "mesh {mesh}'s morph targets move a vertex past what a float holds"
            )));
        }
        Ok(())
    }

    /// A primitive's morph `targets` of mesh `mesh` kept apart for a clip to blend in:
    /// for each of the set's `weighed` targets, each of its `count` vertices'
    /// position, normal and tangent deltas, in glTF's axes. A target the primitive lacks,
    /// or an attribute a target lacks, moves nothing.
    fn morph_deltas(
        &self,
        mesh: usize,
        targets: &[BTreeMap<String, usize>],
        weighed: usize,
        count: usize,
    ) -> Result<Vec<[[f32; 3]; 3]>> {
        let mut out = vec![[[0.0f32; 3]; 3]; weighed * count];
        for (t, target) in targets.iter().take(weighed).enumerate() {
            for (part, name) in ["POSITION", "NORMAL", "TANGENT"].into_iter().enumerate() {
                let Some(&accessor) = target.get(name) else {
                    continue;
                };
                // A tangent's delta has no w: it moves the direction, not the handedness.
                let deltas = self.floats(accessor, 3)?;
                if deltas.len() != count * 3 {
                    return Err(LoadError::new(format!(
                        "a morph target of mesh {mesh} has a {name} of another length than its POSITION"
                    )));
                }
                if deltas.iter().any(|d| !d.is_finite()) {
                    return Err(LoadError::new(format!(
                        "a morph target of mesh {mesh} has a {name} that isn't finite"
                    )));
                }
                for (i, d) in deltas.chunks_exact(3).enumerate() {
                    out[t * count + i][part] = [d[0], d[1], d[2]];
                }
            }
        }
        Ok(out)
    }

    fn accessor_count(&self, accessor: Option<&usize>) -> Result<usize> {
        let index = accessor.ok_or_else(|| LoadError::new("a primitive has no POSITION"))?;
        self.doc
            .accessors
            .get(*index)
            .map(|a| a.count)
            .ok_or_else(|| LoadError::new(format!("accessor {index} doesn't exist")))
    }

    /// The raw components of an accessor, as `f64`, `components` per element: what every
    /// other read is built on.
    /// A VEC3 is read where `components` is 4 only when `widen` (`COLOR_0`'s RGB).
    fn read(&self, index: usize, components: usize, widen: bool) -> Result<Vec<f64>> {
        let accessor = self
            .doc
            .accessors
            .get(index)
            .ok_or_else(|| LoadError::new(format!("accessor {index} doesn't exist")))?;
        let have = match accessor.kind.as_str() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            other => return Err(LoadError::new(format!("accessor {index} is a {other}"))),
        };
        if have != components && !(widen && components == 4 && have == 3) {
            return Err(LoadError::new(format!(
                "accessor {index} has {have} components, not {components}"
            )));
        }
        if accessor.count > MAX_ACCESSOR_COUNT {
            return Err(LoadError::new(format!(
                "accessor {index} has {} elements, more than a model may hold",
                accessor.count
            )));
        }
        let what = format!("accessor {index}");
        let mut out = match accessor.buffer_view {
            Some(view) => self.run(
                &Run {
                    view,
                    byte_offset: accessor.byte_offset,
                    strided: true,
                    count: accessor.count,
                    component_type: accessor.component_type,
                    components: have,
                    normalized: accessor.normalized,
                },
                &what,
            )?,
            // No view: all zeros, as the spec says, unless sparse replaces some.
            None => {
                component_size(accessor.component_type)
                    .ok_or_else(|| component_error(&what, accessor.component_type))?;
                vec![0.0; accessor.count * have]
            }
        };
        if let Some(sparse) = &accessor.sparse {
            self.apply_sparse(index, accessor, sparse, have, &mut out)?;
        }
        Ok(out)
    }

    /// Replaces the elements a sparse accessor names with its values.
    fn apply_sparse(
        &self,
        index: usize,
        accessor: &Accessor,
        sparse: &Sparse,
        have: usize,
        out: &mut [f64],
    ) -> Result<()> {
        if sparse.count == 0 || sparse.count > accessor.count {
            return Err(LoadError::new(format!(
                "accessor {index} is sparse with {} elements, not 1 to its count of {}",
                sparse.count, accessor.count
            )));
        }
        if !matches!(sparse.indices.component_type, 5121 | 5123 | 5125) {
            return Err(LoadError::new(format!(
                "accessor {index}'s sparse indices have component type {}, not an unsigned integer",
                sparse.indices.component_type
            )));
        }
        let at = self.run(
            &Run {
                view: sparse.indices.buffer_view,
                byte_offset: sparse.indices.byte_offset,
                strided: false,
                count: sparse.count,
                component_type: sparse.indices.component_type,
                components: 1,
                normalized: false,
            },
            &format!("accessor {index}'s sparse indices"),
        )?;
        let values = self.run(
            &Run {
                view: sparse.values.buffer_view,
                byte_offset: sparse.values.byte_offset,
                strided: false,
                count: sparse.count,
                component_type: accessor.component_type,
                components: have,
                normalized: accessor.normalized,
            },
            &format!("accessor {index}'s sparse values"),
        )?;
        let mut previous = None;
        for (k, &element) in at.iter().enumerate() {
            // Integers read exactly into f64, so this is the index as stored.
            let element = element as usize;
            if element >= accessor.count || previous.is_some_and(|p| element <= p) {
                return Err(LoadError::new(format!(
                    "accessor {index}'s sparse indices aren't increasing and below its count of {}",
                    accessor.count
                )));
            }
            previous = Some(element);
            out[element * have..element * have + have]
                .copy_from_slice(&values[k * have..k * have + have]);
        }
        Ok(())
    }

    /// The components of `run.count` elements in a buffer view, checked against the bytes
    /// the view names.
    fn run(&self, run: &Run, what: &str) -> Result<Vec<f64>> {
        let size = component_size(run.component_type)
            .ok_or_else(|| component_error(what, run.component_type))?;
        let view = self
            .doc
            .buffer_views
            .get(run.view)
            .ok_or_else(|| LoadError::new(format!("buffer view {} doesn't exist", run.view)))?;
        let buffer = self
            .buffers
            .get(view.buffer)
            .ok_or_else(|| LoadError::new(format!("buffer {} doesn't exist", view.buffer)))?;
        let have = run.components;
        let element = size * have;
        let stride = match (run.strided, view.byte_stride) {
            (true, Some(stride)) => stride.max(element),
            _ => element,
        };
        let start = view.byte_offset.saturating_add(run.byte_offset);
        let view_end = view
            .byte_offset
            .saturating_add(view.byte_length)
            .min(buffer.len());
        let last = match run.count {
            0 => start,
            n => start
                .checked_add((n - 1).saturating_mul(stride))
                .and_then(|v| v.checked_add(element))
                .unwrap_or(usize::MAX),
        };
        if last > view_end {
            return Err(LoadError::new(format!("{what} runs past its buffer view")));
        }
        let mut out = Vec::with_capacity(run.count * have);
        for i in 0..run.count {
            let base = start + i * stride;
            for c in 0..have {
                let at = base + c * size;
                let b = &buffer[at..at + size];
                let raw = match run.component_type {
                    5120 => f64::from(b[0] as i8),
                    5121 => f64::from(b[0]),
                    5122 => f64::from(i16::from_le_bytes([b[0], b[1]])),
                    5123 => f64::from(u16::from_le_bytes([b[0], b[1]])),
                    5125 => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                    _ => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                };
                let value = if run.normalized {
                    match run.component_type {
                        5120 => (raw / 127.0).max(-1.0),
                        5121 => raw / 255.0,
                        5122 => (raw / 32767.0).max(-1.0),
                        5123 => raw / 65535.0,
                        _ => raw,
                    }
                } else {
                    raw
                };
                out.push(value);
            }
        }
        Ok(out)
    }

    fn floats(&self, index: usize, components: usize) -> Result<Vec<f32>> {
        self.finite(index, self.read(index, components, false)?)
    }

    fn finite(&self, index: usize, values: Vec<f64>) -> Result<Vec<f32>> {
        if values.iter().any(|v| !v.is_finite()) {
            return Err(LoadError::new(format!(
                "accessor {index} holds a value that isn't finite"
            )));
        }
        Ok(values.into_iter().map(|v| v as f32).collect())
    }

    /// `COLOR_0`, as RGBA: a VEC3 gains alpha 1.
    fn colors(&self, index: usize) -> Result<Vec<f32>> {
        let have = self.doc.accessors.get(index).map(|a| a.kind.as_str());
        let values = self.finite(index, self.read(index, 4, true)?)?;
        if have == Some("VEC3") {
            return Ok(values
                .chunks_exact(3)
                .flat_map(|c| [c[0], c[1], c[2], 1.0])
                .collect());
        }
        Ok(values)
    }

    fn indices(&self, index: usize) -> Result<Vec<u32>> {
        Ok(self
            .read(index, 1, false)?
            .into_iter()
            .map(|v| v as u32)
            .collect())
    }

    fn material(&mut self, index: Option<usize>) -> Result<usize> {
        if let Some(&built) = self.materials.get(&index) {
            return Ok(built);
        }
        let material = match index {
            None => Material {
                name: "default".into(),
                // glTF's default material: white, with the schema's metallic and
                // roughness factors of 1.
                metallic: 1.0,
                roughness: 1.0,
                ..Material::default()
            },
            Some(i) => {
                let def = self
                    .doc
                    .materials
                    .get(i)
                    .ok_or_else(|| LoadError::new(format!("material {i} doesn't exist")))?;
                let pbr = &def.pbr_metallic_roughness;
                let strength = def
                    .extensions
                    .get("KHR_materials_emissive_strength")
                    .and_then(|e| e.get("emissiveStrength"))
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(1.0) as f32;
                let alpha_mode = match def.alpha_mode.as_deref() {
                    Some("MASK") => AlphaMode::Mask {
                        cutoff: def.alpha_cutoff,
                    },
                    Some("BLEND") => AlphaMode::Blend,
                    _ => AlphaMode::Opaque,
                };
                Material {
                    name: def.name.clone().unwrap_or_else(|| format!("material {i}")),
                    base_color: pbr.base_color_factor,
                    base_color_texture: self.texture(
                        pbr.base_color_texture.as_ref(),
                        if alpha_mode == AlphaMode::Opaque {
                            Role::Color
                        } else {
                            Role::Coverage
                        },
                    )?,
                    metallic: pbr.metallic_factor,
                    roughness: pbr.roughness_factor,
                    metallic_roughness_texture: self
                        .texture(pbr.metallic_roughness_texture.as_ref(), Role::Data)?,
                    normal_texture: self.texture(def.normal_texture.as_ref(), Role::Normal)?,
                    normal_scale: def
                        .normal_texture
                        .as_ref()
                        .and_then(|t| t.scale)
                        .unwrap_or(1.0),
                    occlusion_texture: self.texture(def.occlusion_texture.as_ref(), Role::Data)?,
                    occlusion_strength: def
                        .occlusion_texture
                        .as_ref()
                        .and_then(|t| t.strength)
                        .unwrap_or(1.0),
                    emissive: def.emissive_factor.map(|c| c * strength),
                    emissive_texture: self.texture(def.emissive_texture.as_ref(), Role::Color)?,
                    alpha_mode,
                    double_sided: def.double_sided,
                    unlit: def.extensions.contains_key("KHR_materials_unlit"),
                }
            }
        };
        let built = self.material_list.len();
        self.material_list.push(material);
        self.materials.insert(index, built);
        Ok(built)
    }

    fn texture(&mut self, info: Option<&TextureInfo>, role: Role) -> Result<Option<TextureRef>> {
        let Some(info) = info else {
            return Ok(None);
        };
        let transform = info.extensions.transform.as_ref();
        let set = match transform
            .and_then(|t| t.tex_coord)
            .unwrap_or(info.tex_coord)
        {
            0 => 0,
            1 => 1,
            _ => {
                // Drawn with the first set, as before the second was read.
                self.ignored
                    .0
                    .insert("texture coordinate sets past the second".into());
                0
            }
        };
        let sampler = self
            .doc
            .textures
            .get(info.index)
            .and_then(|t| t.sampler)
            .and_then(|s| self.doc.samplers.get(s));
        let wrap = [
            wrap(sampler.and_then(|s| s.wrap_s)),
            wrap(sampler.and_then(|s| s.wrap_t)),
        ];
        let reference = |texture: usize| TextureRef {
            texture,
            set,
            transform: transform.map_or(UV_IDENTITY, TextureTransform::matrix),
            wrap,
        };
        let Some(image) = self.doc.textures.get(info.index).and_then(|t| t.source) else {
            // A texture with no image (or only an extension's): drawn without it.
            self.ignored
                .0
                .insert("textures without a PNG or JPEG image".into());
            return Ok(None);
        };
        if let Some(&built) = self.texture_of.get(&(image, role)) {
            return Ok(Some(reference(built)));
        }
        // The cap counts images: one read in two roles (a base colour both opaque and
        // blended, say) is one texture to whoever made the file.
        let images: BTreeSet<usize> = self.texture_of.keys().map(|(i, _)| *i).collect();
        if !images.contains(&image) && images.len() >= self.limits.textures {
            return Err(LoadError::over_cap(
                "the model's texture count",
                format!(
                    "over {} (its file holds {} images)",
                    self.limits.textures,
                    self.doc.images.len()
                ),
                self.limits.textures,
            ));
        }
        let def = self
            .doc
            .images
            .get(image)
            .ok_or_else(|| LoadError::new(format!("image {image} doesn't exist")))?;
        let part = match &def.uri {
            Some(uri) if !uri.starts_with("data:") => format!("image {image} (`{uri}`)"),
            _ => format!("image {image}"),
        };
        let bytes =
            match (&def.uri, def.buffer_view) {
                (Some(uri), _) => {
                    Bytes::Read(read_uri(uri, self.resources).map_err(|err| err.about(&part))?)
                }
                (None, Some(view)) => {
                    let v = self.doc.buffer_views.get(view).ok_or_else(|| {
                        LoadError::new(format!("buffer view {view} doesn't exist"))
                    })?;
                    let buffer = self.buffers.get(v.buffer).ok_or_else(|| {
                        LoadError::new(format!("buffer {} doesn't exist", v.buffer))
                    })?;
                    let range = v.byte_offset..v.byte_offset.saturating_add(v.byte_length);
                    if buffer.get(range.clone()).is_none() {
                        return Err(LoadError::new(format!(
                            "image {image} runs past its buffer"
                        )));
                    }
                    Bytes::View(v.buffer, range)
                }
                (None, None) => return Err(LoadError::new(format!("image {image} has no data"))),
            };
        let built = self.textures.len();
        self.textures.push(Pending {
            image,
            part,
            role,
            bytes,
        });
        self.texture_of.insert((image, role), built);
        Ok(Some(reference(built)))
    }
}

/// The bytes of one component of glTF's `componentType`, or `None` for one it hasn't.
fn component_size(component_type: u32) -> Option<usize> {
    match component_type {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}

fn component_error(what: &str, component_type: u32) -> LoadError {
    LoadError::new(format!("{what} has component type {component_type}"))
}

/// Triangles from a list (mode 4), strip (5) or fan (6) of indices.
fn triangulate(raw: &[u32], mode: u32) -> Vec<u32> {
    match mode {
        5 => (2..raw.len())
            .flat_map(|i| {
                if i % 2 == 0 {
                    [raw[i - 2], raw[i - 1], raw[i]]
                } else {
                    [raw[i - 1], raw[i - 2], raw[i]]
                }
            })
            .collect(),
        6 => (2..raw.len())
            .flat_map(|i| [raw[0], raw[i - 1], raw[i]])
            .collect(),
        _ => raw[..raw.len() - raw.len() % 3].to_vec(),
    }
}

/// Every triangle with its own three vertices and its face normal: what glTF says to do
/// for a mesh without normals.
fn flat(vertices: Vec<ModelVertex>, indices: &[u32]) -> (Vec<ModelVertex>, Vec<u32>) {
    let mut out = Vec::with_capacity(indices.len());
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| vertices[i as usize]);
        let e1 = [0, 1, 2].map(|i| f64::from(b.position[i] - a.position[i]));
        let e2 = [0, 1, 2].map(|i| f64::from(c.position[i] - a.position[i]));
        let n = normalize([
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ]);
        for mut v in [a, b, c] {
            v.normal = n;
            out.push(v);
        }
    }
    let count = out.len() as u32;
    (out, (0..count).collect())
}

/// How many times the memory limit a model's textures may take while it is read, before
/// [`fit_textures`] shrinks them: past it the file is refused rather than decoded on.
const TEXTURE_SLACK: u64 = 4;

/// How many times its RGBA pixels an image being decoded and built is counted at while
/// [`build_textures`] decodes several at once: the pixels, and as much again for the
/// decoder's working buffer and then the texture's mips and compression.
const DECODE_WORK: u64 = 2;

/// A texture a material reads, named while the materials are read and built after.
struct Pending {
    image: usize,
    /// What an error calls it: the image, and the file it was read from.
    part: String,
    role: Role,
    bytes: Bytes,
}

/// Where an image's file is: read from beside the model, or a range of a buffer.
enum Bytes {
    Read(Vec<u8>),
    View(usize, std::ops::Range<usize>),
}

/// Decodes `pending`'s images and builds each texture (its mips, then its compression
/// when `limits` asks for it), on as many threads as the machine has cores and
/// there are textures. Each is the same as built one after another, and so is an error:
/// the first texture's, in order, that fails or takes the textures past
/// [`TEXTURE_SLACK`] times the memory limit. Once one does, no thread starts another.
///
/// Decodes start in order, and one starts only while what those under way hold, each
/// [`DECODE_WORK`] times its header's RGBA size, stays within the memory limit; one
/// past it alone, or whose header can't be read, waits for the others to end and then
/// decodes on its own. So decodes at once hold about the limit, not one image per core.
fn build_textures(
    pending: Vec<Pending>,
    buffers: &[Rc<[u8]>],
    resources: &dyn Resources,
    limits: &ModelLimits,
) -> Result<Vec<ModelTexture>> {
    let slack = limits.bytes.saturating_mul(TEXTURE_SLACK);
    // Each image's file, as a slice the threads share: a buffer's `Rc` stays here.
    let files: Vec<&[u8]> = pending
        .iter()
        .map(|p| match &p.bytes {
            Bytes::Read(bytes) => bytes.as_slice(),
            // Checked in range when it was named.
            Bytes::View(buffer, range) => &buffers[*buffer][range.clone()],
        })
        .collect();
    let build = |at: usize| -> Result<ModelTexture> {
        let Pending {
            image,
            ref part,
            role,
            ..
        } = pending[at];
        let (width, height, rgba) = resources.decode(files[at], part)?;
        let coverage = role == Role::Coverage;
        let (width, height, rgba) = shrink(width, height, rgba, limits.texture_side, coverage);
        let color = match role {
            Role::Color | Role::Coverage => TextureColor::Srgb,
            Role::Data | Role::Normal => TextureColor::Linear,
        };
        let alpha = if coverage {
            TextureAlpha::Coverage
        } else {
            TextureAlpha::Ignored
        };
        let mut texture = ModelTexture::with_alpha(width, height, rgba, color, alpha)
            .map_err(|err| LoadError::new(format!("image {image}: {err}")))?;
        if coverage {
            texture.fill_transparent();
        }
        // Compressed here, once and off the render thread, so the model holds (and its
        // memory limit counts) what the GPU will.
        if limits.compress_textures {
            texture.compress(match role {
                Role::Normal => TextureUse::Normal,
                Role::Color | Role::Coverage | Role::Data => TextureUse::Color,
            });
        }
        Ok(texture)
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(pending.len());
    let slots: Vec<Mutex<Option<Result<ModelTexture>>>> =
        pending.iter().map(|_| Mutex::new(None)).collect();
    if threads > 1 {
        let (next, total, stop) = (
            AtomicUsize::new(0),
            AtomicU64::new(0),
            AtomicBool::new(false),
        );
        // The next texture whose decode may start, and the bytes those under way hold.
        let under_way = Mutex::new(Admitted { turn: 0, held: 0 });
        let ended = Condvar::new();
        let lock = || under_way.lock().unwrap_or_else(PoisonError::into_inner);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(slot) = slots.get(at) else { break };
                        let need = resources.size(files[at]).map_or(u64::MAX, |(w, h)| {
                            (u64::from(w) * u64::from(h) * 4).saturating_mul(DECODE_WORK)
                        });
                        let mut admitted = lock();
                        while !stop.load(Ordering::Relaxed)
                            && !(admitted.turn == at
                                && (admitted.held == 0
                                    || admitted.held.saturating_add(need) <= limits.bytes))
                        {
                            admitted = ended.wait(admitted).unwrap_or_else(PoisonError::into_inner);
                        }
                        if stop.load(Ordering::Relaxed) {
                            // Left for the ordered pass below.
                            break;
                        }
                        admitted.turn += 1;
                        admitted.held = admitted.held.saturating_add(need);
                        drop(admitted);
                        ended.notify_all();
                        // Gives `need` back when the build ends, and stops the others
                        // unless it ends within the slack: a panic stops them too, so
                        // none waits on bytes never given back.
                        let mut release = Release {
                            under_way: &under_way,
                            ended: &ended,
                            stop: &stop,
                            need,
                            past: true,
                        };
                        let built = build(at);
                        release.past = match &built {
                            Ok(texture) => {
                                total.fetch_add(texture.bytes(), Ordering::Relaxed)
                                    + texture.bytes()
                                    > slack
                            }
                            Err(_) => true,
                        };
                        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(built);
                        drop(release);
                    }
                });
            }
        });
    }
    // In order: a texture no thread got to (none did, or they stopped early) is built
    // here, so the first error is the one built one after another would meet.
    let mut textures = Vec::with_capacity(pending.len());
    let mut total = 0u64;
    for (at, slot) in slots.into_iter().enumerate() {
        let built = slot.into_inner().unwrap_or_else(PoisonError::into_inner);
        let texture = built.unwrap_or_else(|| build(at))?;
        total = total.saturating_add(texture.bytes());
        if total > slack {
            return Err(LoadError(format!(
                "the model's textures take at least {} before they are shrunk to fit its {}; \
                 the most they may take is {}. {}",
                mib(total),
                mib(limits.bytes),
                mib(slack),
                texture_hint(limits.texture_side)
            )));
        }
        textures.push(texture);
    }
    Ok(textures)
}

/// Which of [`build_textures`]'s decodes may start next, and what those under way hold.
struct Admitted {
    /// The index of the next texture whose decode may start: they start in order.
    turn: usize,
    /// The bytes the decodes under way are counted at.
    held: u64,
}

/// A decode under way in [`build_textures`]: dropped as its build ends, or unwinds, it
/// gives back the bytes it was counted at and wakes the threads waiting on them.
struct Release<'a> {
    under_way: &'a Mutex<Admitted>,
    ended: &'a Condvar,
    stop: &'a AtomicBool,
    need: u64,
    /// Whether no thread should start another decode: the build failed, took the
    /// textures past the slack, or never finished.
    past: bool,
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        let mut admitted = self
            .under_way
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        admitted.held = admitted.held.saturating_sub(self.need);
        if self.past {
            // Under the lock, so no waiting thread misses it.
            self.stop.store(true, Ordering::Relaxed);
        }
        drop(admitted);
        self.ended.notify_all();
    }
}

/// What a material reads a texture as: its colour space and how it is compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    /// sRGB colour: an opaque material's base colour, emissive.
    Color,
    /// The base colour of a blended or masked material, whose alpha is coverage: sRGB,
    /// and a transparent texel's colour is not its own but that of the texels that show
    /// near it, so a sampler filtering into it adds no other colour to their edges.
    Coverage,
    /// Linear data: metalness and roughness, occlusion.
    Data,
    /// A normal map: linear, and BC5 when compressed.
    Normal,
}

/// Halves the largest of `textures` (by bytes, the first of equals) until together they
/// take at most `room`, what the model's vertices and indices leave of its `limit`.
/// Returns how many halvings it took; a model whose textures can't shrink enough, or
/// whose vertices and indices alone are past the limit, is refused.
fn fit_textures(textures: &mut [ModelTexture], room: u64, limit: u64) -> Result<u32> {
    let refused = || {
        LoadError::over_cap(
            "the memory the model takes, even with its textures shrunk,",
            format!("over {}", mib(limit)),
            mib(limit),
        )
    };
    let mut total: u64 = textures.iter().map(ModelTexture::bytes).sum();
    let mut halvings = 0;
    while total > room {
        let largest = textures
            .iter()
            .enumerate()
            .filter(|(_, texture)| texture.levels().len() > 1)
            .max_by_key(|(index, texture)| (texture.bytes(), std::cmp::Reverse(*index)))
            .map(|(index, _)| index)
            .ok_or_else(refused)?;
        let texture = &mut textures[largest];
        let before = texture.bytes();
        texture.halve();
        total = total - before + texture.bytes();
        halvings += 1;
    }
    Ok(halvings)
}

/// The morph deltas of a primitive [`flat`] gives a vertex for each corner of: each
/// corner takes its vertex's position and tangent deltas, and no normal delta, as its
/// normal is its face's.
fn flat_deltas(
    deltas: &[[[f32; 3]; 3]],
    targets: usize,
    count: usize,
    indices: &[u32],
) -> Vec<[[f32; 3]; 3]> {
    let mut out = Vec::with_capacity(targets * indices.len());
    for t in 0..targets {
        for &i in indices {
            let [p, _, tangent] = deltas[t * count + i as usize];
            out.push([p, [0.0; 3], tangent]);
        }
    }
    out
}

/// Halves a texture until neither side is past `max_side`. With `coverage` (alpha is how
/// much of a texel shows) each colour is weighted by its texel's alpha, so a
/// transparent texel's colour lends nothing to the texel it is averaged into.
fn shrink(
    mut width: u32,
    mut height: u32,
    mut rgba: Vec<u8>,
    max_side: u32,
    coverage: bool,
) -> (u32, u32, Vec<u8>) {
    while width > max_side || height > max_side {
        let (nw, nh) = ((width / 2).max(1), (height / 2).max(1));
        let mut out = Vec::with_capacity((nw * nh * 4) as usize);
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0u32; 4];
                let mut weights = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let sx = (x * 2 + dx).min(width - 1);
                    let sy = (y * 2 + dy).min(height - 1);
                    let at = ((sy * width + sx) * 4) as usize;
                    let weight = if coverage { u32::from(rgba[at + 3]) } else { 1 };
                    for c in 0..3 {
                        sum[c] += u32::from(rgba[at + c]) * weight;
                    }
                    sum[3] += u32::from(rgba[at + 3]);
                    weights += weight;
                }
                for channel in &sum[..3] {
                    out.push(channel.checked_div(weights).unwrap_or(0) as u8);
                }
                out.push((sum[3] / 4) as u8);
            }
        }
        (width, height, rgba) = (nw, nh, out);
    }
    (width, height, rgba)
}

#[cfg(test)]
mod tests;
