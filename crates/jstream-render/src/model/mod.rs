//! Drawing 3D models: a [`jstream_media::model::Model`]
//! uploaded once per version, then drawn through a scene camera (or an item's own
//! viewer) into a canvas-sized layer with its own depth test.
//!
//! The layer is premultiplied linear, like every layer, so filters run over it and a
//! scene places it with [`crate::Placement::Layer`], which sorts it with the scene's other
//! items at the model's centre.
//!
//! **Placement and depth.** `ItemGeometry::solid` gives the map from the model's space to
//! the viewing frame, composed in `f64` relative to the camera so a far camera doesn't
//! jitter; only the product is `f32`. Depth is reversed `Depth32Float`, cleared to 0 with
//! `Greater`, so the GPU's own clip is the near plane. A layer with a `Window` holds only
//! its part of the canvas and draws the whole canvas's view cut to it.
//!
//! **Draw order.** Opaque and masked primitives draw twice in one pass: a depth prepass
//! that writes depth only, then the shading with an `Equal` test, so a pixel several
//! surfaces cover is shaded once, at the nearest. Shading is the dear part (up to five
//! textures, eight lights, shadow taps and the sky), and a model seen from inside has
//! several surfaces behind most pixels. The clip position is `@invariant` so both draws
//! agree. Shading draws primitives last to first, so of two in one plane the first shows.
//! Blended primitives follow, far to near by their centres, testing without writing. A
//! cutout (`MASK`) edge becomes coverage: alpha to coverage when multisampled, else kept
//! above a fixed per-pixel noise. A double-sided blended primitive draws its back faces
//! first.
//!
//! **The shared pass.** Models in one 3D scene share its colour and depth rather than each
//! drawing a layer: every model's opaque primitives, then every transparent one far to
//! near. Each model is readied once, and every run of steps of one phase is one render
//! pass, recorded into one command buffer and submitted together (`begin_batch` and
//! `end_batch`): a submit is a fixed cost on the drawing thread, in the driver and on the
//! GPU, and one a step cost dozens a frame. Each model writes its frame uniform into a slot
//! of its own ([`FRAME_SLOTS`]). A faded item is one picture faded: drawn against a copy of
//! the scene depth so only its nearest surface shows. The cards of the scene can be drawn
//! between the transparent steps, so a card behind glass is under it.
//!
//! **What is left out.** A model whose bounds' box lies wholly off the target, or behind
//! the viewer, is left out of every step; each primitive is tested the same way (with 1 %
//! slack for the temporal pass's jitter). A rigged or morphed primitive is always drawn,
//! since its pose can leave its box. A primitive whose depth needs only its position (an
//! opaque material, no rig, no morphs) draws its depth-only passes from a position-only
//! stream, an eighth of the vertex fetch.
//!
//! **Culling.** A one-sided material's back faces are culled in pipeline state. A mirrored
//! placement swaps which face is the front, so each shading pipeline comes in three
//! (`Cull`: back, front, none); the back-culled set is made with the compositor and the
//! others by `warm_3d` or at the first draw that needs them.
//!
//! **Uploads.** `upload_model` puts a model on the GPU once per version, or a
//! `ModelUploader` does on another thread: it submits nothing, so its writes go with the
//! queue's next submit, and each texture level is written in bands of at most 4 MiB, since
//! wgpu holds the queue's lock while a write is copied in. Textures go up as the loader
//! compressed them (BC1, BC3 or BC5), or are decoded to RGBA8 on a device without BC. A
//! texture the GPU has no memory for is made again without its largest level, then the
//! next, with a warning, so the model draws softer rather than not at all. A primitive
//! past the adapter's buffer limit is refused (wgpu would panic). Indices are 16-bit up to
//! 65,536 vertices.
//!
//! **Shading.** glTF's metallic-roughness model (GGX, Smith, Schlick) under the studio rig,
//! the scene's lights with their shadow maps, or unlit. Roughness is widened by how far the
//! shading normal turns across the pixel (geometric specular anti-aliasing), and the maps
//! that shape a highlight are read a mip level softer, so fine detail doesn't sparkle.
//! Schlick's `1 − v·h` is held to 0 or more, since a GPU's `pow` of a negative base is NaN.
//! A rig's palette and morph deltas are storage buffers the vertex shader reads, so every
//! draw of a posed model (its layer, a view depth, a shadow map) takes the same pose.
//!
//! **Lights, shadows and the sky.** With scene lights and a camera, the studio rig is
//! replaced: lights go into the viewing frame on the CPU, so only positions relative to
//! the camera reach the GPU as `f32`. Ambient lights sum into one colour that scales the
//! environment. The first [`MAX_SCENE_LIGHTS`] others in the order given each take a slot,
//! lit or not, so a light fading to 0 never lets a ninth on. Up to [`MAX_SHADOW_MAPS`]
//! shadow maps, each a view depth drawn from its light, are read only where the light
//! reaches the fragment at all; each reads every one of 12 turned disc samples, four map
//! texels each, so a soft shadow narrower than its disc still darkens every pixel it
//! crosses. A light with two maps (a sun's near map and its whole-scene map) reads the
//! first that holds the fragment's whole disc. The environment replaces the studio
//! gradient for ambient and reflected light; a sky picture is read through a mip chain
//! whose blurred levels (`panorama_blur.rs`) hold the reflection at each roughness, made
//! once per change of the picture rather than per fragment. A reflection probe's capture
//! replaces the environment's reflection inside its box, corrected to the box so nearby
//! walls line up, fading out toward its faces.
//!
//! **Kept draws.** A model layer that still holds the very draw asked for (the same model
//! and pose, uniforms, drives, live textures, maps and pictures, each by its count of
//! writes) is left as it is: nothing is recorded or submitted. A layer drawn behind other
//! models, a lit card, a depth-only draw and a shadow map are always drawn.
//!
//! **Anti-aliasing.** Multisampling (`msaa.rs`, at the count `set_model_antialiasing` set,
//! stepped down to what the device can draw), then optionally FXAA or a temporal pass
//! (`smooth.rs`); depth of field is `focus.rs`.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use jstream_media::model::{
    AlphaMode, Model, ModelTexture, TextureColor, TextureEncoding, TextureRef, UV_IDENTITY, Wrap,
    rig,
};
use jstream_protocol::{BlendMode, Canvas, ItemGeometry, SceneCamera, Solid, SolidBounds};
use wgpu::util::DeviceExt;

use crate::error::RenderError;
use crate::gpu::Gpu;
use crate::image::{DEPTH_LAYER_FORMAT, Image, LAYER_FORMAT, Owner, Window, surface_formats};
use crate::mips::{Mips, Region};
use crate::scene::Color;

use msaa::Drawn;

/// The model shader, after the filters' colour helpers, so a picture decodes as every
/// pass decodes it.
const SOURCE: &str = concat!(
    include_str!("../filter/colour.wgsl"),
    include_str!("model.wgsl")
);

/// The depth format: reversed, so `f32`'s precision near 0 is spent far away.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The depth test of [`ModelRuntime::draw_depths`]: it only rejects a fragment
/// behind one drawn already, while the colour target's `Max` blend still decides what is
/// written, so a tie the 16 bits can't tell apart passes and is resolved there as before.
const DEPTH_TEST_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// The motion buffer a temporal pass reads: screen motion in texture
/// coordinates.
pub(crate) const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// Bytes of one vertex: position, normal, tangent, texture coordinate and colour.
const VERTEX_STRIDE: u64 = jstream_media::model::VERTEX_BYTES;
/// Bytes of a vertex's position. A primitive's vertex buffer holds two streams:
/// every vertex's position, then the rest of every vertex, so a draw of depth alone
/// reads only the first ([`POSITION_LAYOUT`]).
const POSITION_BYTES: u64 = 12;
const POSITION_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
const REST_ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    1 => Float32x3,
    2 => Float32x4,
    3 => Float32x2,
    4 => Float32x4,
    5 => Uint16x4,
    6 => Float32x4,
    7 => Float32x2,
];
/// The two streams a primitive is drawn from by `vs`.
const VERTEX_LAYOUTS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: POSITION_BYTES,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &POSITION_ATTRIBUTES,
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE - POSITION_BYTES,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &REST_ATTRIBUTES,
    }),
];
/// The first alone, by `vs_position`, for a [`GpuPrimitive::lean`] one's depth.
const POSITION_LAYOUT: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
    [Some(wgpu::VertexBufferLayout {
        array_stride: POSITION_BYTES,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &POSITION_ATTRIBUTES,
    })];

/// `interleaved`, whole vertices of [`VERTEX_STRIDE`] bytes, as a primitive's two
/// streams: their positions, then the rest of each.
fn vertex_streams(interleaved: &[u8]) -> Vec<u8> {
    let stride = VERTEX_STRIDE as usize;
    let at = POSITION_BYTES as usize;
    let mut out = Vec::with_capacity(interleaved.len());
    for vertex in interleaved.chunks_exact(stride) {
        out.extend_from_slice(&vertex[..at]);
    }
    for vertex in interleaved.chunks_exact(stride) {
        out.extend_from_slice(&vertex[at..]);
    }
    out
}
/// The most point, spot and directional lights a `scene`-lit model is shaded with;
/// any after them are ignored.
pub const MAX_SCENE_LIGHTS: usize = 8;
/// Bytes of one light in the frame uniform: four `vec4`.
const LIGHT_BYTES: u64 = 64;
/// The most lights whose shadows a model receives: the first two
/// of its scene's spot and directional lights that cast them.
pub const MAX_SHADOW_MAPS: usize = 2;
/// A shadow map's width and height, in pixels.
pub const SHADOW_MAP_PX: u32 = 2048;
/// Where a material's bind group holds the sampler of its normal, surface, occlusion and
/// emissive maps, after its five textures.
const DETAIL_SAMPLER_BINDING: u32 = 7;
/// The samplers of a material's normal, occlusion and emissive maps; its surface map's is
/// [`DETAIL_SAMPLER_BINDING`]. Each map is read with its own texture's wrap modes.
const NORMAL_SAMPLER_BINDING: u32 = 8;
const OCCLUSION_SAMPLER_BINDING: u32 = 9;
const EMISSIVE_SAMPLER_BINDING: u32 = 10;
/// That sampler's anisotropy: the base colour's is 16.
const DETAIL_ANISOTROPY: u16 = 4;
/// Bytes of one shadow map's view in the frame uniform: four `vec4`.
const SHADOW_BYTES: u64 = 64;
/// Bytes of the environment in the frame uniform: six `vec4`.
const ENVIRONMENT_BYTES: u64 = 96;
/// Bytes of the frame uniform: two `mat4x4`, a `mat3x3` (three padded columns), a
/// `vec4` of parameters, a `vec4` of ambient light, the lights, the shadow maps' views,
/// the environment and the floor's cutting plane.
const FRAME_BYTES: u64 = 64
    + 64
    + 48
    + 16
    + 16
    + MAX_SCENE_LIGHTS as u64 * LIGHT_BYTES
    + MAX_SHADOW_MAPS as u64 * SHADOW_BYTES
    + ENVIRONMENT_BYTES
    + 16
    + PROBE_BYTES
    + 16
    + MOTION_BYTES;
/// Bytes of the motion transforms at the frame uniform's end: two `mat4x4`.
const MOTION_BYTES: u64 = 128;
/// The frame uniforms one command buffer of a shared scene pass's steps holds
/// ([`ModelRuntime::begin_batch`]): slot 0 is a draw's that submits on its own, the
/// rest a batch's steps, one each. A batch with more steps is submitted and started
/// again.
const FRAME_SLOTS: u64 = 96;
/// Bytes of the reflection probe in the frame uniform: five `vec4`.
const PROBE_BYTES: u64 = 80;
/// The frame's textures: the shadow maps, then the environment's picture, then the
/// reflection probe's.
const FRAME_TEXTURES: usize = MAX_SHADOW_MAPS + 2;
/// Where the sky uniform ([`environment_values`], [`reflection_values`]) holds how its
/// picture is encoded.
const SKY_MODE: usize = 11;
/// Where the probe uniform ([`probe_values`]) holds how its capture is encoded.
const PROBE_MODE: usize = 17;
/// The slot of [`FRAME_TEXTURES`] the reflection probe's picture is bound in.
const PROBE_SLOT: usize = MAX_SHADOW_MAPS + 1;

/// The mip chains a draw's blurred reflections read: of the sky
/// picture it reflects and of its reflection probe's capture, each with the image it
/// was built from. A rough surface reads the level whose texels are about as wide as
/// its blur's taps are apart, so a bright point spreads into a soft patch rather than
/// one sharp copy per tap. A draw without a chain reads the picture itself, unblurred
/// between its taps.
#[derive(Clone, Copy, Default)]
pub(crate) struct Panoramas<'a> {
    /// The sky picture's chain: the model's `reflection`, else its environment's
    /// picture.
    pub sky: Option<(&'a Image, &'a Mips)>,
    /// The probe's capture's chain.
    pub probe: Option<(&'a Image, &'a Mips)>,
}

impl<'a> Panoramas<'a> {
    /// The blurred levels of `chain` (`panorama_blur.rs`) when it was built from
    /// `image`.
    fn of(
        chain: Option<(&'a Image, &'a Mips)>,
        image: &Image,
    ) -> Option<&'a (wgpu::Texture, wgpu::TextureView)> {
        chain
            .filter(|(built, _)| built.texture() == image.texture())
            .and_then(|(_, mips)| mips.blurred.get())
            .map(|blurred| &blurred.whole)
    }
}
/// Bytes of a material's uniform: six `vec4`, then two for each texture's coordinates.
const MATERIAL_BYTES: u64 = (MATERIAL_VALUES * 4) as u64;
/// The most bytes of a texture level one queue write copies ([`upload_texture`]).
const TEXTURE_BAND_BYTES: usize = 4 << 20;

pub use jstream_media::model::Lighting;

/// How many sizes of the depth buffer a model's layer is drawn with are kept
/// (`ModelRuntime::depth_view`).
const KEPT_DEPTHS: usize = 4;

/// A model on the GPU, made by [`crate::Compositor::upload_model`]. Cheap to clone; a
/// clone shares the buffers and textures.
#[derive(Clone)]
pub struct GpuModel {
    inner: Arc<Uploaded>,
}

struct Uploaded {
    owner: Owner,
    version: u64,
    bounds: SolidBounds,
    primitives: Vec<GpuPrimitive>,
    materials: Vec<GpuMaterial>,
    /// A rigged model's palette: its buffer, which
    /// [`crate::Compositor::pose_model`] writes, its bind group and its slot count.
    pose: Option<(wgpu::Buffer, wgpu::BindGroup, usize)>,
    /// The palette last written to `pose`, and how many times it has changed: a draw
    /// of the same pose can leave a layer as it is.
    posed: Mutex<(Vec<u8>, u64)>,
    /// The material bind groups of its last draw with a live texture,
    /// kept while that texture and the material it replaces stay the same,
    /// so a steady frame makes none.
    live: Mutex<Option<LiveBinds>>,
    /// Each texture's format and size as uploaded, for tests.
    #[cfg(test)]
    formats: Vec<(wgpu::TextureFormat, (u32, u32))>,
}

/// A live texture a kept draw read: its picture with its texels, what it is on and its
/// region.
type KeptLive = (Option<crate::image::Seen>, Option<String>, Option<[f32; 4]>);

/// What a model's layer was drawn of: everything its pixels depend on, so a
/// draw asked for again of the same is left as the layer holds it. Compared as it is,
/// not hashed, so two different draws never compare equal.
#[derive(Default)]
struct Kept {
    /// The layer, by the counter it and its clones share.
    target: std::sync::Weak<std::sync::atomic::AtomicU64>,
    /// What the layer, its view depth and its surface layers held: once drawn, its
    /// texels, which any later write moves on.
    held: Vec<crate::image::Seen>,
    /// Whether it had a view depth, and surface layers.
    beside: (bool, bool),
    /// The model, by identity, and how many times its pose had changed.
    model: std::sync::Weak<Uploaded>,
    posed: u64,
    samples: u32,
    /// The post-process pass it was smoothed with.
    post: PostAntialiasing,
    /// The frame's uniform: its placement, camera, lighting, shadow views, sky, floor
    /// and probe.
    frame: Vec<u8>,
    /// The shadow maps, sky and probe pictures it read, with their texels, and which it
    /// read through a mip chain.
    maps: [Option<crate::image::Seen>; FRAME_TEXTURES],
    chained: [bool; FRAME_TEXTURES],
    /// Each material's drive: none, or the values it drew with.
    drives: Vec<u8>,
    /// Its live textures: each picture with its texels, and what it is on.
    live: Vec<KeptLive>,
}

impl Kept {
    /// Fills in what a draw of `model` as `draw` asks for, reusing the allocations.
    fn fill(
        &mut self,
        (model, draw, owner): (&Arc<Uploaded>, &ModelDraw<'_>, &Owner),
        (frame, maps, chained): (
            &[u8],
            [Option<&Image>; FRAME_TEXTURES],
            [bool; FRAME_TEXTURES],
        ),
        (samples, post): (u32, PostAntialiasing),
    ) {
        self.model = Arc::downgrade(model);
        self.posed = model.posed.lock().unwrap_or_else(PoisonError::into_inner).1;
        self.samples = samples;
        self.post = post;
        self.frame.clear();
        self.frame.extend_from_slice(frame);
        self.maps = maps.map(|map| map.map(Image::seen));
        self.chained = chained;
        self.drives.clear();
        for m in &model.materials {
            match driven_values(&m.values, &m.name, draw.materials) {
                Some(values) => {
                    self.drives.push(1);
                    self.drives.extend_from_slice(&material_bytes(&values));
                }
                None => self.drives.push(0),
            }
        }
        self.live.clear();
        self.live.extend(draw.textures.iter().map(|texture| {
            let seen = texture
                .image
                .filter(|image| image.owner().is(owner))
                .map(Image::seen);
            (seen, texture.on.map(str::to_owned), texture.region)
        }));
    }

    /// Fills in the layers the draw is into, as they hold now.
    fn hold(&mut self, target: &Image, view_depth: Option<&Image>, how: &DrawAs<'_>) {
        self.target = Arc::downgrade(target.identity());
        self.held.clear();
        self.held.push(target.seen());
        self.held.extend(view_depth.map(Image::seen));
        let surface = match how {
            DrawAs::LayerWithSurface(layers) => Some(layers),
            _ => None,
        };
        if let Some(layers) = surface {
            self.held.extend(layers.iter().map(|layer| layer.seen()));
        }
        self.beside = (view_depth.is_some(), surface.is_some());
    }
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.target.ptr_eq(&other.target)
            && self.held == other.held
            && self.beside == other.beside
            && self.model.ptr_eq(&other.model)
            && self.posed == other.posed
            && self.samples == other.samples
            && self.post == other.post
            && self.frame == other.frame
            && self.maps == other.maps
            && self.chained == other.chained
            && self.drives == other.drives
            && self.live == other.live
    }
}

/// Material bind groups with live textures in place of their maps'.
struct LiveBinds {
    /// The textures they bind, by slot: a source's mip chain, or the transparent
    /// stand-in.
    textures: Vec<wgpu::Texture>,
    /// The groups, and what each texture is on.
    set: Arc<LiveSet>,
}

/// Which live texture each part of a model takes, and the bind groups that bind them.
pub(crate) struct LiveSet {
    /// What each texture is on, by slot: a material's, a node's or a mesh's name, or
    /// `None` for every part no other names, and which of its maps it takes the place
    /// of.
    on: Vec<OnMap>,
    /// The region of its parts' texture coordinates each spans, by slot.
    regions: Vec<Option<[f32; 4]>>,
    /// One per material and set of slots some part takes: that material's group with
    /// the slots' textures in place of its maps', and the uniform it binds, which a draw
    /// that drives the material writes.
    binds: Vec<(usize, Taken, wgpu::BindGroup, wgpu::Buffer)>,
}

impl LiveSet {
    /// The group `p` binds, when it takes a live texture.
    fn bind(&self, p: &GpuPrimitive, materials: &[GpuMaterial]) -> Option<&wgpu::BindGroup> {
        let name = &materials.get(p.material)?.name;
        let taken = taken(&self.on, name, &p.names);
        if taken == NOT_TAKEN {
            return None;
        }
        self.binds
            .iter()
            .find(|(material, at, ..)| *material == p.material && *at == taken)
            .map(|(_, _, bind, _)| bind)
    }

    /// The uniforms of material `material`'s groups, with the slots each takes.
    fn uniforms(&self, material: usize) -> impl Iterator<Item = (Taken, &wgpu::Buffer)> {
        self.binds
            .iter()
            .filter(move |(m, ..)| *m == material)
            .map(|(_, taken, _, uniform)| (*taken, uniform))
    }
}

/// Which of a material's maps a live texture takes the place of.
pub use jstream_protocol::TextureMap;

/// The index of `map`'s view among a material's ([`GpuMaterial::views`]) and of its
/// coordinates in the material's uniform.
fn map_view(map: TextureMap) -> usize {
    match map {
        TextureMap::BaseColor => 0,
        TextureMap::Normal => 2,
        TextureMap::Emissive => 4,
    }
}

/// The slots of the live textures a part takes, one for each map, in
/// [`TextureMap::ALL`]'s order (base colour, emissive, normal).
type Taken = [Option<usize>; 3];

/// A part that takes no live texture.
const NOT_TAKEN: Taken = [None; 3];

/// The slots a part with `material`'s name and `names` (its node's and mesh's) takes, of
/// textures on `on`: for each map, the first of that map's textures that names one of
/// them, else the first of them that names nothing.
/// Each live texture's part name (`on`) and the map it takes the place of.
type OnMap = (Option<String>, TextureMap);

fn taken(on: &[OnMap], material: &str, names: &[String]) -> Taken {
    TextureMap::ALL.map(|map| {
        let of = || {
            on.iter()
                .enumerate()
                .filter(move |(_, (_, m))| *m == map)
                .map(|(slot, (on, _))| (slot, on.as_deref()))
        };
        of().find(|(_, on)| {
            on.is_some_and(|on| on == material || names.iter().any(|name| name == on))
        })
        .or_else(|| of().find(|(_, on)| on.is_none()))
        .map(|(slot, _)| slot)
    })
}

/// A material's uniform `values` with live textures in place of its maps, the slots
/// `taken` of textures over `regions` of the texture coordinates (`[x, y, width,
/// height]`; `None` spans all of them). Each is a picture in premultiplied
/// linear light, read through the first set of coordinates within its region. A live
/// base colour is marked as such (`card.y`); a live normal map is marked too
/// (`card.z`), since the shader reads it as a file's normal map holds it, and turns
/// normal mapping on at full scale where the file has none; a live emissive map glows
/// at full strength where the file's material doesn't glow.
fn live_values(
    mut values: [f32; MATERIAL_VALUES],
    taken: Taken,
    regions: &[Option<[f32; 4]>],
) -> [f32; MATERIAL_VALUES] {
    for (map, slot) in TextureMap::ALL.into_iter().zip(taken) {
        let Some(slot) = slot else {
            continue;
        };
        let [x, y, width, height] = regions
            .get(slot)
            .copied()
            .flatten()
            .filter(|r| r.iter().all(|v| v.is_finite()) && r[2] > 0.0 && r[3] > 0.0)
            .unwrap_or([0.0, 0.0, 1.0, 1.0]);
        let row = [1.0 / width, 1.0 / height, -x / width, -y / height];
        match map {
            TextureMap::BaseColor => {
                values[17] = 1.0;
                values[20..24].copy_from_slice(&row);
            }
            TextureMap::Normal | TextureMap::Emissive => {
                let at = 24 + map_view(map) * UV_VALUES;
                values[at..at + UV_VALUES]
                    .copy_from_slice(&[row[0], 0.0, row[2], 0.0, 0.0, row[1], row[3], 0.0]);
                if map == TextureMap::Normal {
                    values[18] = 1.0;
                    if values[7] < 0.5 {
                        values[7] = 1.0;
                        values[10] = 1.0;
                    }
                } else if values[4..7].iter().all(|v| *v <= 0.0) {
                    values[4..7].copy_from_slice(&[1.0; 3]);
                }
            }
        }
    }
    values
}

struct GpuPrimitive {
    /// Its two vertex streams ([`vertex_streams`]), the second from `rest_at`.
    vertices: wgpu::Buffer,
    rest_at: u64,
    /// Its depth is drawn from its positions alone (`vs_position`): no rig or morph
    /// target moves it and its material is opaque, which reads no texture for depth.
    lean: bool,
    indices: wgpu::Buffer,
    /// 16-bit for a primitive of up to 65,536 vertices, else 32-bit.
    index_format: wgpu::IndexFormat,
    index_count: u32,
    material: usize,
    /// The middle of its vertices' bounds, which a blended primitive sorts by.
    center: [f32; 3],
    /// The most texture coordinates (in units of a whole texture's side, by area) one
    /// unit of the model's surface spans, over its triangles: how finely a live
    /// texture is sampled where the model is drawn. 0 for a primitive with
    /// no surface or no texture coordinates.
    texel_density: f32,
    /// The names, in the file, of its node and mesh, which a live texture can be on.
    names: Vec<String>,
    /// The box of its vertices, in the model's space.
    bounds: SolidBounds,
    /// Its own pose bind group, when its morph targets are blended in by its rig's
    /// weights as a clip plays: the model's palette and its deltas. `None`
    /// draws with the model's.
    pose: Option<wgpu::BindGroup>,
}

impl GpuPrimitive {
    /// Binds its two vertex streams, which every model pipeline reads from the first
    /// two slots: a [`Self::lean`] depth pipeline the first alone.
    fn bind_vertices(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_vertex_buffer(0, self.vertices.slice(..self.rest_at));
        pass.set_vertex_buffer(1, self.vertices.slice(self.rest_at..));
    }
}

struct GpuMaterial {
    bind: wgpu::BindGroup,
    blended: bool,
    /// Both faces drawn: no face is culled, and the shader turns a back face's normal
    /// over.
    double_sided: bool,
    /// Its name in the file, which a [`MaterialDrive`] and a live texture name it by.
    name: String,
    /// Its uniform as uploaded, which a draw that drives it changes and a later one
    /// that doesn't puts back.
    values: [f32; MATERIAL_VALUES],
    uniform: wgpu::Buffer,
    /// Whether its uniform holds a drive's values instead of `values`.
    driven: std::sync::atomic::AtomicBool,
    /// Whether its live texture's uniform does.
    live_driven: std::sync::atomic::AtomicBool,
    /// Its textures' views, to bind it again with a live texture.
    views: [wgpu::TextureView; 5],
    /// The samplers its textures are read with, in the order of `views`.
    samplers: [wgpu::Sampler; 5],
}

/// How many `f32`s a material's uniform holds: six `vec4`, then two for each of its five
/// textures' coordinates ([`uv_values`]).
const MATERIAL_VALUES: usize = 24 + 5 * UV_VALUES;

/// The `f32`s of one texture's coordinates in a material's uniform: its transform's two
/// rows, the first ending in the set it reads (0 or 1) and the second in 0.
const UV_VALUES: usize = 8;

/// The uniform values of `texture`'s coordinates: which set, and moved how (glTF's
/// `KHR_texture_transform`). The first set as it is for no texture, or a transform that
/// isn't finite.
fn uv_values(texture: Option<TextureRef>) -> [f32; UV_VALUES] {
    let (set, m) = texture.map_or((0.0, UV_IDENTITY), |t| {
        let m = if t.transform.iter().all(|v| v.is_finite()) {
            t.transform
        } else {
            UV_IDENTITY
        };
        (if t.set == 1 { 1.0 } else { 0.0 }, m)
    });
    [m[0], m[1], m[2], set, m[3], m[4], m[5], 0.0]
}

/// How one placement of a model changes some of its materials as it draws them, by
/// motion modifiers on its source's settings. Nothing is stored:
/// the next draw that doesn't drive a material draws it as the file has it. Each value
/// is added: colours as a fraction of full to each of their sRGB red, green and blue,
/// kept within 0 and full, the rest kept within their ranges.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MaterialDrive<'a> {
    /// The materials it changes, by their name in the file; `None` for every material.
    pub material: Option<&'a str>,
    /// Added to the base colour (its alpha stays).
    pub color: f32,
    /// Added to metalness, kept within 0 and 1.
    pub metallic: f32,
    /// Added to roughness, kept within 0 and 1.
    pub roughness: f32,
    /// Added to the glow's colour, at its own brightness.
    pub emissive: f32,
    /// Added to the glow's strength, a multiplier that is 1 at rest, kept within 0 and
    /// [`MAX_EMISSIVE_STRENGTH`].
    pub emissive_strength: f32,
    /// Replaces the base colour, straight sRGB 0 to 1, before `color` adds to it (its
    /// alpha stays). The last drive that sets one wins.
    pub set_color: Option<[f32; 3]>,
    /// Replaces the glow's colour, straight sRGB 0 to 1, at its own brightness, before
    /// `emissive` adds to it.
    pub set_emissive: Option<[f32; 3]>,
    /// Replaces the glow's strength, the multiplier that is 1 at rest, before
    /// `emissive_strength` adds to it. The last drive that sets one wins.
    pub set_emissive_strength: Option<f32>,
}

/// The most a [`MaterialDrive`] multiplies a material's glow by.
pub const MAX_EMISSIVE_STRENGTH: f32 = 64.0;

impl MaterialDrive<'_> {
    /// Whether it changes `name`.
    fn reaches(&self, name: &str) -> bool {
        self.material.is_none_or(|m| m == name)
    }
}

/// `values`, a material's uniform, with `drives`' sums applied, or `None` when they
/// add nothing to it.
fn driven_values(
    values: &[f32; MATERIAL_VALUES],
    name: &str,
    drives: &[MaterialDrive<'_>],
) -> Option<[f32; MATERIAL_VALUES]> {
    let mut add = MaterialDrive::default();
    for d in drives.iter().filter(|d| d.reaches(name)) {
        add.color += d.color;
        add.metallic += d.metallic;
        add.roughness += d.roughness;
        add.emissive += d.emissive;
        add.emissive_strength += d.emissive_strength;
        add.set_color = d.set_color.or(add.set_color);
        add.set_emissive = d.set_emissive.or(add.set_emissive);
        add.set_emissive_strength = d.set_emissive_strength.or(add.set_emissive_strength);
    }
    if add == MaterialDrive::default() {
        return None;
    }
    let mut out = *values;
    // Base colour, linear: set, then lightened in sRGB, as a colour setting is.
    if let Some(color) = add.set_color {
        for (v, c) in out[0..3].iter_mut().zip(color) {
            *v = srgb_to_linear(c.clamp(0.0, 1.0));
        }
    }
    for v in &mut out[0..3] {
        *v = srgb_to_linear((linear_to_srgb(*v) + add.color).clamp(0.0, 1.0));
    }
    // Emission may exceed 1: set and lightened at its own brightness, then scaled.
    let peak = out[4..7].iter().copied().fold(0.0f32, f32::max).max(1.0);
    if let Some(color) = add.set_emissive {
        for (v, c) in out[4..7].iter_mut().zip(color) {
            *v = srgb_to_linear(c.clamp(0.0, 1.0)) * peak;
        }
    }
    let strength = (add.set_emissive_strength.unwrap_or(1.0) + add.emissive_strength)
        .clamp(0.0, MAX_EMISSIVE_STRENGTH);
    for v in &mut out[4..7] {
        let lifted = srgb_to_linear((linear_to_srgb(*v / peak) + add.emissive).clamp(0.0, 1.0));
        *v = lifted * peak * strength;
    }
    out[8] = (out[8] + add.metallic).clamp(0.0, 1.0);
    out[9] = (out[9] + add.roughness).clamp(0.0, 1.0);
    out.iter().all(|v| v.is_finite()).then_some(out)
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// A shared scene pass's steps recorded into one command buffer, submitted together
/// ([`ModelRuntime::begin_batch`]): one submit for the pass rather than one a step.
struct Batch {
    /// Made on its first step: every encoder the device makes stays in its pool, each
    /// holding the most commands it once recorded, so a pass with no steps, or
    /// a batch cut short by a draw of its own, makes none.
    encoder: Option<crate::gpu::WorkEncoder>,
    /// The frame uniform's slots its steps took, after slot 0.
    used: u32,
    /// Each model whose materials a step wrote, by upload, with what it wrote
    /// ([`written_materials`]).
    written: Vec<(usize, u64)>,
}

impl Batch {
    fn new() -> Self {
        Self {
            encoder: None,
            used: 0,
            written: Vec::new(),
        }
    }

    /// The batch's encoder, made now if no step has recorded into it yet.
    fn encoder(&mut self, gpu: &Gpu) -> &mut crate::gpu::WorkEncoder {
        self.encoder
            .get_or_insert_with(|| gpu.work_encoder("jstream-render-model-shared"))
    }

    /// Submits what it holds, if anything, and empties it for the steps after. The
    /// caller holds the submit lock.
    fn submit(&mut self, gpu: &Gpu) {
        if let Some(encoder) = self.encoder.take() {
            gpu.submit_work(encoder);
        }
        self.used = 0;
        self.written.clear();
    }

    /// Whether a step of the model uploaded as `model` that writes `written` would
    /// change what an earlier step of the batch drew it with.
    fn conflicts(&self, model: usize, written: u64) -> bool {
        self.written
            .iter()
            .any(|&(other, was)| other == model && was != written)
    }
}

/// What a draw of `model` with `drives` writes into its materials' uniforms, and its
/// live textures' regions, as one hash: two draws that write the same can share a
/// submit.
fn written_materials(
    model: &Uploaded,
    drives: &[MaterialDrive<'_>],
    live: Option<&LiveSet>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for m in &model.materials {
        let values = driven_values(&m.values, &m.name, drives).unwrap_or(m.values);
        for value in values {
            value.to_bits().hash(&mut hasher);
        }
    }
    if let Some(live) = live {
        for region in &live.regions {
            region.map(|r| r.map(f32::to_bits)).hash(&mut hasher);
        }
        live.on.hash(&mut hasher);
    }
    hasher.finish()
}

/// Writes a draw's material drives into `model`'s uniforms, and
/// puts back the last draw's: each draw submits on its own, or in a batch where no other
/// draw wrote this model's materials otherwise, so a write lands before its draw only.
/// A material with a live texture binds its own uniform, driven
/// the same way.
fn write_materials(
    gpu: &Gpu,
    model: &Uploaded,
    drives: &[MaterialDrive<'_>],
    live: Option<&LiveSet>,
) {
    for (index, m) in model.materials.iter().enumerate() {
        use std::sync::atomic::Ordering;
        let driven = driven_values(&m.values, &m.name, drives);
        match driven {
            Some(values) => {
                gpu.queue
                    .write_buffer(&m.uniform, 0, &material_bytes(&values));
                m.driven.store(true, Ordering::Relaxed);
            }
            None => {
                if m.driven.swap(false, Ordering::Relaxed) {
                    gpu.queue
                        .write_buffer(&m.uniform, 0, &material_bytes(&m.values));
                }
            }
        }
        let Some(live) = live else {
            continue;
        };
        let was = m.live_driven.swap(driven.is_some(), Ordering::Relaxed);
        if driven.is_some() || was {
            for (taken, uniform) in live.uniforms(index) {
                let values = live_values(driven.unwrap_or(m.values), taken, &live.regions);
                gpu.queue.write_buffer(uniform, 0, &material_bytes(&values));
            }
        }
    }
}

/// `values` as the bytes of a uniform, on the stack.
fn material_bytes(values: &[f32; MATERIAL_VALUES]) -> [u8; MATERIAL_VALUES * 4] {
    bytemuck::cast(*values)
}

/// The texels of a `size` target that a model with `bounds` can cover when drawn through
/// `clip` (a model-to-clip matrix, column-major), with a texel of margin, clipped: the
/// box of its bounds' eight corners. `None` when a corner is at or behind the viewer,
/// where the box has no end, or isn't finite. Empty for a model off the target.
fn drawn_box(clip: &[[f32; 4]; 4], bounds: SolidBounds, size: (u32, u32)) -> Option<Region> {
    let (width, height) = (f64::from(size.0), f64::from(size.1));
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for corner in 0..8 {
        let pick = |bit: usize, axis: usize| {
            f64::from(if corner & (1 << bit) == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            })
        };
        let at = [pick(0, 0), pick(1, 1), pick(2, 2), 1.0];
        let row = |r: usize| (0..4).map(|c| f64::from(clip[c][r]) * at[c]).sum::<f64>();
        let (x, y, w) = (row(0), row(1), row(3));
        if !(w > 1e-6 && x.is_finite() && y.is_finite()) {
            return None;
        }
        let (px, py) = ((x / w * 0.5 + 0.5) * width, (0.5 - y / w * 0.5) * height);
        x0 = x0.min(px);
        y0 = y0.min(py);
        x1 = x1.max(px);
        y1 = y1.max(py);
    }
    let low = |v: f64, side: f64| (v.floor() - 1.0).clamp(0.0, side) as u32;
    let high = |v: f64, side: f64| (v.ceil() + 1.0).clamp(0.0, side) as u32;
    let (x0, y0) = (low(x0, width), low(y0, height));
    let (x1, y1) = (high(x1, width), high(y1, height));
    Some(Region {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
    })
}

/// Whether `draw`, drawn through its camera into `target`, can't reach any of the
/// target's texels: the box of its bounds' eight corners, projected as
/// [`ModelRuntime::draw_as`] projects them, lies wholly off the target, or every corner
/// is at or behind the viewer. False whenever that can't be told: a 2D placement, a
/// rigged model (its pose can take it past its bounds), or a placement that isn't
/// drawable, which the draw itself then reports. A shared scene pass leaves such a model
/// out of the target it draws, which shows nothing of it (its shadows and what other
/// views see of it are drawn by their own passes).
pub(crate) fn off_target(draw: &ModelDraw<'_>, target: &Image) -> bool {
    let model = &draw.model.inner;
    let Some(camera) = draw.camera else {
        return false;
    };
    if model.pose.is_some() {
        return false;
    }
    let window = target.window();
    let canvas = match window {
        Some(window) => Canvas {
            width: window.canvas.0,
            height: window.canvas.1,
        },
        None => canvas_of(target),
    };
    let Ok(view) = camera.view(canvas) else {
        return false;
    };
    let Ok(solid) = draw.geometry.solid(model.bounds, Some(&view)) else {
        return false;
    };
    // The depth scale doesn't move a projected point, so any will do.
    let clip = solid.clip_matrix(canvas, 0.45);
    let clip = match window {
        Some(window) => windowed(clip, window, target.extent()),
        None => clip,
    };
    if behind_viewer(&clip, model.bounds) {
        return true;
    }
    drawn_box(&clip, model.bounds, (target.width(), target.height()))
        .is_some_and(|region| region.width == 0 || region.height == 0)
}

/// The texels of `target` that `draw`, drawn through its camera, can reach: the box of
/// its bounds' eight corners as [`ModelRuntime::draw_as`] projects them, a texel of
/// margin, clipped to the target (empty when it is off it). `None` when that can't be
/// told: no camera, a rigged model, a corner at or behind the viewer, or a placement
/// that can't be drawn.
pub(crate) fn seen_region(draw: &ModelDraw<'_>, target: &Image) -> Option<Region> {
    let model = &draw.model.inner;
    let camera = draw.camera?;
    if model.pose.is_some() {
        return None;
    }
    let window = target.window();
    let canvas = match window {
        Some(window) => Canvas {
            width: window.canvas.0,
            height: window.canvas.1,
        },
        None => canvas_of(target),
    };
    let view = camera.view(canvas).ok()?;
    let solid = draw.geometry.solid(model.bounds, Some(&view)).ok()?;
    let clip = solid.clip_matrix(canvas, 0.45);
    let clip = match window {
        Some(window) => windowed(clip, window, target.extent()),
        None => clip,
    };
    drawn_box(&clip, model.bounds, (target.width(), target.height()))
}

/// The nearest and farthest `w` (distance along the viewing axis) of the eight corners
/// of `draw`'s bounds, seen through its camera as on `target`. `None` when that can't be
/// told: no camera, a rigged model (its pose can take it past its bounds), or a
/// placement that can't be drawn.
pub(crate) fn view_reach(draw: &ModelDraw<'_>, target: &Image) -> Option<(f64, f64)> {
    let model = &draw.model.inner;
    let camera = draw.camera?;
    if model.pose.is_some() {
        return None;
    }
    let canvas = match target.window() {
        Some(window) => Canvas {
            width: window.canvas.0,
            height: window.canvas.1,
        },
        None => canvas_of(target),
    };
    let view = camera.view(canvas).ok()?;
    let solid = draw.geometry.solid(model.bounds, Some(&view)).ok()?;
    let clip = solid.clip_matrix(canvas, 0.45);
    let bounds = model.bounds;
    let ws = (0..8).map(|corner| {
        let pick = |bit: usize, axis: usize| {
            f64::from(if corner & (1 << bit) == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            })
        };
        let at = [pick(0, 0), pick(1, 1), pick(2, 2), 1.0];
        (0..4).map(|c| f64::from(clip[c][3]) * at[c]).sum::<f64>()
    });
    let (near, far) = ws.fold((f64::INFINITY, f64::NEG_INFINITY), |(n, f), w| {
        (n.min(w), f.max(w))
    });
    (near.is_finite() && far.is_finite()).then_some((near, far))
}

/// Whether every corner of `bounds` drawn through `clip` is at or behind the viewer,
/// where nothing of it can be seen.
fn behind_viewer(clip: &[[f32; 4]; 4], bounds: SolidBounds) -> bool {
    (0..8).all(|corner| {
        let pick = |bit: usize, axis: usize| {
            f64::from(if corner & (1 << bit) == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            })
        };
        let at = [pick(0, 0), pick(1, 1), pick(2, 2), 1.0];
        let w = (0..4).map(|c| f64::from(clip[c][3]) * at[c]).sum::<f64>();
        w <= 1e-6
    })
}

/// Whether primitive `p` of `model` lies wholly outside the view `clip` takes the
/// model to: every corner of its box past one side of the clip volume, or
/// behind the viewer. Each side is a half-space of clip space, so a box whose corners
/// are all past one holds no point inside the volume. A rigged or morphed primitive is
/// never left out, since its pose can take it past its box; nor is any when `clip`
/// isn't finite.
fn culled(model: &Uploaded, p: &GpuPrimitive, clip: &[[f32; 4]; 4]) -> bool {
    model.pose.is_none() && p.pose.is_none() && box_outside(p.bounds, clip)
}

/// Whether every corner of `bounds`, taken through `clip`, is past one side of the clip
/// volume or behind the viewer ([`culled`]); false when a corner isn't finite.
fn box_outside(bounds: SolidBounds, clip: &[[f32; 4]; 4]) -> bool {
    // A little past each side, for a temporal pass's jitter of under a pixel.
    const SLACK: f64 = 1.01;
    let mut out = [true; 5];
    for corner in 0..8 {
        let pick = |bit: usize, axis: usize| {
            f64::from(if corner & (1 << bit) == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            })
        };
        let at = [pick(0, 0), pick(1, 1), pick(2, 2), 1.0];
        let row = |r: usize| (0..4).map(|c| f64::from(clip[c][r]) * at[c]).sum::<f64>();
        let (x, y, w) = (row(0), row(1), row(3));
        if !(x.is_finite() && y.is_finite() && w.is_finite()) {
            return false;
        }
        let reach = w.abs() * SLACK;
        let past = [x > reach, x < -reach, y > reach, y < -reach, w <= 0.0];
        for (side, past) in out.iter_mut().zip(past) {
            *side &= past;
        }
        if !out.iter().any(|side| *side) {
            return false;
        }
    }
    out.iter().any(|side| *side)
}

/// `clip`, which takes a model to the clip space of the whole canvas of `window`, cut to
/// the part `window` holds, `extent` canvas pixels across: that part's clip space spans
/// what the whole canvas's did over it.
fn windowed(clip: [[f32; 4]; 4], window: Window, extent: (u32, u32)) -> [[f32; 4]; 4] {
    let (canvas_w, canvas_h) = (window.canvas.0 as f32, window.canvas.1 as f32);
    let (w, h) = (extent.0.max(1) as f32, extent.1.max(1) as f32);
    let (x, y) = (window.x as f32, window.y as f32);
    // x' = x W / w + (W - 2 x0 - w) / w, y' = y H / h + (h - H + 2 y0) / h, in NDC.
    let scale = [canvas_w / w, canvas_h / h];
    let shift = [(canvas_w - 2.0 * x - w) / w, (h - canvas_h + 2.0 * y) / h];
    let mut out = clip;
    for column in &mut out {
        let last = column[3];
        for axis in 0..2 {
            column[axis] = column[axis] * scale[axis] + last * shift[axis];
        }
    }
    out
}

/// The most texture coordinates, by area, one unit of `primitive`'s surface spans over
/// its triangles: `sqrt(uv area / area)`, the largest of any triangle that has an area.
fn texel_density(primitive: &jstream_media::model::Primitive) -> f32 {
    let mut most = 0.0_f32;
    for triangle in primitive.indices.chunks_exact(3) {
        let at = |i: u32| primitive.vertices.get(i as usize);
        let (Some(a), Some(b), Some(c)) = (at(triangle[0]), at(triangle[1]), at(triangle[2]))
        else {
            continue;
        };
        let e1 = [0, 1, 2].map(|k| f64::from(b.position[k] - a.position[k]));
        let e2 = [0, 1, 2].map(|k| f64::from(c.position[k] - a.position[k]));
        let cross = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let area = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        let u1 = [0, 1].map(|k| f64::from(b.uv[k] - a.uv[k]));
        let u2 = [0, 1].map(|k| f64::from(c.uv[k] - a.uv[k]));
        let uv_area = (u1[0] * u2[1] - u1[1] * u2[0]).abs();
        if area > 1e-12 && uv_area.is_finite() {
            let density = (uv_area / area).sqrt() as f32;
            if density.is_finite() {
                most = most.max(density);
            }
        }
    }
    most
}

/// How many texels of live texture `slot` of `texels`, of textures on `on`, one pixel of
/// `model`, drawn through `clip` on a canvas of `canvas`, spans where it is drawn
/// largest: over the parts that take it, the densest texture
/// coordinates of each against the most pixels a unit of it covers at any corner of
/// its bounds (the model's, for a rigged model, whose parts its pose moves). 0 when it
/// can't be told (a corner at or behind the viewer, or no such part), so the texture is
/// needed whole.
fn live_minification(
    model: &Uploaded,
    (on, slot, region): (&[OnMap], usize, Option<[f32; 4]>),
    clip: &[[f32; 4]; 4],
    canvas: Canvas,
    texels: (u32, u32),
) -> f32 {
    let (width, height) = (f64::from(canvas.width), f64::from(canvas.height));
    let row = |r: usize| [0, 1, 2, 3].map(|c| f64::from(clip[c][r]));
    let (rx, ry, rw) = (row(0), row(1), row(3));
    let length = |r: &[f64; 4]| (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    let side = (f64::from(texels.0) * f64::from(texels.1)).sqrt();
    // A picture over a region of the coordinates is spread that much thinner.
    let spanned = region.map_or(1.0, |[_, _, w, h]| (f64::from(w) * f64::from(h)).sqrt());
    let mut least = f64::INFINITY;
    for p in &model.primitives {
        let taken = model
            .materials
            .get(p.material)
            .map(|m| taken(on, &m.name, &p.names));
        if !taken.is_some_and(|taken| taken.contains(&Some(slot))) || p.texel_density <= 0.0 {
            continue;
        }
        let bounds = if model.pose.is_some() {
            model.bounds
        } else {
            p.bounds
        };
        let mut pixels = 0.0_f64;
        for corner in 0..8 {
            let pick = |bit: usize, axis: usize| {
                f64::from(if corner & (1 << bit) == 0 {
                    bounds.min[axis]
                } else {
                    bounds.max[axis]
                })
            };
            let at = [pick(0, 0), pick(1, 1), pick(2, 2), 1.0];
            let dot = |r: &[f64; 4]| r.iter().zip(&at).map(|(a, b)| a * b).sum::<f64>();
            let w = dot(&rw);
            if w.is_nan() || w <= 1e-6 {
                return 0.0;
            }
            // A projected point moves by at most (|row| + |ndc| |w row|) / w per unit.
            let (x, y) = (dot(&rx) / w, dot(&ry) / w);
            let across = (length(&rx) + x.abs() * length(&rw)) / w * width / 2.0;
            let down = (length(&ry) + y.abs() * length(&rw)) / w * height / 2.0;
            pixels = pixels.max(across).max(down);
        }
        least = least.min(f64::from(p.texel_density) * side / spanned / pixels);
    }
    if least.is_finite() && least > 0.0 {
        least as f32
    } else {
        0.0
    }
}

/// The smallest region holding `a` and `b`; an empty one adds nothing.
fn union(a: Region, b: Region) -> Region {
    if a.width == 0 || a.height == 0 {
        return b;
    }
    if b.width == 0 || b.height == 0 {
        return a;
    }
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Region {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// Which uploaded model a [`GpuModel`] was ([`GpuModel::seen`]). It doesn't keep the
/// model's buffers alive, and it never matches another upload, even one made where a
/// dropped one was.
#[derive(Clone, Debug)]
pub struct SeenModel(std::sync::Weak<Uploaded>);

impl PartialEq for SeenModel {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Weak::ptr_eq(&self.0, &other.0)
    }
}

impl GpuModel {
    /// The upload this is, by address: one for every clone of it.
    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.inner).addr()
    }

    /// Whether `other` is this upload, or a clone of it: drawn in one batch, both read the
    /// one pose written last ([`crate::Compositor::pose_model`]).
    pub fn same_upload(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Each texture's format as uploaded.
    #[cfg(test)]
    pub(crate) fn texture_formats(&self) -> Vec<wgpu::TextureFormat> {
        self.inner
            .formats
            .iter()
            .map(|(format, _)| *format)
            .collect()
    }

    /// Each texture's size as uploaded.
    #[cfg(test)]
    pub(crate) fn texture_sizes(&self) -> Vec<(u32, u32)> {
        self.inner.formats.iter().map(|(_, size)| *size).collect()
    }

    /// Which upload this is, to tell later whether a model is still the same one.
    pub fn seen(&self) -> SeenModel {
        SeenModel(Arc::downgrade(&self.inner))
    }

    /// The version of the model it was uploaded from
    /// ([`jstream_media::model::Model::version`]).
    pub fn version(&self) -> u64 {
        self.inner.version
    }

    /// The model's bounds, in its own space.
    pub fn bounds(&self) -> SolidBounds {
        self.inner.bounds
    }

    /// Whether any primitive is opaque or masked. Those write the shared depth even
    /// when the model also has a blended material.
    pub(crate) fn has_opaque(&self) -> bool {
        self.inner.primitives.iter().any(|primitive| {
            !self
                .inner
                .materials
                .get(primitive.material)
                .is_some_and(|material| material.blended)
        })
    }

    /// Whether any primitive is blended. Those write no shared depth, so a
    /// view depth takes them from [`crate::Compositor::draw_model_blended_depth`].
    pub fn has_blended(&self) -> bool {
        self.inner.primitives.iter().any(|primitive| {
            self.inner
                .materials
                .get(primitive.material)
                .is_some_and(|material| material.blended)
        })
    }

    /// `(view depth, primitive)` of the blended primitives a shared pass draws after
    /// the opaque ones. `force` includes the opaque materials too.
    pub(crate) fn transparent_order(&self, solid: &Solid, force: bool) -> Vec<(f64, usize)> {
        self.inner
            .primitives
            .iter()
            .enumerate()
            .filter_map(|(index, primitive)| {
                let blended = self
                    .inner
                    .materials
                    .get(primitive.material)
                    .is_some_and(|material| material.blended);
                (force || blended).then_some((solid.in_view(primitive.center)[2], index))
            })
            .collect()
    }

    /// The box of a `canvas` that this model, placed at `geometry` and seen through
    /// `camera` (none in a 2D scene), can draw into, as its layer's content is told:
    /// its bounds' eight corners projected, with a pixel of margin, clipped to the
    /// canvas, as `[x, y, width, height]` in canvas pixels. `None` when that can't be
    /// told: a rigged model, whose pose can take it past its bounds, a corner at or
    /// behind the viewer, or a placement that isn't drawable.
    pub fn seen_box(
        &self,
        geometry: ItemGeometry,
        camera: Option<SceneCamera>,
        canvas: (u32, u32),
    ) -> Option<[u32; 4]> {
        let model = &self.inner;
        if model.pose.is_some() {
            return None;
        }
        let size = Canvas {
            width: canvas.0,
            height: canvas.1,
        };
        let view = match camera {
            Some(camera) => Some(camera.view(size).ok()?),
            None => None,
        };
        let solid = geometry.solid(model.bounds, view.as_ref()).ok()?;
        // The depth scale doesn't move a projected point, so any will do.
        let clip = solid.clip_matrix(size, 0.45);
        let region = drawn_box(&clip, model.bounds, canvas)?;
        Some([region.x, region.y, region.width, region.height])
    }
}

impl std::fmt::Debug for GpuModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuModel")
            .field("version", &self.inner.version)
            .field("primitives", &self.inner.primitives.len())
            .finish_non_exhaustive()
    }
}

/// One model in a 3D scene's shared colour and depth pass.
#[derive(Clone, Copy, Debug)]
pub struct SharedModel<'a> {
    /// The model, its pose and its lighting, as [`crate::Compositor::draw_model`] takes them.
    pub draw: ModelDraw<'a>,
    /// The item's opacity, 0 to 4. It scales every fragment. Under 1, every primitive is
    /// drawn as a transparent one: tested, and not written.
    pub opacity: f32,
    /// The item's blend. [`BlendMode::Additive`] adds the fragment, and every primitive
    /// is then transparent; other modes composite it source-over.
    pub blend: BlendMode,
    /// Whether the model reflects its scene (lit by it, reflections not turned off), so
    /// a pass that writes its scene's surface buffer writes this model's surface there.
    /// One that doesn't leaves no surface where it is
    /// nearest.
    pub reflects: bool,
}

impl SharedModel<'_> {
    /// Whether the whole item is drawn as transparent primitives: under full opacity, or
    /// additive. Such an item writes no depth, so what is behind it still shows.
    pub fn is_transparent(&self) -> bool {
        self.opacity < 1.0 || self.blend == BlendMode::Additive
    }
}

/// One placement of a model: what [`crate::Compositor::draw_model`] draws.
#[derive(Clone, Copy, Debug)]
pub struct ModelDraw<'a> {
    /// The model. It must have been uploaded by the compositor that draws it.
    pub model: &'a GpuModel,
    /// The item's geometry: the model's pose.
    pub geometry: ItemGeometry,
    /// The camera of the 3D scene the item is in, or `None` in a 2D scene.
    pub camera: Option<SceneCamera>,
    /// How it is lit.
    pub lighting: Lighting,
    /// The lights of the scene the item is in, which light the model in place of the
    /// studio rig, or `None` for `lighting`'s own. A caller passes
    /// `Some` only for a model whose source asks to be lit by its scene, in the scene's
    /// stacking order before any depth sort; the first [`MAX_SCENE_LIGHTS`] that aren't
    /// ambient shade it, lit or not, and the caller logs any it drops. Only a 3D scene
    /// has them: without a `camera` they are ignored and `lighting` applies. An `unlit`
    /// model, and an unlit material, ignore them too.
    pub lights: Option<&'a [SceneLight]>,
    /// The shadow maps of `lights` that cast shadows, at most
    /// [`MAX_SHADOW_MAPS`]: each light's visibility at a fragment scales its light. Only
    /// a model lit by its scene uses them; empty for one that receives no shadows.
    pub shadows: &'a [ShadowMap<'a>],
    /// The scene's environment light: the sky a model lit by its
    /// scene takes its ambient light and reflections from, in place of the studio
    /// gradient. Ignored without `lights`.
    pub environment: Option<Environment<'a>>,
    /// A floor the model is cut at: nothing of it at or below the
    /// plane `y = floor` of the scene's space (y down) is drawn, or written to its view
    /// depth, so a scene drawn mirrored in its floor shows only what stands above it.
    /// `None` draws all of it; ignored without a `camera`.
    pub floor: Option<f32>,
    /// How this placement changes the model's materials as it draws them;
    /// empty draws them as the file has them.
    pub materials: &'a [MaterialDrive<'a>],
    /// Other sources' pictures in place of base-colour textures,
    /// each sampled through a mip chain the compositor builds from it once
    /// per change: a part takes the first that is on its material, node or mesh, else
    /// the first that is on nothing in particular. Empty keeps the model's own textures.
    pub textures: &'a [LiveTexture<'a>],
    /// Another source's picture the model reflects, read as an
    /// equirectangular panorama as a scene's sky is: it replaces the studio
    /// environment, or for a model lit by its scene that scene's sky, for its
    /// reflections and ambient light. An unlit model ignores it.
    pub reflection: Option<&'a Image>,
    /// The reflection probe the model reads: inside its box the
    /// model reflects the probe's capture in place of the environment. Only a model lit
    /// by its scene reads one; `None` for none.
    pub probe: Option<ProbeLookup<'a>>,
}

/// A reflection probe's capture, as a surface reads it.
#[derive(Clone, Copy, Debug)]
pub struct ProbeLookup<'a> {
    /// The capture: an equirectangular panorama of the scene around `centre`, in the
    /// scene's axes, its centre along -z and up at its top, premultiplied with alpha
    /// where something was seen, as [`crate::Compositor::resample_probe`] draws it.
    pub image: &'a Image,
    /// The box's centre, in the scene's space, where the capture was taken.
    pub centre: [f32; 3],
    /// Half the box's size along the scene's x, y and z axes, in scene pixels.
    pub half: [f32; 3],
    /// How far inside its faces a surface fades from the environment to the probe, in
    /// scene pixels.
    pub fade: f32,
}

/// A source's picture on a model's surfaces.
#[derive(Clone, Copy, Debug)]
pub struct LiveTexture<'a> {
    /// The picture, made by the compositor that draws the model. `None` for a source
    /// that is missing or not drawing yet: the texture then reads transparent.
    pub image: Option<&'a Image>,
    /// What it is on, by name in the file: a material, a node or a mesh, whose parts'
    /// map it replaces ([`LiveTexture::map`]). `None` is on every part no other
    /// texture of the draw names.
    pub on: Option<&'a str>,
    /// The part of those parts' texture coordinates the whole picture spans, as
    /// `[x, y, width, height]` of the 0 to 1 square, for a file whose screens share one
    /// texture's coordinates (an atlas); `None` spans all of them.
    pub region: Option<[f32; 4]>,
    /// Which of those parts' maps it takes the place of: the base colour's, the normal
    /// map's or the emissive map's.
    pub map: TextureMap,
}

/// The bounds of the quad a lit card is shaded on: a unit square, flat.
const CARD_BOUNDS: SolidBounds = SolidBounds {
    min: [-0.5, -0.5, 0.0],
    max: [0.5, 0.5, 0.0],
};

/// A card lit by its 3D scene: what
/// [`crate::Compositor::light_card`] shades.
#[derive(Clone, Copy, Debug)]
pub struct CardDraw<'a> {
    /// The card's picture, flat in a layer: premultiplied linear light, as every layer
    /// is. It must have been made by the compositor that lights it.
    pub image: &'a Image,
    /// Where that layer sits in the scene: its box is the whole layer. Its fit mode and
    /// flips are ignored, since the layer already holds the picture as it is placed.
    pub geometry: ItemGeometry,
    /// The scene's camera, which the card's shading is seen from.
    pub camera: SceneCamera,
    /// As a model material's roughness, 0 to 1.
    pub roughness: f32,
    /// As a model material's metalness, 0 to 1.
    pub metalness: f32,
    /// How much of its own picture it adds back unlit, 0 to 4.
    pub emissive: f32,
    /// The scene's lights, as a `scene`-lit model receives them.
    pub lights: &'a [SceneLight],
    /// The shadow maps of `lights` it receives; empty for none.
    pub shadows: &'a [ShadowMap<'a>],
    /// The scene's environment light.
    pub environment: Option<Environment<'a>>,
    /// The reflection probe it reads, as a model does.
    pub probe: Option<ProbeLookup<'a>>,
}

/// The sky around a 3D scene, from its first environment light.
#[derive(Clone, Copy, Debug)]
pub struct Environment<'a> {
    /// The sky straight up, straight sRGB. Alpha is ignored.
    pub sky: Color,
    /// The sky at the horizon.
    pub horizon: Color,
    /// Below the horizon.
    pub ground: Color,
    /// Scales it: the light's intensity times its item's opacity.
    pub intensity: f32,
    /// How far it is spun about the vertical axis, in degrees: its item's turn.
    pub turn_deg: f32,
    /// How far it is pitched about the scene's x axis, in degrees: its item's tilt.
    pub tilt_deg: f32,
    /// How far it is rolled about the scene's z axis, in degrees: its item's rotation.
    pub roll_deg: f32,
    /// A picture that is the sky instead, as an equirectangular panorama: its centre
    /// straight ahead along -z, up at its top.
    pub image: Option<&'a Image>,
}

impl Environment<'_> {
    /// The camera's axes `[right, down, forward]` in the sky's own frame: each scene
    /// direction taken back through the sky's orientation, as an item's (the placement's
    /// order: roll about z, then turn about y, then tilt about x). The shaders
    /// read a direction's sky along these axes with no turn of their own, so the sky is
    /// oriented by all three of its item's angles and a turn alone spins it
    /// as before.
    #[must_use]
    pub fn sky_axes(&self, axes: [[f64; 3]; 3]) -> [[f32; 3]; 3] {
        let rad = |deg: f32| {
            if deg.is_finite() {
                f64::from(deg.clamp(-1.0e6, 1.0e6)).to_radians()
            } else {
                0.0
            }
        };
        let (tilt, turn, roll) = (rad(self.tilt_deg), rad(self.turn_deg), rad(self.roll_deg));
        axes.map(|[x, y, z]| {
            // The inverse of the item's rotation: undo the tilt, then the turn, then
            // the roll.
            let (s, c) = (-tilt).sin_cos();
            let (y, z) = (y * c - z * s, y * s + z * c);
            let (s, c) = (-turn).sin_cos();
            let (x, z) = (x * c + z * s, -x * s + z * c);
            let (s, c) = (-roll).sin_cos();
            let (x, y) = (x * c - y * s, x * s + y * c);
            [x as f32, y as f32, z as f32]
        })
    }
}

/// One light's shadow map: the scene's casters' view depth drawn
/// from the light, as [`crate::Compositor::render_view_depth`] and
/// [`crate::Compositor::draw_model_depth`] draw it through `camera` into a square
/// layer.
#[derive(Clone, Copy, Debug)]
pub struct ShadowMap<'a> {
    /// Which of [`ModelDraw::lights`] casts it.
    pub light: usize,
    /// The map: red holds `1 / w` of the nearest caster seen from the light.
    pub image: &'a Image,
    /// The light's view: a perspective view along its aim, seen on the map's canvas.
    pub camera: SceneCamera,
    /// How soft the shadow's edge is, 0 (hard) to 1.
    pub softness: f32,
}

/// What kind of light a [`SceneLight`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightKind {
    /// From its position in every direction, fading out to its range.
    Point,
    /// From its position along its aim, within its cone, fading out to its range.
    Spot,
    /// Along its aim from infinitely far, with no falloff.
    Directional,
    /// From everywhere: scales the model's environment for its ambient and reflected
    /// light. Ambient lights add up.
    Ambient,
}

/// One light of a scene, as its item places it, in the
/// scene's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLight {
    /// What kind it is.
    pub kind: LightKind,
    /// Where it is, in the scene's space (x right, y down, z toward the viewer), for a
    /// point or spot light: its item's centre and `depth_px`.
    pub position: [f64; 3],
    /// The direction it shines, in the scene's space, for a spot or directional light:
    /// its item's back normal. Need not be unit length; a zero aim lights nothing.
    pub aim: [f64; 3],
    /// Its colour, straight sRGB. Alpha is ignored.
    pub color: Color,
    /// Irradiance on a surface facing it, before falloff: the kind's `intensity` times its
    /// item's opacity. At or under 0 it lights nothing but still takes its slot. A light
    /// with a non-finite intensity, range, cone, softness or (point or spot) position
    /// lights nothing too.
    pub intensity: f32,
    /// Where a point or spot light has faded to nothing, in scene pixels; 0 never fades.
    pub range_px: f32,
    /// A spot light's full cone angle, in degrees.
    pub cone_deg: f32,
    /// The share of a spot light's cone, from its edge inward, over which it fades, 0 to 1.
    pub softness: f32,
}

/// The pipelines, layouts and shared resources the model draw needs, and the depth
/// target it reuses.
pub(crate) struct ModelRuntime {
    material_layout: wgpu::BindGroupLayout,
    frame_layout: wgpu::BindGroupLayout,
    /// A rig's palette, read by the vertex shader.
    pose_layout: wgpu::BindGroupLayout,
    /// The palette of a model without a rig: one identity, which no vertex weighs, and
    /// no morph targets.
    rest_pose: wgpu::BindGroup,
    /// A morph buffer of no targets, which every pose bind group of a
    /// primitive without its own binds.
    no_morph: wgpu::Buffer,
    /// The frame bind group with the shadow maps and environment picture of the last
    /// draw that had any, and their textures, so a steady frame makes no bind group.
    /// Held with the tick it was last drawn with, since its textures stay alive while it
    /// is: [`Self::trim`] lets it go once idle.
    shadow_bind: Option<(
        [Option<wgpu::Texture>; FRAME_TEXTURES],
        wgpu::BindGroup,
        u64,
    )>,
    /// The layer's pipelines at each sample count drawn with, made the
    /// first time a count is: single-sampled first.
    /// Each count holds a set for each [`Cull`]: the back-culled one, which one-sided
    /// models drawn as placed take, is made with the count, the others the first time a
    /// draw needs them (a mirrored or double-sided model), so opening the renderer
    /// makes a third of them.
    layer: Vec<(u32, [OnceLock<LayerPipelines>; Cull::COUNT])>,
    /// The model shader and its pipeline layout, which a count's pipelines are made of.
    shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    /// The samples a model's layer is drawn with, as
    /// [`Self::set_samples`] last set it and the device takes: 1 draws it aliased.
    samples: u32,
    /// The part of its target, `[x0, y0, x1, y1]` in texels, a shared scene pass draws
    /// into, as [`Self::set_clip`] last set it: none draws all of it.
    clip: Option<[u32; 4]>,
    /// The multisampled targets of the sizes drawn last, and the pass that resolves a
    /// multisampled surface buffer.
    msaa: msaa::Targets,
    surface_resolve: msaa::SurfaceResolve,
    /// What a multisampled shared scene pass draws over, copied into its samples first.
    seed: msaa::Seed,
    /// A shared pass's sky backdrop, drawn over its opaque models' depth.
    sky_fill: sky_fill::SkyFill,
    /// The post-process anti-aliasing models are smoothed with after they are drawn,
    /// and its passes.
    post: PostAntialiasing,
    smoothing: smooth::Smoothing,
    /// Each temporal-pass model's clip transform now and before, by
    /// [`TemporalStep::key`].
    motion: std::collections::HashMap<u64, Motion>,
    /// Counts the shared passes drawn for the temporal pass, to forget what no pass
    /// has used for a while.
    temporal_tick: u64,
    /// Each target's own count of temporal passes drawn into it, by the
    /// target's key, with the [`Self::temporal_tick`] and the compositor tick
    /// ([`Self::trim`]'s `now`) of its last: a target's frames follow one another by
    /// this count, whatever other targets a frame draws, so its jitter steps through
    /// every offset and its models' motion is from its last pass. A target not drawn on
    /// the compositor tick before has its count skip one, so its history and its
    /// models' motion start again rather than blend across the gap.
    target_ticks: std::collections::HashMap<u64, TargetTicks>,
    /// The model's view depth, keeping the larger value.
    depth_only: wgpu::RenderPipeline,
    /// The depth a faded item of a shared pass draws over, a copy of its scene depth:
    /// made again when that depth's size or samples change.
    /// With the tick it was last used, so [`Self::trim`] lets go of it once idle.
    faded_depth: Option<(wgpu::TextureView, u64)>,
    /// [`Self::depth_only`] with a depth test of its own ([`DEPTH_TEST_FORMAT`]), which
    /// [`Self::draw_depths`] draws with.
    depth_tested: wgpu::RenderPipeline,
    /// [`Self::depth_only`] and [`Self::depth_tested`] for a [`GpuPrimitive::lean`] one,
    /// from its positions alone.
    lean_depth: [wgpu::RenderPipeline; 2],
    /// [`Self::depth_only`] culling the faces a layer's draw culls ([`Cull`]), by
    /// [`Cull::index`], for [`Self::draw_behind`]: the depth another model goes behind
    /// is only that of the faces it is drawn with, so the two agree on which is nearer.
    /// The first for a primitive in full, the second for a [`GpuPrimitive::lean`] one.
    behind_depth: [[wgpu::RenderPipeline; Cull::COUNT]; 2],
    /// The depth buffers [`Self::depth_tested`] tests against, by size, the latest used
    /// first, with the tick each was last used: a shadow map's and the canvas's.
    depth_test: Vec<(u32, u32, wgpu::TextureView, u64)>,
    /// The view depth read from a layer's own tested depth instead.
    depth_resolve: depth_resolve::DepthResolve,
    /// What a screen-space reflection reads of each model, for a
    /// model whose layer was drawn without it: one for each [`Cull`].
    surface: [wgpu::RenderPipeline; Cull::COUNT],
    /// The layer's pipelines with a surface buffer beside it, and the merge of such a
    /// surface into its scene's buffer.
    with_surface: WithSurface,
    /// Its depth, kept across the models drawn into one set of targets, with the tick
    /// it was last used.
    surface_depth: Option<(u32, u32, wgpu::TextureView, u64)>,
    sampler: wgpu::Sampler,
    /// The sampler of a material's normal, surface, occlusion and emissive maps.
    detail_sampler: wgpu::Sampler,
    /// The sampler a shadow map's taps are gathered with: nearest, clamped and without
    /// anisotropy, so a gather returns the four texels a texel-by-texel read would.
    shadow_sampler: wgpu::Sampler,
    /// The material samplers for each pair of wrap modes.
    wrapped: Arc<WrapSamplers>,
    /// The frame uniforms, [`FRAME_SLOTS`] of them, each `frame_stride` bytes apart.
    frame: wgpu::Buffer,
    frame_stride: u64,
    frame_bind: wgpu::BindGroup,
    /// The steps of a shared scene pass recorded and not yet submitted, while
    /// [`Self::begin_batch`] has one open.
    batch: Option<Batch>,
    /// 1x1 stand-ins for a texture a material doesn't have: white for colour, occlusion
    /// and metal-roughness, and a flat normal.
    white: wgpu::TextureView,
    flat_normal: wgpu::TextureView,
    /// A live texture whose source isn't drawing: transparent, and its texture, which
    /// [`LiveBinds`] tells apart from a mip chain's.
    clear: (wgpu::Texture, wgpu::TextureView),
    /// The depth buffers of the sizes drawn last, each with the tick it was last used.
    depth: Vec<(u32, u32, wgpu::TextureView, u64)>,
    /// The compositor's tick ([`Self::trim`]), which what is kept above is stamped with
    /// when used.
    now: u64,
    /// Blended primitives in the order they draw, kept to reuse the allocation.
    order: Vec<(f64, usize)>,
    /// What each layer a model was last drawn into was drawn of, to leave it as it is
    /// when asked for the same draw again.
    kept: Vec<Kept>,
    /// The draw being asked for, filled in place each draw.
    asked: Kept,
    /// The quad a lit card is shaded on ([`Self::light_card`]), once made.
    card: Option<(wgpu::Buffer, wgpu::Buffer)>,
}

impl ModelRuntime {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let texture_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        // The frame's uniform, the shadow maps, then the
        // environment's picture and its repeating sampler (decision 9).
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-frame"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        // Each step of a batch reads its own slot of the buffer.
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(FRAME_BYTES),
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-material"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(MATERIAL_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
                texture_entry(5),
                texture_entry(6),
                wgpu::BindGroupLayoutEntry {
                    binding: DETAIL_SAMPLER_BINDING,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: NORMAL_SAMPLER_BINDING,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: OCCLUSION_SAMPLER_BINDING,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: EMISSIVE_SAMPLER_BINDING,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let storage = |binding, min| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(min),
            },
            count: None,
        };
        // The palette, then a primitive's morph deltas.
        let pose_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-pose"),
            entries: &[storage(0, 64), storage(1, 16)],
        });
        let no_morph = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("jstream-render-model-no-morph"),
            contents: &[0; 16],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let rest_pose = pose_bind(&gpu.device, &pose_layout, &[IDENTITY_MAT4], &no_morph).1;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-model"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-model"),
            bind_group_layouts: &[
                Some(&frame_layout),
                Some(&material_layout),
                Some(&pose_layout),
            ],
            immediate_size: 0,
        });
        let first = layer_pipelines(gpu, (&shader, &layout), 1);
        let (merge, seed) = merge_pipeline(gpu);
        let with_surface = WithSurface { merge, seed };
        let largest = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let depth_only = wgpu::RenderPipelineDescriptor {
            label: Some("jstream-render-model-view-depth"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &VERTEX_LAYOUTS,
            },
            // Both faces: the nearest of them wins the blend.
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Cw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: DEPTH_LAYER_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: largest,
                        alpha: largest,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        };
        let depth_only_tested = wgpu::RenderPipelineDescriptor {
            label: Some("jstream-render-model-view-depth-tested"),
            // Reversed depth, as the scene's: nearer is larger, and a buffer is cleared
            // to 0.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_TEST_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            ..depth_only.clone()
        };
        // The same of a lean primitive's positions alone.
        let lean = |desc: &wgpu::RenderPipelineDescriptor<'_>| {
            let desc = wgpu::RenderPipelineDescriptor {
                vertex: wgpu::VertexState {
                    entry_point: Some("vs_position"),
                    buffers: &POSITION_LAYOUT,
                    ..desc.vertex.clone()
                },
                ..desc.clone()
            };
            gpu.built.render(device, SOURCE, &(), &desc)
        };
        let lean_depth = [lean(&depth_only), lean(&depth_only_tested)];
        let culled = |cull: Cull| wgpu::RenderPipelineDescriptor {
            primitive: wgpu::PrimitiveState {
                cull_mode: cull.face(),
                ..depth_only.primitive
            },
            ..depth_only.clone()
        };
        let behind_depth = [
            Cull::ALL.map(|cull| gpu.built.render(device, SOURCE, &(), &culled(cull))),
            Cull::ALL.map(|cull| lean(&culled(cull))),
        ];
        let depth_tested = gpu.built.render(device, SOURCE, &(), &depth_only_tested);
        let depth_only = gpu.built.render(device, SOURCE, &(), &depth_only);
        // What a screen-space reflection reads: three targets, and
        // a depth test of its own so the nearest surface of every model drawn wins.
        let plain = surface_formats(gpu).map(|format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        });
        let surface = |cull: Cull| {
            let desc = wgpu::RenderPipelineDescriptor {
                label: Some("jstream-render-model-surface"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &VERTEX_LAYOUTS,
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Cw,
                    cull_mode: cull.face(),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_surface"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &plain,
                }),
                multiview_mask: None,
                cache: None,
            };
            gpu.built.render(device, SOURCE, &(), &desc)
        };
        let surface = Cull::ALL.map(surface);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-model-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        // The maps that shape the light, not the picture: a quarter of the taps across a
        // grazing surface, where their detail is lost in the shading anyway.
        let detail_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-model-detail-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: DETAIL_ANISOTROPY,
            ..Default::default()
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-model-shadow-sampler"),
            ..Default::default()
        });
        let frame_stride = FRAME_BYTES.next_multiple_of(u64::from(
            device.limits().min_uniform_buffer_offset_alignment,
        ));
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-model-frame"),
            size: frame_stride * FRAME_SLOTS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pixel = |label: &str, rgba: [u8; 4]| {
            let texture = device.create_texture_with_data(
                &gpu.queue,
                &wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &rgba,
            );
            (
                texture.create_view(&wgpu::TextureViewDescriptor::default()),
                texture,
            )
        };
        let white = pixel("jstream-render-model-white", [255; 4]).0;
        let flat_normal = pixel("jstream-render-model-normal", [128, 128, 255, 255]).0;
        let (clear_view, clear_texture) = pixel("jstream-render-model-clear", [0; 4]);
        let frame_bind = frame_bind_group(
            device,
            &frame_layout,
            (&frame, &sampler, &shadow_sampler),
            [&white, &white, &white, &white],
        );
        Self {
            material_layout,
            frame_stride,
            batch: None,
            frame_layout,
            pose_layout,
            rest_pose,
            no_morph,
            shadow_bind: None,
            layer: vec![(1, first)],
            shader,
            layout,
            samples: 1,
            clip: None,
            msaa: msaa::Targets::default(),
            surface_resolve: msaa::SurfaceResolve::new(gpu),
            seed: msaa::Seed::new(gpu),
            sky_fill: sky_fill::SkyFill::new(gpu),
            post: PostAntialiasing::Off,
            smoothing: smooth::Smoothing::new(gpu),
            motion: std::collections::HashMap::new(),
            temporal_tick: 0,
            target_ticks: std::collections::HashMap::new(),
            depth_only,
            faded_depth: None,
            depth_tested,
            lean_depth,
            behind_depth,
            depth_test: Vec::new(),
            depth_resolve: depth_resolve::DepthResolve::new(gpu),
            surface,
            with_surface,
            surface_depth: None,
            wrapped: Arc::new(WrapSamplers::new(device)),
            sampler,
            detail_sampler,
            shadow_sampler,
            frame,
            frame_bind,
            white,
            flat_normal,
            clear: (clear_texture, clear_view),
            depth: Vec::with_capacity(KEPT_DEPTHS),
            order: Vec::new(),
            kept: Vec::new(),
            now: 0,
            asked: Kept::default(),
            card: None,
        }
    }

    /// What an upload of a model `owner`'s compositor draws takes of it.
    pub(crate) fn upload_kit(&self, gpu: &Gpu, owner: &Owner) -> UploadKit {
        UploadKit {
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
            max_texture_dimension_2d: gpu.max_texture_dimension_2d,
            max_buffer_size: gpu.max_buffer_size,
            max_storage_binding: gpu.max_storage_binding,
            owner: owner.clone(),
            material_layout: self.material_layout.clone(),
            pose_layout: self.pose_layout.clone(),
            no_morph: self.no_morph.clone(),
            wrapped: self.wrapped.clone(),
            white: self.white.clone(),
            flat_normal: self.flat_normal.clone(),
            bc_sampled: gpu
                .device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        }
    }
}

/// A material bind group's entries: its values, its five textures and the sampler each
/// is read with (base colour, surface, normal, occlusion, emissive).
fn material_entries<'a>(
    uniform: &'a wgpu::Buffer,
    samplers: &'a [wgpu::Sampler; 5],
    views: [&'a wgpu::TextureView; 5],
) -> Vec<wgpu::BindGroupEntry<'a>> {
    let sampler_bindings = [
        1,
        DETAIL_SAMPLER_BINDING,
        NORMAL_SAMPLER_BINDING,
        OCCLUSION_SAMPLER_BINDING,
        EMISSIVE_SAMPLER_BINDING,
    ];
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: uniform.as_entire_binding(),
    }];
    for (binding, sampler) in sampler_bindings.into_iter().zip(samplers) {
        entries.push(wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Sampler(sampler),
        });
    }
    for (i, view) in views.into_iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: 2 + i as u32,
            resource: wgpu::BindingResource::TextureView(view),
        });
    }
    entries
}

/// A model texture's samplers, one for each pair of wrap modes (a glTF sampler's
/// `wrapS` and `wrapT`), for a base colour and for the maps that shape the light.
pub(crate) struct WrapSamplers {
    /// By `[u][v]`, each as [`wrap_index`] numbers it: base colour, then detail.
    samplers: [[[wgpu::Sampler; 3]; 3]; 2],
}

fn wrap_index(wrap: Wrap) -> usize {
    match wrap {
        Wrap::Repeat => 0,
        Wrap::Clamp => 1,
        Wrap::Mirror => 2,
    }
}

impl WrapSamplers {
    fn new(device: &wgpu::Device) -> Self {
        let mode = |at: usize| match at {
            0 => wgpu::AddressMode::Repeat,
            1 => wgpu::AddressMode::ClampToEdge,
            _ => wgpu::AddressMode::MirrorRepeat,
        };
        let samplers = std::array::from_fn(|detail| {
            std::array::from_fn(|u| {
                std::array::from_fn(|v| {
                    device.create_sampler(&wgpu::SamplerDescriptor {
                        label: Some("jstream-render-model-wrapped-sampler"),
                        address_mode_u: mode(u),
                        address_mode_v: mode(v),
                        address_mode_w: wgpu::AddressMode::Repeat,
                        mag_filter: wgpu::FilterMode::Linear,
                        min_filter: wgpu::FilterMode::Linear,
                        mipmap_filter: wgpu::MipmapFilterMode::Linear,
                        anisotropy_clamp: if detail == 1 { DETAIL_ANISOTROPY } else { 16 },
                        ..Default::default()
                    })
                })
            })
        });
        Self { samplers }
    }

    /// The sampler for `wrap` (u, then v): a detail map's when `detail`.
    fn get(&self, [u, v]: [Wrap; 2], detail: bool) -> &wgpu::Sampler {
        &self.samplers[usize::from(detail)][wrap_index(u)][wrap_index(v)]
    }
}

/// What uploading a model takes of the compositor that draws it: its device's handles
/// and the model pipelines' layouts, samplers and stand-in textures. It holds clones, so
/// an upload can run on another thread than the compositor's
/// ([`crate::ModelUploader`]). It writes buffers and textures and submits nothing, so
/// what it wrote goes with the queue's next submit, before any draw of the model.
pub(crate) struct UploadKit {
    device: wgpu::Device,
    queue: wgpu::Queue,
    max_texture_dimension_2d: u32,
    max_buffer_size: u64,
    max_storage_binding: u64,
    owner: Owner,
    material_layout: wgpu::BindGroupLayout,
    pose_layout: wgpu::BindGroupLayout,
    no_morph: wgpu::Buffer,
    wrapped: Arc<WrapSamplers>,
    white: wgpu::TextureView,
    flat_normal: wgpu::TextureView,
    /// Whether the device samples BC textures, so a model's compressed textures go up
    /// as the loader compressed them, not decoded to RGBA8.
    bc_sampled: bool,
}

impl UploadKit {
    /// The device it uploads to.
    pub(crate) fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Uploads `model`: its vertex and index buffers, its textures with their mips, and a
    /// bind group per material.
    pub(crate) fn upload(&self, model: &Model) -> Result<GpuModel, RenderError> {
        let device = &self.device;
        // Every primitive is one vertex and one index buffer, which wgpu panics on, rather
        // than refuses, past the device's limit: check before uploading anything.
        for p in model.primitives() {
            let vertex_bytes = p.vertices.len() as u64 * VERTEX_STRIDE;
            let index_bytes = p.indices.len() as u64 * 4;
            let morph_bytes = p.morph.as_ref().map_or(0, morph_bytes);
            if morph_bytes > self.max_buffer_size.min(self.max_storage_binding) {
                return Err(RenderError::Invalid {
                    what: "model",
                    detail: format!(
                        "a primitive of {} vertices needs a {morph_bytes} byte buffer for its morph targets; this GPU takes {}",
                        p.vertices.len(),
                        self.max_buffer_size.min(self.max_storage_binding)
                    ),
                });
            }
            if vertex_bytes.max(index_bytes) > self.max_buffer_size {
                return Err(RenderError::Invalid {
                    what: "model",
                    detail: format!(
                        "a primitive of {} vertices and {} indices needs a {} byte buffer; this GPU takes {}",
                        p.vertices.len(),
                        p.indices.len(),
                        vertex_bytes.max(index_bytes),
                        self.max_buffer_size
                    ),
                });
            }
        }
        let mut textures = Vec::with_capacity(model.textures().len());
        #[cfg(test)]
        let mut formats = Vec::with_capacity(model.textures().len());
        for texture in model.textures().iter() {
            let (view, _format, _size) = upload_texture(self, texture, self.bc_sampled)?;
            #[cfg(test)]
            formats.push((_format, _size));
            textures.push(view);
        }
        let view =
            |texture: Option<TextureRef>, fallback: &wgpu::TextureView| -> wgpu::TextureView {
                texture
                    .and_then(|t| textures.get(t.texture))
                    .unwrap_or(fallback)
                    .clone()
            };
        let mut materials = Vec::with_capacity(model.materials().len());
        for m in model.materials() {
            let (mode, cutoff) = match m.alpha_mode {
                AlphaMode::Opaque => (0.0, 0.0),
                AlphaMode::Mask { cutoff } => (1.0, cutoff),
                AlphaMode::Blend => (2.0, 0.0),
            };
            let values: [f32; MATERIAL_VALUES] = [
                m.base_color[0],
                m.base_color[1],
                m.base_color[2],
                m.base_color[3],
                m.emissive[0],
                m.emissive[1],
                m.emissive[2],
                if m.normal_texture.is_some() { 1.0 } else { 0.0 },
                m.metallic,
                m.roughness,
                m.normal_scale,
                m.occlusion_strength,
                mode,
                cutoff,
                if m.double_sided { 1.0 } else { 0.0 },
                if m.unlit { 1.0 } else { 0.0 },
                // A model's textures hold straight colour, not a card's picture.
                0.0,
                0.0,
                0.0,
                0.0,
                // A live texture's region: the whole picture.
                1.0,
                1.0,
                0.0,
                0.0,
            ]
            .into_iter()
            .chain(
                [
                    m.base_color_texture,
                    m.metallic_roughness_texture,
                    m.normal_texture,
                    m.occlusion_texture,
                    m.emissive_texture,
                ]
                .into_iter()
                .flat_map(uv_values),
            )
            .collect::<Vec<f32>>()
            .try_into()
            .expect("a material's values");
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("jstream-render-model-material"),
                contents: f32_bytes(&values),
                // Written again when a draw drives it.
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let views = [
                view(m.base_color_texture, &self.white),
                view(m.metallic_roughness_texture, &self.white),
                view(m.normal_texture, &self.flat_normal),
                view(m.occlusion_texture, &self.white),
                view(m.emissive_texture, &self.white),
            ];
            // A material with no base-colour texture of its own (a shape) reads a live
            // texture's picture clamped: its coordinates span the picture once.
            let base_wrap = m.base_color_texture.map_or([Wrap::Clamp; 2], |t| t.wrap);
            let wrap = |t: Option<TextureRef>| t.map_or([Wrap::Repeat; 2], |t| t.wrap);
            let samplers = [
                self.wrapped.get(base_wrap, false).clone(),
                self.wrapped
                    .get(wrap(m.metallic_roughness_texture), true)
                    .clone(),
                self.wrapped.get(wrap(m.normal_texture), true).clone(),
                self.wrapped.get(wrap(m.occlusion_texture), true).clone(),
                self.wrapped.get(wrap(m.emissive_texture), true).clone(),
            ];
            let entries = material_entries(&uniform, &samplers, views.each_ref());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("jstream-render-model-material"),
                layout: &self.material_layout,
                entries: &entries,
            });
            materials.push(GpuMaterial {
                bind,
                blended: matches!(m.alpha_mode, AlphaMode::Blend),
                double_sided: m.double_sided,
                name: m.name.clone(),
                values,
                uniform,
                driven: std::sync::atomic::AtomicBool::new(false),
                live_driven: std::sync::atomic::AtomicBool::new(false),
                views,
                samplers,
            });
        }
        let rest = model.rig().map(|r| r.rest()).unwrap_or_default();
        let pose = (!rest.is_empty()).then(|| {
            let (buffer, bind) = pose_bind(device, &self.pose_layout, &rest, &self.no_morph);
            (buffer, bind, rest.len())
        });
        let mut primitives = Vec::with_capacity(model.primitives().len());
        for p in model.primitives() {
            if p.indices.is_empty() {
                continue;
            }
            let mut bytes = Vec::with_capacity(p.vertices.len() * VERTEX_STRIDE as usize);
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for v in &p.vertices {
                for value in v
                    .position
                    .iter()
                    .chain(&v.normal)
                    .chain(&v.tangent)
                    .chain(&v.uv)
                    .chain(&v.color)
                {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                for joint in v.joints {
                    bytes.extend_from_slice(&joint.to_le_bytes());
                }
                for weight in v.weights {
                    bytes.extend_from_slice(&weight.to_le_bytes());
                }
                for value in v.uv1 {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            for i in 0..p.vertices.len() {
                // Where the rest pose stands it, which a blended primitive sorts by.
                let at = p.posed(i, &rest, model.rig().map(|r| &**r));
                for c in 0..3 {
                    min[c] = min[c].min(at[c]);
                    max[c] = max[c].max(at[c]);
                }
            }
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("jstream-render-model-vertices"),
                contents: &vertex_streams(&bytes),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let lean = p.morph.is_none()
                && p.vertices.iter().all(|v| v.weights == [0.0; 4])
                && model
                    .materials()
                    .get(p.material)
                    .is_some_and(|m| matches!(m.alpha_mode, AlphaMode::Opaque));
            // Half the memory and fetch where every index fits in 16 bits.
            let index_format = if p.vertices.len() <= usize::from(u16::MAX) + 1 {
                wgpu::IndexFormat::Uint16
            } else {
                wgpu::IndexFormat::Uint32
            };
            let index_bytes: Vec<u8> = match index_format {
                wgpu::IndexFormat::Uint16 => p
                    .indices
                    .iter()
                    .flat_map(|&i| u16::try_from(i).unwrap_or(u16::MAX).to_le_bytes())
                    .collect(),
                wgpu::IndexFormat::Uint32 => {
                    p.indices.iter().flat_map(|i| i.to_le_bytes()).collect()
                }
            };
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("jstream-render-model-indices"),
                contents: &index_bytes,
                usage: wgpu::BufferUsages::INDEX,
            });
            primitives.push(GpuPrimitive {
                rest_at: p.vertices.len() as u64 * POSITION_BYTES,
                lean,
                vertices,
                indices,
                index_format,
                index_count: u32::try_from(p.indices.len()).map_err(|_| RenderError::Invalid {
                    what: "model",
                    detail: "a primitive has more indices than a draw can take".into(),
                })?,
                material: p.material,
                center: [0, 1, 2].map(|c| (min[c] + max[c]) * 0.5),
                texel_density: texel_density(p),
                names: p.names.clone(),
                bounds: SolidBounds { min, max },
                pose: self.morph_bind(p, model, pose.as_ref().map(|(buffer, ..)| buffer)),
            });
        }
        let bounds = model.bounds();
        Ok(GpuModel {
            inner: Arc::new(Uploaded {
                owner: self.owner.clone(),
                version: model.version(),
                bounds: SolidBounds {
                    min: bounds.min,
                    max: bounds.max,
                },
                primitives,
                materials,
                pose,
                posed: Mutex::new((Vec::new(), 0)),
                live: Mutex::new(None),
                #[cfg(test)]
                formats,
            }),
        })
    }
}

impl UploadKit {
    /// The pose bind group of primitive `p` of `model` whose morph targets its rig's
    /// weights blend in: the model's palette `pose` and a buffer of its
    /// deltas, after a header of its target count, its vertex count and where its
    /// weights start in the palette. `None` for a primitive with no such targets.
    fn morph_bind(
        &self,
        p: &jstream_media::model::Primitive,
        model: &Model,
        pose: Option<&wgpu::Buffer>,
    ) -> Option<wgpu::BindGroup> {
        let (morph, pose) = (p.morph.as_ref()?, pose?);
        let base = model.rig()?.weight_base(morph.set)?;
        let header = [
            u32::try_from(morph.targets).ok()?,
            u32::try_from(p.vertices.len()).ok()?,
            u32::try_from(base).ok()?,
            0,
        ];
        let mut bytes = Vec::with_capacity(morph_bytes(morph) as usize);
        for word in header {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        for parts in &morph.deltas {
            for part in parts {
                for value in part.iter().chain(&[0.0]) {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        let deltas = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("jstream-render-model-morph"),
                contents: &bytes,
                usage: wgpu::BufferUsages::STORAGE,
            });
        Some(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-morph"),
            layout: &self.pose_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pose.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: deltas.as_entire_binding(),
                },
            ],
        }))
    }
}

/// The bytes a primitive's morph buffer takes: a header, then three `vec4`s
/// for each vertex of each target.
fn morph_bytes(morph: &jstream_media::model::Morph) -> u64 {
    16 + morph.deltas.len() as u64 * jstream_media::model::MORPH_DELTA_BYTES
}

impl Uploaded {
    /// The pose bind group primitive `p` draws with: its own, else the model's, else
    /// `rest` for a model without a rig.
    fn pose_for<'a>(
        &'a self,
        p: &'a GpuPrimitive,
        rest: &'a wgpu::BindGroup,
    ) -> &'a wgpu::BindGroup {
        p.pose
            .as_ref()
            .or(self.pose.as_ref().map(|(_, bind, _)| bind))
            .unwrap_or(rest)
    }
}

impl ModelRuntime {
    /// Writes `palette` as `model`'s pose for its next draws. A
    /// model without a rig, or a palette of another length, is left as it is.
    pub(crate) fn pose(gpu: &Gpu, model: &GpuModel, palette: &[rig::Mat4]) {
        if let Some((buffer, _, slots)) = &model.inner.pose
            && *slots == palette.len()
        {
            let mut posed = model
                .inner
                .posed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let (bytes, changes) = &mut *posed;
            // The same pose again writes nothing, so a layer drawn of it can be kept.
            let now: &[u8] = bytemuck::cast_slice(palette);
            if bytes.as_slice() != now {
                bytes.clear();
                bytes.extend_from_slice(now);
                *changes += 1;
                gpu.queue.write_buffer(buffer, 0, bytes);
            }
        }
    }

    /// The frame bind group for a draw with shadow maps `maps`: the plain one with none,
    /// else the one kept for the same maps, made again when they change.
    /// A slot of `chains` binds that mip chain in place of its map.
    fn frame_bind_for(
        &mut self,
        gpu: &Gpu,
        maps: [Option<&Image>; FRAME_TEXTURES],
        chains: [Option<&(wgpu::Texture, wgpu::TextureView)>; FRAME_TEXTURES],
    ) -> wgpu::BindGroup {
        if maps.iter().all(Option::is_none) {
            return self.frame_bind.clone();
        }
        let textures: [Option<wgpu::Texture>; FRAME_TEXTURES] =
            std::array::from_fn(|n| match chains[n] {
                Some((texture, _)) => Some(texture.clone()),
                None => maps[n].map(|image| image.texture().clone()),
            });
        if let Some((kept, bind, used)) = &mut self.shadow_bind
            && *kept == textures
        {
            *used = self.now;
            return bind.clone();
        }
        let views: [Option<wgpu::TextureView>; FRAME_TEXTURES] =
            std::array::from_fn(|n| match chains[n] {
                Some((_, view)) => Some(view.clone()),
                None => maps[n].map(|image| {
                    image
                        .texture()
                        .create_view(&wgpu::TextureViewDescriptor::default())
                }),
            });
        let view = |n: usize| views[n].as_ref().unwrap_or(&self.white);
        let bind = frame_bind_group(
            &gpu.device,
            &self.frame_layout,
            (&self.frame, &self.sampler, &self.shadow_sampler),
            [view(0), view(1), view(2), view(3)],
        );
        self.shadow_bind = Some((textures, bind.clone(), self.now));
        bind
    }

    /// Draws `draw` into `target`, replacing what it held: transparent wherever the
    /// model isn't.
    /// `live` is each of `draw.textures`' mip chains, by slot, its texture and its whole
    /// view, when its picture is drawing, and `panoramas` the chains its blurred reflections read.
    pub(crate) fn draw(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        draw: &ModelDraw<'_>,
        target: &Image,
        (live, panoramas): (&[LiveView<'_>], Panoramas<'_>),
        (surface, view_depth, behind): (Option<[&Image; 3]>, Option<&Image>, Option<&Image>),
    ) -> Result<(), RenderError> {
        let how = surface.map_or(DrawAs::Layer, DrawAs::LayerWithSurface);
        self.draw_as(
            gpu,
            owner,
            draw,
            (target, view_depth),
            (live, panoramas),
            DrawMode { how, behind },
        )
    }

    /// Merges a model's surface, drawn with its layer into `layers`, into `targets`, its
    /// scene's surface buffer, where it is nearer than what they hold since
    /// [`Self::clear_surface`]. Only the box the layer drew in is
    /// read, when it said which.
    pub(crate) fn merge_surface(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        layers: [&Image; 3],
        targets: [&Image; 3],
    ) -> Result<(), RenderError> {
        let views = surface_views(gpu, owner, targets)?;
        let (width, height) = (targets[0].width(), targets[0].height());
        let sources = surface_views(gpu, owner, layers)?;
        // The layers' size, which is the buffer's unless the model was drawn with fewer
        // pixels than its canvas.
        let from = (layers[0].width(), layers[0].height());
        let depth = self.surface_depth_view(gpu, width, height);
        let (layout, pipeline) = &self.with_surface.merge;
        let read = |n: usize| wgpu::BindGroupEntry {
            binding: n as u32,
            resource: wgpu::BindingResource::TextureView(sources[n]),
        };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-surface-merge"),
            layout,
            entries: &[read(0), read(1), read(2)],
        });
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-surface-merge");
        {
            let keep = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-surface-merge"),
                color_attachments: &[keep(views[0]), keep(views[1]), keep(views[2])],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(region) = layers[0].content() {
                if region.width == 0 || region.height == 0 {
                    drop(pass);
                    gpu.submit_work(encoder);
                    drop(submitting);
                    return Ok(());
                }
                let region = spread(region, from, (width, height));
                pass.set_scissor_rect(region.x, region.y, region.width, region.height);
            }
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit_work(encoder);
        for target in targets {
            target.mark_changed();
        }
        drop(submitting);
        Ok(())
    }

    /// Sets the depth a surface buffer's models test against from `targets` themselves,
    /// after a shared scene pass wrote them: each texel's 1 / w, nothing
    /// where they hold no surface. [`Self::merge_surface`] and [`Self::draw_surface_of`]
    /// then keep a model only where it is nearer than what the pass wrote.
    pub(crate) fn seed_surface(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        targets: [&Image; 3],
    ) -> Result<(), RenderError> {
        let views = surface_views(gpu, owner, targets)?;
        let (width, height) = (targets[0].width(), targets[0].height());
        let depth = self.surface_depth_view(gpu, width, height);
        let (layout, _) = &self.with_surface.merge;
        let read = |n: usize| wgpu::BindGroupEntry {
            binding: n as u32,
            resource: wgpu::BindingResource::TextureView(views[n]),
        };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-surface-seed"),
            layout,
            entries: &[read(0), read(1), read(2)],
        });
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-surface-seed");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-surface-seed"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.with_surface.seed);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit_work(encoder);
        drop(submitting);
        Ok(())
    }

    /// The material bind groups `draw` binds with its live textures `textures`, their
    /// pictures `live` by slot (the clear stand-in for `None`), from those kept on its
    /// model when they match, else made and kept. Each is a material's own, its base
    /// colour's view replaced and its uniform marking that view as a premultiplied
    /// linear picture: one per material and slot that a part takes.
    fn live_binds(
        &self,
        gpu: &Gpu,
        model: &Uploaded,
        textures: &[LiveTexture<'_>],
        live: &[LiveView<'_>],
    ) -> Arc<LiveSet> {
        let views: Vec<(&wgpu::Texture, &wgpu::TextureView)> = (0..textures.len())
            .map(|slot| {
                live.get(slot)
                    .copied()
                    .flatten()
                    .unwrap_or((&self.clear.0, &self.clear.1))
            })
            .collect();
        let on: Vec<OnMap> = textures
            .iter()
            .map(|texture| (texture.on.map(str::to_owned), texture.map))
            .collect();
        let regions: Vec<Option<[f32; 4]>> = textures.iter().map(|t| t.region).collect();
        let mut kept = model.live.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(binds) = kept.as_ref()
            && binds.set.on == on
            && binds.set.regions == regions
            && binds.textures.len() == views.len()
            && binds
                .textures
                .iter()
                .zip(&views)
                .all(|(kept, (texture, _))| kept == *texture)
        {
            return Arc::clone(&binds.set);
        }
        let mut used = Vec::new();
        for p in &model.primitives {
            let Some(m) = model.materials.get(p.material) else {
                continue;
            };
            let taken = taken(&on, &m.name, &p.names);
            if taken != NOT_TAKEN && !used.contains(&(p.material, taken)) {
                used.push((p.material, taken));
            }
        }
        let binds = used
            .into_iter()
            .filter_map(|(material, taken)| {
                let m = model.materials.get(material)?;
                let values = live_values(m.values, taken, &regions);
                let uniform = gpu
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("jstream-render-model-live-material"),
                        contents: f32_bytes(&values),
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    });
                let own: Vec<&wgpu::TextureView> = m.views.iter().collect();
                let mut chosen = [own[0], own[1], own[2], own[3], own[4]];
                for (map, slot) in TextureMap::ALL.into_iter().zip(taken) {
                    if let Some((_, view)) = slot.and_then(|slot| views.get(slot)) {
                        chosen[map_view(map)] = *view;
                    }
                }
                let entries = material_entries(&uniform, &m.samplers, chosen);
                let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("jstream-render-model-live-material"),
                    layout: &self.material_layout,
                    entries: &entries,
                });
                Some((material, taken, bind, uniform))
            })
            .collect();
        let set = Arc::new(LiveSet { on, regions, binds });
        *kept = Some(LiveBinds {
            textures: views
                .iter()
                .map(|(texture, _)| (*texture).clone())
                .collect(),
            set: Arc::clone(&set),
        });
        set
    }

    /// Lights `card.image`, a card's picture flat in its box layer, into `target`, a
    /// layer of the same size: each texel shaded where it sits
    /// in the scene, as a flat glTF quad there would be, and laid back where it was.
    /// `panoramas` are the chains its blurred reflections read.
    pub(crate) fn light_card(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        card: &CardDraw<'_>,
        target: &Image,
        panoramas: Panoramas<'_>,
    ) -> Result<(), RenderError> {
        if !card.image.owner().is(owner) {
            return Err(RenderError::Invalid {
                what: "image",
                detail: "the card's picture is not one this compositor made".into(),
            });
        }
        let device = &gpu.device;
        let finite = |value: f32, low: f32, high: f32| {
            if value.is_finite() {
                value.clamp(low, high)
            } else {
                low
            }
        };
        let emissive = finite(card.emissive, 0.0, 4.0);
        let values: [f32; MATERIAL_VALUES] = [
            1.0,
            1.0,
            1.0,
            1.0,
            emissive,
            emissive,
            emissive,
            0.0,
            finite(card.metalness, 0.0, 1.0),
            finite(card.roughness, 0.0, 1.0),
            1.0,
            0.0,
            // Blended, double-sided and lit: the camera's side of it is shaded.
            2.0,
            0.0,
            1.0,
            0.0,
            // Its picture is premultiplied linear light, and emits as itself.
            1.0,
            0.0,
            0.0,
            0.0,
            // Its picture is its whole quad.
            1.0,
            1.0,
            0.0,
            0.0,
        ]
        .into_iter()
        // Every texture reads the first coordinates as they are.
        .chain((0..5).flat_map(|_| uv_values(None)))
        .collect::<Vec<f32>>()
        .try_into()
        .expect("a card's values");
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("jstream-render-card-material"),
            contents: f32_bytes(&values),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let picture = card
            .image
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());
        let views = [
            &picture,
            &self.white,
            &self.flat_normal,
            &self.white,
            &picture,
        ];
        // A card reads its picture as it always has, repeated.
        let samplers = [
            self.sampler.clone(),
            self.detail_sampler.clone(),
            self.detail_sampler.clone(),
            self.detail_sampler.clone(),
            self.detail_sampler.clone(),
        ];
        let entries = material_entries(&uniform, &samplers, views);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-card-material"),
            layout: &self.material_layout,
            entries: &entries,
        });
        let views: [wgpu::TextureView; 5] = views.map(Clone::clone);
        let (vertices, indices) = self.card_quad(gpu);
        let model = GpuModel {
            inner: Arc::new(Uploaded {
                owner: owner.clone(),
                version: 0,
                bounds: CARD_BOUNDS,
                primitives: vec![GpuPrimitive {
                    vertices,
                    rest_at: 4 * POSITION_BYTES,
                    // A card's picture may be see-through.
                    lean: false,
                    indices,
                    index_format: wgpu::IndexFormat::Uint32,
                    index_count: 6,
                    material: 0,
                    center: [0.0; 3],
                    // A card's picture is its layer, which no need is recorded for.
                    texel_density: 0.0,
                    names: Vec::new(),
                    bounds: CARD_BOUNDS,
                    pose: None,
                }],
                materials: vec![GpuMaterial {
                    bind,
                    // Drawn as it is: its texels replace the cleared layer's.
                    blended: false,
                    // A card is shaded on the camera's side, whichever that is.
                    double_sided: true,
                    name: String::new(),
                    values,
                    uniform,
                    driven: std::sync::atomic::AtomicBool::new(false),
                    live_driven: std::sync::atomic::AtomicBool::new(false),
                    views,
                    samplers,
                }],
                pose: None,
                posed: Mutex::new((Vec::new(), 0)),
                live: Mutex::new(None),
                #[cfg(test)]
                formats: Vec::new(),
            }),
        };
        let draw = ModelDraw {
            model: &model,
            geometry: ItemGeometry {
                fit_mode: jstream_protocol::FitMode::Stretch,
                flip_h: false,
                flip_v: false,
                ..card.geometry
            },
            camera: Some(card.camera),
            lighting: Lighting::Scene,
            lights: Some(card.lights),
            shadows: card.shadows,
            environment: card.environment,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: card.probe,
        };
        self.draw_as(
            gpu,
            owner,
            &draw,
            (target, None),
            (&[], panoramas),
            DrawMode {
                how: DrawAs::InTexture,
                behind: None,
            },
        )
    }

    /// The quad a card is lit on: a unit square in its own plane, facing the viewer,
    /// made once.
    fn card_quad(&mut self, gpu: &Gpu) -> (wgpu::Buffer, wgpu::Buffer) {
        if let Some(quad) = &self.card {
            return quad.clone();
        }
        // Top left, top right, bottom right, bottom left: clockwise on the y-down canvas.
        let corners = [[-0.5f32, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        let mut bytes = Vec::with_capacity(4 * VERTEX_STRIDE as usize);
        for [x, y] in corners {
            let vertex = [
                x,
                y,
                0.0,
                0.0,
                0.0,
                1.0,
                1.0,
                0.0,
                0.0,
                1.0,
                x + 0.5,
                y + 0.5,
                1.0,
                1.0,
                1.0,
                1.0,
            ];
            bytes.extend(f32_bytes(&vertex));
            // No joints and no weights: it stands where it is.
            bytes.extend([0u8; 8]);
            bytes.extend(f32_bytes(&[0.0; 4]));
            // Its second coordinates are its first.
            bytes.extend(f32_bytes(&[x + 0.5, y + 0.5]));
        }
        let vertices = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("jstream-render-card-vertices"),
                contents: &vertex_streams(&bytes),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let index_bytes: Vec<u8> = [0u32, 1, 2, 0, 2, 3]
            .iter()
            .flat_map(|i| i.to_le_bytes())
            .collect();
        let indices = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("jstream-render-card-indices"),
                contents: &index_bytes,
                usage: wgpu::BufferUsages::INDEX,
            });
        self.card = Some((vertices.clone(), indices.clone()));
        (vertices, indices)
    }

    /// Max-blends the scene depth `depth` into `target`, a depth layer of the same size,
    /// as `1 / w`. What `target` already holds that is nearer stays.
    pub(crate) fn blend_scene_depth(
        &self,
        gpu: &Gpu,
        depth: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let mut encoder = gpu.work_encoder("jstream-render-scene-depth");
        self.depth_resolve
            .record_max(gpu, &mut encoder, depth, target);
        gpu.submit_work(encoder);
    }

    /// The clip transform the model `temporal` names had on the pass's frame before,
    /// and `clip` kept as its transform now: `clip` itself on its first
    /// frame. Models no pass has drawn for a while are forgotten.
    fn motion_before(&mut self, temporal: TemporalStep, clip: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
        const FORGET_AFTER: u64 = 600;
        let pass = self.temporal_tick;
        if self.motion.len() > 512 {
            self.motion
                .retain(|_, kept| kept.seen + FORGET_AFTER > pass);
        }
        let kept = self.motion.entry(temporal.key).or_insert(Motion {
            tick: temporal.tick,
            seen: pass,
            now: clip,
            prev: clip,
            unseen: true,
        });
        kept.seen = pass;
        if kept.tick != temporal.tick {
            // A frame missed between them is no motion to blend across: the model
            // starts its texels again.
            kept.unseen = kept.tick + 1 != temporal.tick;
            kept.prev = if kept.unseen { clip } else { kept.now };
            kept.tick = temporal.tick;
        }
        kept.now = clip;
        if kept.unseen { unseen(clip) } else { kept.prev }
    }

    /// The multisampled targets a shared scene pass of `size` draws into at this
    /// runtime's samples, with a surface buffer's when `surface`: `None` when
    /// it draws single-sampled. When `under` is given, the layer the pass draws over, its
    /// picture is first copied into every sample of the colour.
    pub(crate) fn begin_shared_multi(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        surface: bool,
        under: Option<&wgpu::TextureView>,
    ) -> Option<SharedMulti> {
        let samples = self.samples;
        if samples <= 1 {
            return None;
        }
        let resolve = surface.then_some(&self.surface_resolve);
        let drawn = self.msaa.get(gpu, (size, samples), resolve, self.now);
        if let Some(under) = under {
            let lock = gpu.submit.clone();
            let submitting = lock.lock();
            let mut encoder = gpu.work_encoder("jstream-render-model-msaa-seed");
            self.seed
                .record(gpu, &mut encoder, under, (&drawn.colour, samples));
            gpu.submit_work(encoder);
            drop(submitting);
        }
        Some(SharedMulti {
            drawn,
            samples,
            size,
        })
    }

    /// Resolves what a multisampled shared scene pass drew: its colour into
    /// `target`, its depth into `depth`, the single-sampled scene depth the cards test,
    /// and its surface buffer, when it had one, into `surface`.
    pub(crate) fn end_shared_multi(
        &mut self,
        gpu: &Gpu,
        multi: &SharedMulti,
        (target, depth): (&wgpu::TextureView, &wgpu::TextureView),
        surface: Option<[&wgpu::TextureView; 3]>,
    ) {
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-msaa-resolve");
        // Smoothed after, the colour resolves into the pass's scratch target,
        // which the pass reads into `target`.
        if self.post != PostAntialiasing::Fxaa {
            msaa::record_colour_resolve(&mut encoder, &multi.drawn.colour, target);
        } else {
            let size = multi.size;
            let scratch = self.smoothing.scratch(gpu, size);
            msaa::record_colour_resolve(&mut encoder, &multi.drawn.colour, scratch);
            self.smoothing.record(gpu, &mut encoder, self.post, target);
        }
        self.depth_resolve
            .record_scene(gpu, &mut encoder, &multi.drawn.depth, depth);
        if let (Some((_, bind)), Some(layers)) = (&multi.drawn.surface, surface) {
            self.surface_resolve.record(&mut encoder, bind, layers);
        }
        gpu.submit_work(encoder);
        drop(submitting);
    }

    /// Opens a batch: the steps of a shared scene pass drawn until [`Self::end_batch`]
    /// are recorded into one command buffer and submitted together, in their order,
    /// rather than one submit each. Any other draw submits what the batch holds first.
    pub(crate) fn begin_batch(&mut self, gpu: &Gpu) {
        self.end_batch(gpu);
        self.batch = Some(Batch::new());
    }

    /// Submits what the open batch holds and keeps it open: work submitted on its own
    /// after this, such as merging a model's surface into its buffer, runs after the
    /// steps drawn so far.
    pub(crate) fn flush_batch(&mut self, gpu: &Gpu) {
        if let Some(batch) = self.batch.as_mut()
            && batch.encoder.is_some()
        {
            let lock = gpu.submit.clone();
            let submitting = lock.lock();
            batch.submit(gpu);
            drop(submitting);
        }
    }

    /// Submits what the open batch holds and closes it.
    pub(crate) fn end_batch(&mut self, gpu: &Gpu) {
        if let Some(mut batch) = self.batch.take()
            && batch.encoder.is_some()
        {
            let lock = gpu.submit.clone();
            let submitting = lock.lock();
            batch.submit(gpu);
            drop(submitting);
        }
    }

    /// Makes one model of a shared scene pass ready for every step of it: its
    /// view, clip transform, lighting, frame uniform, frame textures and live textures'
    /// groups are worked out here, once, not once a step. `live` and `panoramas` are as
    /// [`Self::draw`] takes them, and `key` names the model of the pass from frame to
    /// frame for a temporal pass's motion.
    pub(crate) fn prepare_shared<'s>(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        pass: &SharedPass<'_>,
        shared: &'s SharedModel<'_>,
        (live, panoramas): (&[LiveView<'_>], Panoramas<'_>),
        key: u64,
    ) -> Result<SharedPrepared<'s>, RenderError> {
        let draw = &shared.draw;
        let model = &draw.model.inner;
        if !model.owner.is(owner) {
            return Err(RenderError::Invalid {
                what: "model",
                detail: "the model was uploaded by another compositor".into(),
            });
        }
        let temporal = pass
            .temporal
            .map(|(jitter, _, tick)| TemporalStep { jitter, key, tick });
        let Setup {
            camera,
            solid,
            clip,
            mirrored,
            maps,
            chains,
            frame,
        } = self.setup(
            owner,
            draw,
            pass.target,
            false,
            panoramas,
            (
                shared.opacity,
                pass.surface.is_some() && !shared.reflects,
                temporal,
            ),
        )?;
        let frame_bind = self.frame_bind_for(gpu, maps, chains);
        let live_binds =
            (!draw.textures.is_empty()).then(|| self.live_binds(gpu, model, draw.textures, live));
        let written = written_materials(model, draw.materials, live_binds.as_deref());
        // A faded item with opaque materials is drawn as one picture, its nearest surface
        // faded: its opaque primitives are one step of the
        // transparent phase, and only its blended ones are sorted.
        let faded =
            shared.opacity < 1.0 && shared.blend == BlendMode::Normal && draw.model.has_opaque();
        // A model placed without a camera has no depth to sort by: its transparent
        // primitives are left out, as they were.
        // Each is keyed by how far in front of the camera it is, along its axis, as a
        // card sorts: the viewer is at `z = perspective` of the
        // viewing frame.
        let ahead = |z: f64| solid.perspective_px().map_or(-z, |p| p - z);
        let transparent = if camera.is_some() {
            draw.model
                .transparent_order(&solid, shared.is_transparent() && !faded)
                .into_iter()
                .map(|(z, prim)| (ahead(z), prim))
                .collect()
        } else {
            Vec::new()
        };
        let bounds = model.bounds;
        let centre =
            ahead(solid.in_view([0, 1, 2].map(|c| (bounds.min[c] + bounds.max[c]) * 0.5))[2]);
        Ok(SharedPrepared {
            model,
            identity: draw.model.identity(),
            drives: draw.materials,
            frame,
            frame_bind,
            live_binds,
            written,
            additive: shared.blend == BlendMode::Additive,
            clip,
            mirrored,
            transparent,
            faded: (faded && camera.is_some()).then_some(centre),
        })
    }

    /// Draws a shared scene pass's `steps` of the `models`
    /// [`Self::prepare_shared`] made ready: every run of steps of one phase in one render
    /// pass, the first clearing what `pass` says, into the open batch's command buffer
    /// ([`Self::begin_batch`]), or one of its own submitted after them when none is open.
    /// Each model takes one slot of the frame uniform in a batch and writes its
    /// materials once. The batch is submitted first when it is full, or when a model's
    /// materials were written otherwise for an earlier step of it (another item showing
    /// the same model), since every write lands before the whole batch runs: the phase's
    /// render pass ends there and goes on in a new one. With no steps, one render pass
    /// still clears, so no earlier frame's models stay.
    pub(crate) fn draw_shared(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        pass: &SharedPass<'_>,
        models: &[SharedPrepared<'_>],
        steps: &[SharedStep<'_>],
    ) -> Result<(), RenderError> {
        let Some(view) = pass
            .target
            .target()
            .filter(|_| pass.target.owner().is(owner))
        else {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "the target is not a layer this compositor made".into(),
            });
        };
        if let Some(model) = steps
            .iter()
            .filter_map(SharedStep::model)
            .find(|&model| model >= models.len())
        {
            return Err(RenderError::Invalid {
                what: "model",
                detail: format!("a shared step names model {model} of {}", models.len()),
            });
        }
        let samples = pass.multi.map_or(1, |(_, samples)| samples);
        let at = self.pipelines_at(gpu, samples);
        let sky_at = (!pass.sky.is_empty()).then(|| {
            self.sky_fill
                .pipeline(gpu, (samples, pass.surface.is_some()))
        });
        // The depth a faded item's own prepass writes, a copy of the scene depth each
        // time.
        let faded_depth = steps
            .iter()
            .any(|step| step.phase() == SharePhase::Faded)
            .then(|| self.faded_depth(gpu, pass.depth.texture()));
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let opened = self.batch.is_none();
        let mut batch = self.batch.take().unwrap_or_else(Batch::new);
        // Each model's slot of the frame uniform in the batch as it stands.
        let mut slots: Vec<Option<u32>> = vec![None; models.len()];
        let mut from = 0;
        let mut first = true;
        while first || from < steps.len() {
            let phase = steps
                .get(from)
                .map_or(SharePhase::Transparent, SharedStep::phase);
            let mut to = from;
            while let Some(step) = steps.get(to).filter(|step| step.phase() == phase) {
                // A faded item is a render pass of its own.
                if phase == SharePhase::Faded && to > from {
                    break;
                }
                let Some(index) = step.model() else {
                    to += 1;
                    continue;
                };
                if slots[index].is_none() {
                    let model = &models[index];
                    if batch.used + 1 >= FRAME_SLOTS as u32
                        || batch.conflicts(model.identity, model.written)
                    {
                        break;
                    }
                    batch.used += 1;
                    batch.written.push((model.identity, model.written));
                    slots[index] = Some(batch.used);
                    gpu.queue.write_buffer(
                        &self.frame,
                        u64::from(batch.used) * self.frame_stride,
                        f32_bytes(&model.frame),
                    );
                    write_materials(gpu, model.model, model.drives, model.live_binds.as_deref());
                }
                to += 1;
            }
            if to == from && from < steps.len() {
                // The step's model needs the batch submitted first.
                batch.submit(gpu);
                slots.fill(None);
                continue;
            }
            let encoder = batch.encoder(gpu);
            if let (SharePhase::Faded, Some(faded)) = (phase, &faded_depth) {
                if first {
                    // What the pass's first render pass clears is cleared before the
                    // scene depth is copied.
                    self.record_shared(
                        (gpu, encoder),
                        (pass, view, None),
                        (at, sky_at, true, SharePhase::Transparent),
                        (models, &slots),
                        &[],
                    );
                    first = false;
                }
                encoder.copy_texture_to_texture(
                    pass.depth.texture().as_image_copy(),
                    faded.texture().as_image_copy(),
                    pass.depth.texture().size(),
                );
            }
            self.record_shared(
                (gpu, encoder),
                (pass, view, faded_depth.as_ref()),
                (at, sky_at, first, phase),
                (models, &slots),
                &steps[from..to],
            );
            first = false;
            from = to;
        }
        if opened {
            batch.submit(gpu);
        } else {
            self.batch = Some(batch);
        }
        drop(submitting);
        pass.target.mark_changed();
        pass.target.set_content(None);
        Ok(())
    }

    /// Records one render pass of a shared scene pass: `steps`, all of `phase`, at the
    /// slots of the frame uniform `slots` gave their models. The pass's `first` render
    /// pass clears its depth, its surface buffer unless a temporal pass cleared it, and
    /// its colour when the pass says.
    fn record_shared(
        &self,
        (gpu, encoder): (&Gpu, &mut wgpu::CommandEncoder),
        (pass, view, faded_depth): (
            &SharedPass<'_>,
            &wgpu::TextureView,
            Option<&wgpu::TextureView>,
        ),
        (at, sky_at, first, phase): (usize, Option<usize>, bool, SharePhase),
        (models, slots): (&[SharedPrepared<'_>], &[Option<u32>]),
        steps: &[SharedStep<'_>],
    ) {
        let attachment = |view, clear: bool| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        // A multisampled pass keeps its samples between render passes, resolved after
        // the last.
        let colour = attachment(
            pass.multi.map_or(view, |(colour, _)| colour),
            first && pass.clear_color,
        );
        // Drawn for a temporal pass, the compositor clears the surface buffer first:
        // its prepass draws only depth and motion.
        let surface_clear = first && pass.temporal.is_none();
        let with_surface = pass.surface.is_some();
        let attachments = match pass.surface {
            Some(views) => [
                colour,
                attachment(views[0], surface_clear),
                attachment(views[1], surface_clear),
                attachment(views[2], surface_clear),
            ],
            None => [colour, None, None, None],
        };
        let attachments = if with_surface {
            &attachments[..]
        } else {
            &attachments[..1]
        };
        // A temporal pass's prepass draws its depth and the motion buffer only.
        let velocity = pass
            .temporal
            .filter(|_| phase == SharePhase::Prepass)
            .map(|(_, velocity, _)| [attachment(velocity, false)]);
        let attachments = match &velocity {
            Some(target) => &target[..],
            None => attachments,
        };
        // Each role's pipeline for each [`Cull`]: a primitive draws with its material's.
        let (samples, sets) = &self.layer[at];
        let make = |cull| layer_pipelines_culled(gpu, (&self.shader, &self.layout), *samples, cull);
        let role = |pick| RolePipelines {
            sets,
            make: &make,
            pick,
        };
        let shading = |at| {
            role(if with_surface {
                Pick::Surface(at)
            } else {
                Pick::Plain(at)
            })
        };
        let (prepass, opaque, blended) = (shading(0), shading(1), shading(2));
        let additive = role(if with_surface {
            Pick::AdditiveSurface
        } else {
            Pick::Additive
        });
        let faded = role(if with_surface {
            Pick::FadedSurface
        } else {
            Pick::Faded
        });
        let prepass = if velocity.is_some() {
            role(Pick::PrepassVelocity)
        } else {
            prepass
        };
        // A faded item draws over its own copy of the scene depth.
        let depth = match (phase, faded_depth) {
            (SharePhase::Faded, Some(depth)) => depth,
            _ => pass.depth,
        };
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(if phase == SharePhase::Faded {
                "jstream-render-model-shared-faded"
            } else {
                "jstream-render-model-shared"
            }),
            color_attachments: attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: if first && pass.clear_depth {
                        wgpu::LoadOp::Clear(0.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    // Cards test the scene depth after the pass.
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        #[cfg(test)]
        SHARED_RENDER_PASSES.with(|count| count.set(count.get() + 1));
        if let Some([x0, y0, x1, y1]) = self.clip {
            let (width, height) = (pass.target.width(), pass.target.height());
            let (x0, y0) = (x0.min(width), y0.min(height));
            let (x1, y1) = (x1.clamp(x0, width), y1.clamp(y0, height));
            render.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
        }
        // The pipeline last set, by whether it is the additive one and its [`Cull`]: set
        // again only when a primitive needs another.
        let mut current: Option<*const wgpu::RenderPipeline> = None;
        for step in steps {
            let Some(index) = step.model() else {
                if let Some(sky_at) = sky_at {
                    for layer in pass.sky {
                        self.sky_fill.record(gpu, &mut render, sky_at, layer);
                    }
                    // The sky set its own pipeline.
                    current = None;
                }
                continue;
            };
            let model = &models[index];
            let Some(slot) = slots[index] else {
                continue;
            };
            let uploaded = model.model;
            let offset = u32::try_from(u64::from(slot) * self.frame_stride).unwrap_or(0);
            render.set_bind_group(0, &model.frame_bind, &[offset]);
            render.set_bind_group(
                2,
                uploaded.pose.as_ref().map_or(&self.rest_pose, |p| &p.1),
                &[],
            );
            // Draws `p` with its material's pipeline of `role`; a double-sided one
            // `in_layers` back faces first ([`Cull::passes`]). `current` is the
            // pipeline last set, which is set again only when another is needed.
            let draw_one =
                |render: &mut wgpu::RenderPass<'_>,
                 p: &GpuPrimitive,
                 (role, in_layers): (&RolePipelines<'_>, bool),
                 current: &mut Option<*const wgpu::RenderPipeline>| {
                    let Some(material) = uploaded.materials.get(p.material) else {
                        return;
                    };
                    if culled(uploaded, p, &model.clip) {
                        return;
                    }
                    let bind = model
                        .live_binds
                        .as_ref()
                        .and_then(|live| live.bind(p, &uploaded.materials))
                        .unwrap_or(&material.bind);
                    render.set_bind_group(1, bind, &[]);
                    render.set_bind_group(2, uploaded.pose_for(p, &self.rest_pose), &[]);
                    p.bind_vertices(render);
                    render.set_index_buffer(p.indices.slice(..), p.index_format);
                    let (culls, count) =
                        Cull::passes(material.double_sided, model.mirrored, in_layers);
                    for &cull in &culls[..count] {
                        let pipeline = role.get(cull, p);
                        if *current != Some(std::ptr::from_ref(pipeline)) {
                            render.set_pipeline(pipeline);
                            *current = Some(std::ptr::from_ref(pipeline));
                        }
                        render.draw_indexed(0..p.index_count, 0, 0..1);
                    }
                };
            let is_opaque = |p: &&GpuPrimitive| {
                !uploaded
                    .materials
                    .get(p.material)
                    .is_some_and(|m| m.blended)
            };
            match *step {
                // Every model's prepass before any model's shading, so the equal test
                // keeps the nearest of all of them.
                SharedStep::Prepass(_) => {
                    for p in uploaded.primitives.iter().filter(is_opaque) {
                        draw_one(&mut render, p, (&prepass, false), &mut current);
                    }
                }
                // Last to first, as a model's own layer shades them ([`Self::draw_as`]).
                // An additive item never reaches here: all of it is transparent.
                SharedStep::Shade(_) => {
                    for p in uploaded.primitives.iter().rev().filter(is_opaque) {
                        draw_one(&mut render, p, (&opaque, false), &mut current);
                    }
                }
                SharedStep::Transparent(_, prims) => {
                    let role = if model.additive { &additive } else { &blended };
                    for &index in prims {
                        if let Some(primitive) = uploaded.primitives.get(index) {
                            draw_one(
                                &mut render,
                                primitive,
                                (role, !model.additive),
                                &mut current,
                            );
                        }
                    }
                }
                // Its nearest opaque surface only, faded as one picture, then its own
                // blended primitives over that depth.
                SharedStep::Faded(_, prims) => {
                    for p in uploaded.primitives.iter().filter(is_opaque) {
                        draw_one(&mut render, p, (&prepass, false), &mut current);
                    }
                    for p in uploaded.primitives.iter().rev().filter(is_opaque) {
                        draw_one(&mut render, p, (&faded, false), &mut current);
                    }
                    for &index in prims {
                        if let Some(primitive) = uploaded.primitives.get(index) {
                            draw_one(&mut render, primitive, (&blended, true), &mut current);
                        }
                    }
                }
                SharedStep::Sky => {}
            }
        }
    }

    /// Draws `draw` into `target`: through its camera, or, [`DrawAs::InTexture`], laid
    /// flat over the target in its own texture coordinates while shaded where it sits in
    /// the scene, its camera's side of it facing. [`DrawAs::Surface`] draws what a
    /// screen-space reflection reads instead, into its targets, `target` the first.
    pub(crate) fn draw_as(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        draw: &ModelDraw<'_>,
        (target, view_depth): (&Image, Option<&Image>),
        (live, panoramas): (&[LiveView<'_>], Panoramas<'_>),
        mode: DrawMode<'_>,
    ) -> Result<(), RenderError> {
        let DrawMode { how, behind } = mode;
        let in_texture = matches!(how, DrawAs::InTexture);
        let model = &draw.model.inner;
        if !model.owner.is(owner) {
            return Err(RenderError::Invalid {
                what: "model",
                detail: "the model was uploaded by another compositor".into(),
            });
        }
        let Some(view) = target.target().filter(|_| target.owner().is(owner)) else {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "the target is not a layer this compositor made".into(),
            });
        };
        let (width, height) = (target.width(), target.height());
        // Its view depth, read from the depth the layer's pass tests rather than drawn
        // again: a depth layer this compositor made, of the layer's size.
        let view_depth = match view_depth {
            Some(depth) => Some(
                depth
                    .depth_target()
                    .filter(|_| {
                        depth.owner().is(owner)
                            && (depth.width(), depth.height()) == (width, height)
                    })
                    .map(|view| (depth, view))
                    .ok_or_else(|| RenderError::Invalid {
                        what: "layer",
                        detail: "the view depth is not a depth layer this compositor made \
                                 of the model's layer's size"
                            .into(),
                    })?,
            ),
            None => None,
        };
        // The other models' depth it goes behind: a view depth this compositor
        // made, of the layer's size and part of the canvas. A lit card and a surface on its
        // own are never drawn behind one.
        let behind =
            match behind.filter(|_| matches!(how, DrawAs::Layer | DrawAs::LayerWithSurface(_))) {
                Some(image) => Some(
                    image
                        .depth_target()
                        .filter(|_| {
                            image.owner().is(owner)
                                && (image.width(), image.height()) == (width, height)
                        })
                        .ok_or_else(|| RenderError::Invalid {
                            what: "layer",
                            detail: "the depth a model goes behind is not a depth layer this \
                                 compositor made of the model's layer's size"
                                .into(),
                        })?,
                ),
                None => None,
            };
        let Setup {
            camera,
            solid,
            clip,
            mirrored,
            maps,
            chains,
            frame,
        } = self.setup(
            owner,
            draw,
            target,
            in_texture,
            panoramas,
            (1.0, false, None),
        )?;
        // A layer that still holds this very draw is left as it is.
        // One drawn behind other models is drawn again each frame: what they hide moves
        // with them.
        let keeps = behind.is_none() && matches!(how, DrawAs::Layer | DrawAs::LayerWithSurface(_));
        if keeps {
            let mut asked = std::mem::take(&mut self.asked);
            asked.fill(
                (model, draw, owner),
                (f32_bytes(&frame), maps, chains.map(|chain| chain.is_some())),
                (self.samples, self.post),
            );
            asked.hold(target, view_depth.map(|(depth, _)| depth), &how);
            let held = self
                .kept
                .iter()
                .any(|kept| kept.target.ptr_eq(&asked.target) && *kept == asked);
            self.asked = asked;
            if held {
                return Ok(());
            }
        }
        let frame_bind = self.frame_bind_for(gpu, maps, chains);
        let live_binds =
            (!draw.textures.is_empty()).then(|| self.live_binds(gpu, model, draw.textures, live));
        let beside = match how {
            DrawAs::LayerWithSurface(layers) => {
                let views = surface_views(gpu, owner, layers)?;
                if (layers[0].width(), layers[0].height()) != (width, height) {
                    return Err(RenderError::Invalid {
                        what: "layer",
                        detail: "a model's surface layers are not its layer's size".into(),
                    });
                }
                Some((layers, views))
            }
            _ => None,
        };
        // A lit card's quad covers its whole target, with no edge to smooth.
        let samples = if in_texture { 1 } else { self.samples };
        let multi = (samples > 1).then(|| {
            let resolve = beside.as_ref().map(|_| &self.surface_resolve);
            self.msaa
                .get(gpu, ((width, height), samples), resolve, self.now)
        });
        let own_depth = match &multi {
            Some(multi) => multi.depth.clone(),
            None => self.depth_view(gpu, width, height),
        };
        let depth = &own_depth;
        let at = self.pipelines_at(gpu, samples);
        // Blended primitives far to near by their centres.
        self.order.clear();
        for (index, p) in model.primitives.iter().enumerate() {
            if model.materials.get(p.material).is_some_and(|m| m.blended) {
                self.order.push((solid.in_view(p.center)[2], index));
            }
        }
        self.order
            .sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        // A surface buffer's model draws are steps of an open batch: it takes
        // the batch's next slot of the frame uniform and records into its command buffer.
        // The batch is submitted first when it is full, or when this model's materials
        // were written otherwise for an earlier step of it (another item showing the same
        // model), since every write lands before the whole batch runs. Any other draw
        // submits what the batch holds, then submits on its own.
        let mut batch = self.batch.take();
        if !matches!(how, DrawAs::Surface(_))
            && let Some(mut open) = batch.take()
        {
            open.submit(gpu);
            self.batch = Some(open);
        }
        let slot = match batch.as_mut() {
            Some(open) => {
                let written = written_materials(model, draw.materials, live_binds.as_deref());
                if open.used + 1 >= FRAME_SLOTS as u32
                    || open.conflicts(draw.model.identity(), written)
                {
                    open.submit(gpu);
                }
                open.used += 1;
                open.written.push((draw.model.identity(), written));
                u64::from(open.used)
            }
            None => 0,
        };
        let slot_offset = u32::try_from(slot * self.frame_stride).unwrap_or(0);
        gpu.queue
            .write_buffer(&self.frame, u64::from(slot_offset), f32_bytes(&frame));
        write_materials(gpu, model, draw.materials, live_binds.as_deref());
        // A surface on its own reads the same materials, live textures and drives.
        if let DrawAs::Surface(targets) = how {
            let drawn = self.draw_surface(
                gpu,
                owner,
                (model, &frame_bind, live_binds.as_deref()),
                (targets, (batch.as_mut(), slot_offset)),
                mirrored,
            );
            self.batch = self.batch.take().or(batch);
            drop(submitting);
            return drawn;
        }
        let mut own = None;
        let encoder = match batch.as_mut() {
            Some(open) => open.encoder(gpu),
            None => own.insert(gpu.work_encoder("jstream-render-model")),
        };
        // Behind other models, its depth starts as theirs: each sample holds
        // the nearest of them there, so a fragment they hide fails the test below.
        // Only where the model can reach: elsewhere its depth stays cleared, which the
        // resolve reads as no depth of its own either.
        if let Some(behind) = behind {
            let reach = model
                .pose
                .is_none()
                .then(|| drawn_box(&clip, model.bounds, (width, height)))
                .flatten();
            self.depth_resolve
                .record_seed(gpu, encoder, behind, (depth, samples), reach);
        }
        {
            let cleared = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            // Multisampled, the colour's samples resolve into the layer as
            // the pass ends and are not kept; the surface's are kept for its resolve.
            let colour = match &multi {
                Some(multi) => Some(wgpu::RenderPassColorAttachment {
                    view: &multi.colour,
                    depth_slice: None,
                    resolve_target: Some(view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                }),
                None => cleared(view),
            };
            let surface_views = match (&multi, &beside) {
                (
                    Some(Drawn {
                        surface: Some((views, _)),
                        ..
                    }),
                    Some(_),
                ) => Some([&views[0], &views[1], &views[2]]),
                (_, Some((_, views))) => Some(*views),
                _ => None,
            };
            let attachments = match surface_views {
                Some(views) => [
                    colour,
                    cleared(views[0]),
                    cleared(views[1]),
                    cleared(views[2]),
                ],
                None => [colour, None, None, None],
            };
            let with_surface = beside.is_some();
            let attachments = if with_surface {
                &attachments[..]
            } else {
                &attachments[..1]
            };
            // Each role's pipeline for each [`Cull`]: a primitive draws with its
            // material's.
            let (samples, sets) = &self.layer[at];
            let make =
                |cull| layer_pipelines_culled(gpu, (&self.shader, &self.layout), *samples, cull);
            let role = |at| RolePipelines {
                sets,
                make: &make,
                pick: if with_surface {
                    Pick::Surface(at)
                } else {
                    Pick::Plain(at)
                },
            };
            let (prepass, opaque, blended) = (role(0), role(1), role(2));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model"),
                color_attachments: attachments,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: if behind.is_some() {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(0.0)
                        },
                        // Kept when a later pass reads it: the view depth.
                        store: if view_depth.is_some() && camera.is_some() {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &frame_bind, &[slot_offset]);
            pass.set_bind_group(
                2,
                model.pose.as_ref().map_or(&self.rest_pose, |p| &p.1),
                &[],
            );
            // Draws `p` with its material's pipeline of `role`, set only when it is not
            // the one `current` was: a model's primitives mostly share one.
            // A double-sided one `in_layers` draws back faces first ([`Cull::passes`]).
            let draw_one =
                |pass: &mut wgpu::RenderPass<'_>,
                 p: &GpuPrimitive,
                 (role, in_layers): (&RolePipelines<'_>, bool),
                 current: &mut Option<*const wgpu::RenderPipeline>| {
                    let Some(material) = model.materials.get(p.material) else {
                        return;
                    };
                    if culled(model, p, &clip) {
                        return;
                    }
                    let bind = live_binds
                        .as_ref()
                        .and_then(|live| live.bind(p, &model.materials))
                        .unwrap_or(&material.bind);
                    pass.set_bind_group(1, bind, &[]);
                    pass.set_bind_group(2, model.pose_for(p, &self.rest_pose), &[]);
                    p.bind_vertices(pass);
                    pass.set_index_buffer(p.indices.slice(..), p.index_format);
                    let (culls, count) = Cull::passes(material.double_sided, mirrored, in_layers);
                    for &cull in &culls[..count] {
                        let pipeline = role.get(cull, p);
                        if *current != Some(std::ptr::from_ref(pipeline)) {
                            pass.set_pipeline(pipeline);
                            *current = Some(std::ptr::from_ref(pipeline));
                        }
                        pass.draw_indexed(0..p.index_count, 0, 0..1);
                    }
                };
            // Depth first, then shading only where it is the nearest: a pixel several
            // surfaces cover is shaded once, not once a surface.
            let is_opaque =
                |p: &&GpuPrimitive| !model.materials.get(p.material).is_some_and(|m| m.blended);
            let mut current = None;
            for p in model.primitives.iter().filter(is_opaque) {
                draw_one(&mut pass, p, (&prepass, false), &mut current);
            }
            // Last to first: where two primitives lie in one plane both pass the equal
            // test and the later draw replaces the earlier, so this order shows the
            // first of them, as one pass that kept the first nearest fragment did.
            // Inside one primitive its triangles still draw in index order, so of two
            // of its own triangles in one plane the later now shows.
            let mut current = None;
            for p in model.primitives.iter().rev().filter(is_opaque) {
                draw_one(&mut pass, p, (&opaque, false), &mut current);
            }
            let mut current = None;
            for &(_, index) in &self.order {
                draw_one(
                    &mut pass,
                    &model.primitives[index],
                    (&blended, true),
                    &mut current,
                );
            }
        }
        if let (
            Some(Drawn {
                surface: Some((_, bind)),
                ..
            }),
            Some((_, views)),
        ) = (&multi, &beside)
        {
            self.surface_resolve.record(encoder, bind, *views);
        }
        // A model's own layer is smoothed as the shared pass is.
        if !in_texture && !matches!(how, DrawAs::Surface(_)) {
            self.smoothing
                .record_in_place(gpu, encoder, self.post, (target.texture(), view));
        }
        if let Some((_, depth_view)) = view_depth {
            self.record_view_depth(
                gpu,
                encoder,
                (model, camera.is_some()),
                (depth, samples),
                (behind, depth_view),
            );
        }
        if let Some(own) = own {
            gpu.submit_work(own);
        }
        self.batch = self.batch.take().or(batch);
        target.mark_changed();
        // Outside the model's box on the target the layer is transparent: what places
        // or filters it draws only over the rest.
        let content = (!in_texture && model.pose.is_none())
            .then(|| drawn_box(&clip, model.bounds, (width, height)))
            .flatten();
        target.set_content(content);
        if let Some((layers, _)) = beside {
            for layer in layers {
                layer.mark_changed();
                layer.set_content(content);
            }
        }
        // Its view depth holds the model where the layer does, and nothing elsewhere.
        if let Some((depth, _)) = view_depth {
            depth.mark_changed();
            depth.set_content(content);
        }
        drop(submitting);
        if keeps {
            self.keep(target, view_depth.map(|(depth, _)| depth), &how);
        }
        Ok(())
    }

    /// What every draw of `draw` into `target` works out first: its camera's view, its
    /// solid and clip transform, the frame textures it reads, and its frame uniform's
    /// values, drawn at `opacity`, writing no surface when `no_surface`, and moved for a
    /// temporal pass. Records how much of each live texture's resolution it needs.
    fn setup<'p>(
        &mut self,
        owner: &Owner,
        draw: &ModelDraw<'p>,
        target: &Image,
        in_texture: bool,
        panoramas: Panoramas<'p>,
        (opacity, no_surface, temporal): (f32, bool, Option<TemporalStep>),
    ) -> Result<Setup<'p>, RenderError> {
        let model = &draw.model.inner;
        // The canvas the model is placed on is the target's extent: a layer drawn with
        // fewer pixels than its canvas holds the same picture, less sharp. A
        // layer that holds a part of its canvas sees the whole canvas through
        // its camera, cut to that part.
        let window = target.window().filter(|_| !in_texture);
        let canvas = match window {
            Some(window) => Canvas {
                width: window.canvas.0,
                height: window.canvas.1,
            },
            None => canvas_of(target),
        };
        let camera = match draw.camera {
            Some(camera) => Some(camera.view(canvas).map_err(placement)?),
            None => None,
        };
        let solid = draw
            .geometry
            .solid(model.bounds, camera.as_ref())
            .map_err(placement)?;
        // Orthographic depth: scaled so the model's own depth stays well inside 0..1.
        let reach = (0..8)
            .map(|i| {
                let pick = |bit: usize, axis: usize| {
                    if i & (1 << bit) == 0 {
                        model.bounds.min[axis]
                    } else {
                        model.bounds.max[axis]
                    }
                };
                solid.in_view([pick(0, 0), pick(1, 1), pick(2, 2)])[2].abs()
            })
            .fold(1.0f64, f64::max);
        let (clip, mirrored) = if in_texture {
            // A model point's x and y, from -0.5 to 0.5, across the whole target; the
            // quad winds as a front face, so the shader's mirroring picks the side.
            let clip = [
                [2.0, 0.0, 0.0, 0.0],
                [0.0, -2.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.5, 1.0],
            ];
            (clip, !sees_front(&solid))
        } else {
            let clip = solid.clip_matrix(canvas, 0.45 / reach);
            let clip = match window {
                Some(window) => windowed(clip, window, target.extent()),
                None => clip,
            };
            (clip, solid.mirrored())
        };
        // How much of a live texture's resolution this draw needs, for a picture drawn
        // only as large as it is seen.
        if !in_texture {
            let on: Vec<OnMap> = draw
                .textures
                .iter()
                .map(|texture| (texture.on.map(str::to_owned), texture.map))
                .collect();
            for (slot, texture) in draw.textures.iter().enumerate() {
                if let Some(image) = texture.image {
                    image.record_draw(live_minification(
                        model,
                        (&on, slot, texture.region),
                        &clip,
                        canvas_of(target),
                        (image.width(), image.height()),
                    ));
                }
            }
        }
        let lights = match (draw.lights, camera.as_ref()) {
            (Some(lights), Some(view)) if draw.lighting != Lighting::Unlit => {
                Some(SceneLighting::new(lights, view))
            }
            _ => None,
        };
        // The shadow maps of the lights that shade it, that this compositor drew.
        let mut views = [[0.0f32; 16]; MAX_SHADOW_MAPS];
        let mut maps: [Option<&Image>; FRAME_TEXTURES] = [None; FRAME_TEXTURES];
        let mut count = 0;
        if let (Some(lighting), Some(view)) = (lights.as_ref(), camera.as_ref()) {
            for shadow in draw.shadows {
                if count == MAX_SHADOW_MAPS || !shadow.image.owner().is(owner) {
                    continue;
                }
                if let Some(seen) = shadow_view(shadow, lighting, view) {
                    views[count] = seen;
                    maps[count] = Some(shadow.image);
                    count += 1;
                }
            }
        }
        // What the model reflects, in place of the studio
        // gradient or its scene's sky: a picture seen as a panorama about the viewing
        // frame, unscaled by any ambient light unless the scene has one.
        let reflection = draw
            .reflection
            .filter(|image| image.owner().is(owner) && draw.lighting != Lighting::Unlit);
        // The scene's sky, for a model lit by its scene.
        let mut sky = match (
            reflection,
            draw.environment,
            lights.as_ref(),
            camera.as_ref(),
        ) {
            (Some(image), ..) => {
                maps[MAX_SHADOW_MAPS] = Some(image);
                Some(reflection_values(image, lights.as_ref(), camera.as_ref()))
            }
            (None, Some(environment), Some(lighting), Some(view)) => {
                let image = environment.image.filter(|image| image.owner().is(owner));
                maps[MAX_SHADOW_MAPS] = image;
                Some(environment_values(&environment, image, lighting, view))
            }
            _ => None,
        };
        // The reflection probe a model lit by its scene reads.
        let mut probe = match (draw.probe, lights.as_ref(), camera.as_ref()) {
            (Some(probe), Some(_), Some(view))
                if probe.image.owner().is(owner) && draw.lighting == Lighting::Scene =>
            {
                maps[PROBE_SLOT] = Some(probe.image);
                Some(probe_values(&probe, view))
            }
            _ => None,
        };
        // A picture read through its mip chain reads premultiplied linear light.
        let mut chains = [None; FRAME_TEXTURES];
        for (slot, chain) in [
            (MAX_SHADOW_MAPS, panoramas.sky),
            (PROBE_SLOT, panoramas.probe),
        ] {
            chains[slot] = maps[slot].and_then(|image| Panoramas::of(chain, image));
        }
        let premultiplied = crate::image::Alpha::Premultiplied.shader_mode();
        if let (Some(values), Some(_)) = (sky.as_mut(), chains[MAX_SHADOW_MAPS]) {
            values[SKY_MODE] = premultiplied;
        }
        if let (Some(values), Some(_)) = (probe.as_mut(), chains[PROBE_SLOT]) {
            values[PROBE_MODE] = premultiplied;
        }
        let frame = frame_bytes(
            (&solid, mirrored),
            &clip,
            draw.lighting,
            lights.as_ref(),
            (
                &views[..count],
                sky.as_ref(),
                floor_cut(draw.floor, camera.as_ref()),
                probe.as_ref(),
            ),
            (opacity, no_surface, 0.0),
        );
        // Drawn for a temporal pass, the samples move by the frame's jitter,
        // and the motion transforms hold where the model is now and was before.
        let mut frame = frame;
        if let Some(temporal) = temporal {
            let prev = self.motion_before(temporal, clip);
            let moved = jittered(clip, temporal.jitter, (target.width(), target.height()));
            frame[..16].copy_from_slice(moved.as_flattened());
            let at = ((FRAME_BYTES - MOTION_BYTES / 2) / 4) as usize;
            frame[at..at + 16].copy_from_slice(prev.as_flattened());
        }
        Ok(Setup {
            camera,
            solid,
            clip,
            mirrored,
            maps,
            chains,
            frame,
        })
    }

    /// Remembers that `target`, with its view depth and the surface layers of `how`,
    /// now holds the draw [`Self::asked`] describes.
    fn keep(&mut self, target: &Image, view_depth: Option<&Image>, how: &DrawAs<'_>) {
        self.kept.retain(|kept| kept.target.strong_count() > 0);
        let mut asked = std::mem::take(&mut self.asked);
        asked.hold(target, view_depth, how);
        match self
            .kept
            .iter_mut()
            .find(|kept| kept.target.ptr_eq(&asked.target))
        {
            Some(kept) => std::mem::swap(kept, &mut asked),
            None => self.kept.push(std::mem::take(&mut asked)),
        }
        self.asked = asked;
    }

    /// Records the view depth of the model whose layer's pass just tested `depth` into
    /// `target`, as [`Self::draw_depth`] would draw it: the
    /// opaque primitives' nearest depth read from the tested one, then the blended
    /// primitives at least half opaque drawn over it, the nearest kept, since the layer's
    /// pass tests them but writes no depth for them. Seen without a camera it holds
    /// nothing, as `draw_depth` draws nothing.
    fn record_view_depth(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        (model, seen): (&Uploaded, bool),
        (depth, samples): (&wgpu::TextureView, u32),
        (behind, target): (Option<&wgpu::TextureView>, &wgpu::TextureView),
    ) {
        if !seen {
            let _cleared = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-view-depth-clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return;
        }
        self.depth_resolve
            .record(gpu, encoder, (depth, samples), behind, target);
        if self.order.is_empty() {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-view-depth-blended"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.depth_only);
        pass.set_bind_group(0, &self.frame_bind, &[0]);
        pass.set_bind_group(
            2,
            model.pose.as_ref().map_or(&self.rest_pose, |p| &p.1),
            &[],
        );
        for &(_, index) in &self.order {
            let p = &model.primitives[index];
            let Some(material) = model.materials.get(p.material) else {
                continue;
            };
            pass.set_bind_group(1, &material.bind, &[]);
            pass.set_bind_group(2, model.pose_for(p, &self.rest_pose), &[]);
            p.bind_vertices(&mut pass);
            pass.set_index_buffer(p.indices.slice(..), p.index_format);
            pass.draw_indexed(0..p.index_count, 0, 0..1);
        }
    }

    /// Adds `draw`'s view depth to `target`, keeping what is there
    /// where it is nearer: [`Self::draw_depths`] of one model.
    pub(crate) fn draw_depth(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        draw: &ModelDraw<'_>,
        target: &Image,
        of: DepthOf,
    ) -> Result<(), RenderError> {
        self.draw_depths(gpu, owner, &[(draw, of)], target)
    }

    /// Adds the view depth of each of `draws` to `target`, keeping
    /// what is there where it is nearer. A draw without a camera adds nothing. Each draw's
    /// `DepthOf` says which of its primitives: all, or only its blended ones (its opaque
    /// ones are in a scene depth that [`Self::blend_scene_depth`] folds into `target`).
    ///
    /// They are drawn together, as [`Self::draw_behind`] draws its models: one render
    /// pass of one submit, each draw with its own slot of the frame uniform, so a shadow
    /// map or a view depth of many models costs one submit rather than one a model.
    /// More draws than the frame uniform has slots for take a pass and a submit
    /// for each slotful. A draw whose placement can't be drawn fails the call; the draws
    /// before it are drawn.
    pub(crate) fn draw_depths(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        draws: &[(&ModelDraw<'_>, DepthOf)],
        target: &Image,
    ) -> Result<(), RenderError> {
        let Some(view) = target.depth_target().filter(|_| target.owner().is(owner)) else {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "the target is not a depth layer this compositor made".into(),
            });
        };
        let canvas = canvas_of(target);
        // Each draw's model, which primitives, frame uniform, drawn box and clip transform (which leaves out primitives off the view), until the
        // first that fails.
        let mut frames = Vec::with_capacity(draws.len());
        let mut failed = None;
        for &(draw, of) in draws {
            let model = &draw.model.inner;
            if !model.owner.is(owner) {
                failed = Some(RenderError::Invalid {
                    what: "model",
                    detail: "the model was uploaded by another compositor".into(),
                });
                break;
            }
            let Some(camera) = draw.camera else {
                continue;
            };
            let solid = camera.view(canvas).map_err(placement).and_then(|camera| {
                draw.geometry
                    .solid(model.bounds, Some(&camera))
                    .map_err(placement)
                    .map(|solid| (solid, camera))
            });
            let (solid, camera) = match solid {
                Ok(solid) => solid,
                Err(err) => {
                    failed = Some(err);
                    break;
                }
            };
            // With perspective the orthographic depth scale is unused.
            let clip = solid.clip_matrix(canvas, 0.0);
            let frame = frame_bytes(
                (&solid, solid.mirrored()),
                &clip,
                Lighting::Unlit,
                None,
                (&[], None, floor_cut(draw.floor, Some(&camera)), None),
                {
                    let (opacity, keep) = of.alpha.uniform();
                    (opacity, false, keep)
                },
            );
            let drawn = model
                .pose
                .is_none()
                .then(|| drawn_box(&clip, model.bounds, (target.width(), target.height())))
                .flatten();
            frames.push((model, of, frame, drawn, clip));
        }
        if !frames.is_empty() {
            let tested = self.depth_test_view(gpu, target.width(), target.height());
            let lock = gpu.submit.clone();
            let submitting = lock.lock();
            // The first slot is a lone draw's, so these take the ones after it.
            for chunk in frames.chunks(FRAME_SLOTS as usize - 1) {
                for (slot, (_, _, frame, _, _)) in chunk.iter().enumerate() {
                    let offset = (slot as u64 + 1) * self.frame_stride;
                    gpu.queue
                        .write_buffer(&self.frame, offset, f32_bytes(frame));
                }
                let mut encoder = gpu.work_encoder("jstream-render-model-view-depth");
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("jstream-render-model-view-depth"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        // Each pass tests its own models against each other only: what
                        // the target held is kept by the blend.
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &tested,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    // The full pipeline or the lean one, set only as it changes.
                    let mut lean = None;
                    for (slot, (model, of, _, _, clip)) in chunk.iter().enumerate() {
                        let offset =
                            u32::try_from((slot as u64 + 1) * self.frame_stride).unwrap_or(0);
                        pass.set_bind_group(0, &self.frame_bind, &[offset]);
                        for p in &model.primitives {
                            let Some(material) = model.materials.get(p.material) else {
                                continue;
                            };
                            if (of.blended_only && !material.blended) || culled(model, p, clip) {
                                continue;
                            }
                            if lean != Some(p.lean) {
                                pass.set_pipeline(if p.lean {
                                    &self.lean_depth[1]
                                } else {
                                    &self.depth_tested
                                });
                                lean = Some(p.lean);
                            }
                            pass.set_bind_group(1, &material.bind, &[]);
                            pass.set_bind_group(2, model.pose_for(p, &self.rest_pose), &[]);
                            p.bind_vertices(&mut pass);
                            pass.set_index_buffer(p.indices.slice(..), p.index_format);
                            pass.draw_indexed(0..p.index_count, 0, 0..1);
                        }
                    }
                }
                gpu.submit_work(encoder);
            }
            // The target holds what it held and each unposed model's box more.
            let content = frames
                .iter()
                .fold(target.content(), |held, (_, _, _, drawn, _)| {
                    held.zip(*drawn).map(|(held, drawn)| union(held, drawn))
                });
            target.mark_changed();
            target.set_content(content);
            drop(submitting);
        }
        failed.map_or(Ok(()), Err)
    }

    /// Replaces `target`, the depth a model's own layer goes behind, with the
    /// opaque and masked view depth of `draws`, the other models of its scene, drawn
    /// through `target`'s part of the canvas as [`Self::draw_depth`] draws a model's, but
    /// of only the faces each one's own layer draws ([`Cull::of`]): a one-sided
    /// material's back face, which shows nothing, hides nothing either. Cleared, then all
    /// of them in one pass of one submit, each with its own slot of the frame uniform. A
    /// draw without a camera, or whose placement can't be drawn, adds nothing.
    pub(crate) fn draw_behind(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        draws: &[ModelDraw<'_>],
        target: &Image,
    ) -> Result<(), RenderError> {
        let Some(view) = target.depth_target().filter(|_| target.owner().is(owner)) else {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "the target is not a depth layer this compositor made".into(),
            });
        };
        let window = target.window();
        let canvas = match window {
            Some(window) => Canvas {
                width: window.canvas.0,
                height: window.canvas.1,
            },
            None => canvas_of(target),
        };
        // Each draw's frame uniform and the slot it is written to; the first slot is a
        // lone draw's, so these take the ones after it.
        let mut frames = Vec::with_capacity(draws.len());
        for draw in draws.iter().take(FRAME_SLOTS as usize - 1) {
            let model = &draw.model.inner;
            if !model.owner.is(owner) {
                return Err(RenderError::Invalid {
                    what: "model",
                    detail: "the model was uploaded by another compositor".into(),
                });
            }
            let Some(camera) = draw.camera else {
                continue;
            };
            let Ok(camera) = camera.view(canvas) else {
                continue;
            };
            let Ok(solid) = draw.geometry.solid(model.bounds, Some(&camera)) else {
                continue;
            };
            let clip = solid.clip_matrix(canvas, 0.0);
            let clip = match window {
                Some(window) => windowed(clip, window, target.extent()),
                None => clip,
            };
            let frame = frame_bytes(
                (&solid, solid.mirrored()),
                &clip,
                Lighting::Unlit,
                None,
                (&[], None, floor_cut(draw.floor, Some(&camera)), None),
                (1.0, false, 0.0),
            );
            frames.push((model, frame, clip, solid.mirrored()));
        }
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        for (slot, (_, frame, ..)) in frames.iter().enumerate() {
            let offset = (slot as u64 + 1) * self.frame_stride;
            gpu.queue
                .write_buffer(&self.frame, offset, f32_bytes(frame));
        }
        let mut encoder = gpu.work_encoder("jstream-render-model-behind-depth");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-behind-depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut current = None;
            for (slot, (model, _, clip, mirrored)) in frames.iter().enumerate() {
                let offset = u32::try_from((slot as u64 + 1) * self.frame_stride).unwrap_or(0);
                pass.set_bind_group(0, &self.frame_bind, &[offset]);
                for p in &model.primitives {
                    let Some(material) = model.materials.get(p.material) else {
                        continue;
                    };
                    if material.blended || culled(model, p, clip) {
                        continue;
                    }
                    // Only the faces its own draw keeps: a one-sided material's back
                    // faces hide nothing, as they show nothing.
                    let cull = Cull::of(material.double_sided, *mirrored);
                    let pick = (p.lean, cull);
                    if current != Some(pick) {
                        pass.set_pipeline(&self.behind_depth[usize::from(p.lean)][cull.index()]);
                        current = Some(pick);
                    }
                    pass.set_bind_group(1, &material.bind, &[]);
                    pass.set_bind_group(2, model.pose_for(p, &self.rest_pose), &[]);
                    p.bind_vertices(&mut pass);
                    pass.set_index_buffer(p.indices.slice(..), p.index_format);
                    pass.draw_indexed(0..p.index_count, 0, 0..1);
                }
            }
        }
        gpu.submit_work(encoder);
        target.mark_changed();
        target.set_content(None);
        drop(submitting);
        Ok(())
    }

    /// Clears `targets`, a screen-space reflection's surface buffer,
    /// and the depth its models test against, before [`Self::draw_surface_of`] draws
    /// each model into them.
    pub(crate) fn clear_surface(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        targets: [&Image; 3],
    ) -> Result<(), RenderError> {
        let views = surface_views(gpu, owner, targets)?;
        let (width, height) = (targets[0].width(), targets[0].height());
        let depth = self.surface_depth_view(gpu, width, height);
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-surface-clear");
        {
            let clear = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-surface-clear"),
                color_attachments: &[clear(views[0]), clear(views[1]), clear(views[2])],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        gpu.submit_work(encoder);
        for target in targets {
            target.mark_changed();
            target.set_content(None);
        }
        drop(submitting);
        Ok(())
    }

    /// Draws `draw`'s surface into `targets`, shaded as
    /// [`Self::draw`] shades it, where it is nearer than what the targets hold since
    /// [`Self::clear_surface`]. Nothing without a camera.
    pub(crate) fn draw_surface_of(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        draw: &ModelDraw<'_>,
        (targets, (live, panoramas)): ([&Image; 3], (&[LiveView<'_>], Panoramas<'_>)),
    ) -> Result<(), RenderError> {
        if draw.camera.is_none() {
            return Ok(());
        }
        self.draw_as(
            gpu,
            owner,
            draw,
            (targets[0], None),
            (live, panoramas),
            DrawMode {
                how: DrawAs::Surface(targets),
                behind: None,
            },
        )
    }

    /// The surface pass of [`Self::draw_as`], which holds the submit lock and wrote the
    /// frame and the materials' drives: every primitive, the nearest kept, each bound as
    /// the layer binds it (its live texture's group where it has one). In an open batch
    /// it records into the batch's buffer with the frame uniform at the batch's slot.
    fn draw_surface(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        (model, frame_bind, live_binds): (&Uploaded, &wgpu::BindGroup, Option<&LiveSet>),
        (targets, (batch, slot_offset)): ([&Image; 3], (Option<&mut Batch>, u32)),
        mirrored: bool,
    ) -> Result<(), RenderError> {
        let views = surface_views(gpu, owner, targets)?;
        let (width, height) = (targets[0].width(), targets[0].height());
        let depth = self.surface_depth_view(gpu, width, height);
        let mut own = None;
        let encoder = match batch {
            Some(open) => open.encoder(gpu),
            None => own.insert(gpu.work_encoder("jstream-render-model-surface")),
        };
        {
            let keep = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-surface"),
                color_attachments: &[keep(views[0]), keep(views[1]), keep(views[2])],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, frame_bind, &[slot_offset]);
            pass.set_bind_group(
                2,
                model.pose.as_ref().map_or(&self.rest_pose, |p| &p.1),
                &[],
            );
            let mut current = None;
            for p in &model.primitives {
                let Some(material) = model.materials.get(p.material) else {
                    continue;
                };
                let cull = Cull::of(material.double_sided, mirrored);
                if current != Some(cull) {
                    pass.set_pipeline(&self.surface[cull.index()]);
                    current = Some(cull);
                }
                let bind = live_binds
                    .and_then(|live| live.bind(p, &model.materials))
                    .unwrap_or(&material.bind);
                pass.set_bind_group(1, bind, &[]);
                pass.set_bind_group(2, model.pose_for(p, &self.rest_pose), &[]);
                p.bind_vertices(&mut pass);
                pass.set_index_buffer(p.indices.slice(..), p.index_format);
                pass.draw_indexed(0..p.index_count, 0, 0..1);
            }
        }
        if let Some(own) = own {
            gpu.submit_work(own);
        }
        for target in targets {
            target.mark_changed();
        }
        Ok(())
    }

    /// The depth a surface buffer's models test against, kept between
    /// [`Self::clear_surface`] and the draws after it; made again for another size.
    fn surface_depth_view(&mut self, gpu: &Gpu, width: u32, height: u32) -> wgpu::TextureView {
        if let Some((w, h, view, used)) = &mut self.surface_depth
            && (*w, *h) == (width, height)
        {
            *used = self.now;
            return view.clone();
        }
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-model-surface-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.surface_depth = Some((width, height, view.clone(), self.now));
        view
    }

    /// Sets the samples a model's layer is drawn with from now on: the most
    /// no more than `samples` this device takes, 1 drawing it without anti-aliasing.
    /// Returns the count it draws with.
    ///
    /// The multisampled targets of the count before stay until the tick ends
    /// ([`Self::trim`]), and go then only if the count set at its end is another: a
    /// passing change, such as a probe's capture drawing its faces single-sampled in the
    /// middle of a frame drawn at 4x, keeps them. Letting them go at once made every
    /// frame with a capture make the scene pass's multisampled targets, and its surface
    /// buffer's, again.
    pub(crate) fn set_samples(&mut self, gpu: &Gpu, samples: u32) -> u32 {
        self.samples = msaa::supported(gpu, samples);
        self.samples
    }

    /// Sets the part of its target, `[x0, y0, x1, y1]` in texels, each shared scene pass
    /// from now on draws into, cut to the target; `None` draws all of it. The rest of the
    /// target is cleared as before and drawn nothing, so a pass whose reader looks at no
    /// texel outside the part costs only the part's fragments. Returns the one it
    /// replaces.
    pub(crate) fn set_clip(&mut self, clip: Option<[u32; 4]>) -> Option<[u32; 4]> {
        std::mem::replace(&mut self.clip, clip)
    }

    /// Sets the post-process anti-aliasing models are smoothed with from now on.
    ///
    /// Setting another pass keeps what the temporal pass holds (its histories, its
    /// motion buffer and the models' transforms), so a passing change, such as a
    /// probe's capture turning it off while it draws, doesn't start the histories
    /// again; [`Self::trim`] lets them go once no pass has used them for a while, and
    /// a history a target skipped frames of starts again.
    pub(crate) fn set_post_antialiasing(&mut self, post: PostAntialiasing) {
        self.post = post;
    }

    /// How many temporal passes started their history again, for tests.
    #[cfg(test)]
    pub(crate) fn temporal_restarts(&self) -> u64 {
        self.smoothing.restarts
    }

    /// How many temporal-pass models moved since their pass before, for tests.
    #[cfg(test)]
    pub(crate) fn temporal_models_moving(&self) -> usize {
        self.motion
            .values()
            .filter(|kept| kept.now != kept.prev)
            .count()
    }

    /// How many temporal-pass models were not drawn on their target's pass before, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn temporal_models_unseen(&self) -> usize {
        self.motion.values().filter(|kept| kept.unseen).count()
    }

    /// The post-process anti-aliasing [`Self::set_post_antialiasing`] last set.
    pub(crate) fn post_antialiasing(&self) -> PostAntialiasing {
        self.post
    }

    /// Smooths `target`, a layer a single-sampled shared scene pass just drew, in place
    /// with the post-process anti-aliasing set. Nothing when it is off.
    pub(crate) fn smooth_shared(&mut self, gpu: &Gpu, target: &Image) {
        let Some(view) = target.target() else {
            return;
        };
        if self.post != PostAntialiasing::Fxaa {
            return;
        }
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-smooth");
        self.smoothing
            .record_in_place(gpu, &mut encoder, self.post, (target.texture(), view));
        gpu.submit_work(encoder);
        drop(submitting);
        target.mark_changed();
    }

    /// What a shared scene pass into a target of `size` drawn for the temporal pass needs:
    /// its motion buffer, cleared, this frame's jitter and the pass's frame.
    pub(crate) fn begin_temporal(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        key: u64,
    ) -> (wgpu::TextureView, [f32; 2], u64) {
        const FORGET_AFTER: u64 = 600;
        self.temporal_tick += 1;
        let pass = self.temporal_tick;
        if self.target_ticks.len() > 64 {
            self.target_ticks
                .retain(|_, kept| kept.seen + FORGET_AFTER > pass);
        }
        let now = self.now;
        let kept = self.target_ticks.entry(key).or_insert(TargetTicks {
            count: 0,
            seen: pass,
            drawn: now,
        });
        // Skipped compositor ticks (the scene hidden, or the pass off a while) are a
        // gap: the count skips one, so nothing before it reads as the frame before.
        kept.count += if now > kept.drawn + 1 { 2 } else { 1 };
        kept.seen = pass;
        kept.drawn = now;
        let tick = kept.count;
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-velocity-clear");
        let velocity = self.smoothing.velocity(gpu, &mut encoder, size);
        gpu.submit_work(encoder);
        drop(submitting);
        (velocity, smooth::jitter(tick), tick)
    }

    /// Runs the temporal pass over `target`, which a shared scene pass just drew with
    /// `velocity` beside it, with the history kept under `key`, on the
    /// target's pass `tick`.
    pub(crate) fn end_temporal(
        &mut self,
        gpu: &Gpu,
        target: &Image,
        (velocity, key, tick): (&wgpu::TextureView, u64, u64),
    ) {
        let (Some(view), PostAntialiasing::Temporal { history }) = (target.target(), self.post)
        else {
            return;
        };
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-model-taa");
        self.smoothing.record_temporal(
            gpu,
            &mut encoder,
            (target.texture(), view),
            (velocity, (key, tick), f32::from(history) / 100.0),
        );
        gpu.submit_work(encoder);
        drop(submitting);
        target.mark_changed();
    }

    /// Advances the tick what this keeps is stamped with to `now`, and lets go of the
    /// depth buffers, multisampled targets, surface depth, faded items' depth copy and
    /// frame bind group (with
    /// the shadow maps and pictures it holds) no draw has used for more than `idle`
    /// ticks: a pass turned off, a model removed or a size no longer drawn frees its
    /// memory within a bounded time rather than when something else pushes it out.
    pub(crate) fn trim(&mut self, now: u64, idle: u64) {
        self.now = now;
        let fresh = |used: u64| now.saturating_sub(used) <= idle;
        self.depth.retain(|(.., used)| fresh(*used));
        self.depth_test.retain(|(.., used)| fresh(*used));
        if self
            .surface_depth
            .as_ref()
            .is_some_and(|(.., used)| !fresh(*used))
        {
            self.surface_depth = None;
        }
        if self
            .faded_depth
            .as_ref()
            .is_some_and(|(_, used)| !fresh(*used))
        {
            self.faded_depth = None;
        }
        if self
            .shadow_bind
            .as_ref()
            .is_some_and(|(.., used)| !fresh(*used))
        {
            self.shadow_bind = None;
        }
        self.msaa.trim(now, idle, self.samples);
        self.smoothing.trim(now, idle);
    }

    /// The bytes of the depth buffers (a faded item's copy of the scene depth among
    /// them) and multisampled targets kept, and whether a
    /// surface depth and a frame bind group are, for tests and the GPU memory log.
    pub(crate) fn held(&self) -> (u64, bool, bool) {
        let depth: u64 = self
            .depth
            .iter()
            .map(|(w, h, ..)| u64::from(*w) * u64::from(*h) * texel_bytes(DEPTH_FORMAT))
            .sum();
        let tested: u64 = self
            .depth_test
            .iter()
            .map(|(w, h, ..)| u64::from(*w) * u64::from(*h) * texel_bytes(DEPTH_TEST_FORMAT))
            .sum();
        let faded: u64 = self.faded_depth.as_ref().map_or(0, |(view, _)| {
            let kept = view.texture();
            u64::from(kept.width())
                * u64::from(kept.height())
                * u64::from(kept.sample_count())
                * texel_bytes(kept.format())
        });
        (
            depth + tested + faded + self.msaa.held_bytes() + self.smoothing.held_bytes(),
            self.surface_depth.is_some(),
            self.shadow_bind.is_some(),
        )
    }

    /// How many sets of multisampled targets are kept, and how many hold a surface
    /// buffer's, for tests.
    #[cfg(test)]
    pub(crate) fn held_msaa(&self) -> (usize, usize) {
        self.msaa.held()
    }

    /// The samples a model's layer is drawn with, as [`Self::set_samples`] last set it.
    pub(crate) fn samples(&self) -> u32 {
        self.samples
    }

    /// Makes the layer's pipelines, and the in-pass sky's, at the sample count set and at
    /// one sample, which a GPU short of time draws with, ahead of the first
    /// draw that needs them. Every [`Cull`]'s set is made here, not only the back-culled
    /// one the layer opens with: a double-sided material or a mirrored model (one the
    /// floor mirror draws) takes the others, and its first draw would otherwise compile
    /// them on the drawing thread. The sets not made yet are made side by side, one
    /// thread each, so warming takes about as long as one set does where the GPU's driver
    /// compiles on as many threads.
    pub(crate) fn warm(&mut self, gpu: &Gpu) {
        let counts = [1, self.samples];
        for samples in counts {
            if !self.layer.iter().any(|(n, _)| *n == samples) {
                self.layer
                    .push((samples, [const { OnceLock::new() }; Cull::COUNT]));
            }
        }
        let (shader, layout) = (&self.shader, &self.layout);
        std::thread::scope(|scope| {
            for (samples, sets) in &self.layer {
                if !counts.contains(samples) {
                    continue;
                }
                for cull in Cull::ALL {
                    let set = &sets[cull.index()];
                    if set.get().is_none() {
                        scope.spawn(move || {
                            set.get_or_init(|| {
                                layer_pipelines_culled(gpu, (shader, layout), *samples, cull)
                            });
                        });
                    }
                }
            }
        });
        // The in-pass sky's, so its first frame doesn't wait on a compile.
        self.sky_fill.pipeline(gpu, (1, false));
        self.sky_fill.pipeline(gpu, (self.samples, false));
    }

    /// Where [`Self::layer`] holds the pipelines drawn with `samples`, made first if
    /// they aren't yet.
    fn pipelines_at(&mut self, gpu: &Gpu, samples: u32) -> usize {
        if let Some(at) = self.layer.iter().position(|(n, _)| *n == samples) {
            return at;
        }
        let made = layer_pipelines(gpu, (&self.shader, &self.layout), samples);
        self.layer.push((samples, made));
        self.layer.len() - 1
    }

    /// The depth a faded item of a shared pass draws over ([`SharedStep::Faded`]), of
    /// `scene`'s size, samples and format, which the pass copies `scene` into.
    fn faded_depth(&mut self, gpu: &Gpu, scene: &wgpu::Texture) -> wgpu::TextureView {
        if let Some((view, used)) = self.faded_depth.as_mut().filter(|(view, _)| {
            let kept = view.texture();
            kept.size() == scene.size()
                && kept.sample_count() == scene.sample_count()
                && kept.format() == scene.format()
        }) {
            *used = self.now;
            return view.clone();
        }
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-model-faded-depth"),
            size: scene.size(),
            mip_level_count: 1,
            sample_count: scene.sample_count(),
            dimension: wgpu::TextureDimension::D2,
            format: scene.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.faded_depth = Some((view.clone(), self.now));
        view
    }

    /// The depth buffer [`Self::draw_depths`] tests against at `width` × `height`, made
    /// if none of that size is kept. The two sizes used last are kept, as
    /// [`Self::depth_view`] keeps its: a shadow map's and the canvas's.
    fn depth_test_view(&mut self, gpu: &Gpu, width: u32, height: u32) -> wgpu::TextureView {
        if let Some(at) = self
            .depth_test
            .iter()
            .position(|(w, h, ..)| (*w, *h) == (width, height))
        {
            self.depth_test[..=at].rotate_right(1);
            self.depth_test[0].3 = self.now;
            return self.depth_test[0].2.clone();
        }
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-model-view-depth-test"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_TEST_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth_test
            .insert(0, (width, height, view.clone(), self.now));
        self.depth_test.truncate(2);
        view
    }

    fn depth_view(&mut self, gpu: &Gpu, width: u32, height: u32) -> wgpu::TextureView {
        if let Some(at) = self
            .depth
            .iter()
            .position(|(w, h, ..)| (*w, *h) == (width, height))
        {
            // The latest used is kept first.
            self.depth[..=at].rotate_right(1);
            self.depth[0].3 = self.now;
            return self.depth[0].2.clone();
        }
        // A pass's attachments must all be one size, so a layer of another size makes a
        // new one (a canvas resize, or a second canvas through the same compositor).
        // The two sizes used last are kept: a model drawn with fewer pixels than its
        // canvas alternates, every frame, with what is drawn at the canvas's.
        let (w, h) = (width, height);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-model-depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            // Read for the model's view depth ([`Self::record_view_depth`]).
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth.truncate(KEPT_DEPTHS - 1);
        self.depth.insert(0, (w, h, view.clone(), self.now));
        view
    }
}

/// Bytes of one texel of `format`, for counting what is kept.
fn texel_bytes(format: wgpu::TextureFormat) -> u64 {
    match format {
        wgpu::TextureFormat::Depth32Float => 4,
        format => u64::from(format.block_copy_size(None).unwrap_or(4)),
    }
}

/// `region` of a layer `from` pixels in size, as the texels it covers of one `to` pixels
/// in size that shows the same picture: itself when the two are one size, else grown to
/// whole texels and kept inside `to`.
fn spread(region: Region, from: (u32, u32), to: (u32, u32)) -> Region {
    if from == to || from.0 == 0 || from.1 == 0 {
        return region;
    }
    let low = |at: u32, from: u32, to: u32| {
        (u64::from(at) * u64::from(to) / u64::from(from)).min(u64::from(to)) as u32
    };
    let high = |at: u32, from: u32, to: u32| {
        (u64::from(at) * u64::from(to))
            .div_ceil(u64::from(from))
            .min(u64::from(to)) as u32
    };
    let x = low(region.x, from.0, to.0);
    let y = low(region.y, from.1, to.1);
    Region {
        x,
        y,
        width: high(region.x.saturating_add(region.width), from.0, to.0).saturating_sub(x),
        height: high(region.y.saturating_add(region.height), from.1, to.1).saturating_sub(y),
    }
}

/// The canvas a model drawn into `target` is placed on: the target's extent
/// ([`Image::extent`]), which is its size in pixels unless it stands for a larger canvas.
pub(crate) fn canvas_of(target: &Image) -> Canvas {
    let (width, height) = target.extent();
    Canvas { width, height }
}

/// Which faces a model pipeline culls. A one-sided material's back faces are culled by
/// the pipeline, not discarded by the shader, so they are never rasterized; which
/// face is the back one turns over when the model is drawn mirrored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cull {
    /// A one-sided material drawn as it is.
    Back,
    /// A one-sided material drawn mirrored: its back faces wind as front ones.
    Front,
    /// A double-sided material: both faces drawn.
    None,
}

impl Cull {
    const COUNT: usize = 3;
    const ALL: [Self; Self::COUNT] = [Self::Back, Self::Front, Self::None];

    /// The faces culled for a material `double_sided` or not, in a draw `mirrored` or
    /// not: what the shader's `facing` test kept before (`frame.params.y`).
    fn of(double_sided: bool, mirrored: bool) -> Self {
        match (double_sided, mirrored) {
            (true, _) => Self::None,
            (false, false) => Self::Back,
            (false, true) => Self::Front,
        }
    }

    /// The culls a primitive draws with, in order. A double-sided material drawn
    /// `in_layers` (a blended one, source-over) draws its back faces, then its front
    /// faces, so a closed glass shell shows its far side behind its near side whatever
    /// order its triangles are in; anything else draws once, as
    /// [`Self::of`] says.
    fn passes(double_sided: bool, mirrored: bool, in_layers: bool) -> ([Self; 2], usize) {
        if double_sided && in_layers {
            ([Self::of(false, !mirrored), Self::of(false, mirrored)], 2)
        } else {
            ([Self::of(double_sided, mirrored), Self::None], 1)
        }
    }

    /// Its index in [`Self::ALL`], and so in the pipelines made for each.
    fn index(self) -> usize {
        self as usize
    }

    fn face(self) -> Option<wgpu::Face> {
        match self {
            Self::Back => Some(wgpu::Face::Back),
            Self::Front => Some(wgpu::Face::Front),
            Self::None => None,
        }
    }
}

/// The model pipelines that draw a layer and its surface at once, and the merge of that
/// surface into its scene's surface buffer.
struct WithSurface {
    merge: (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    /// The buffer's depth from its own normals, after a shared scene pass wrote it
    /// (`fs_depth`).
    seed: wgpu::RenderPipeline,
}

/// The layer's pipelines at one sample count: the opaque primitives' depth, drawn
/// before their shading, their shading where the prepass left their depth, and the
/// blended ones; on their own, and with a surface buffer beside the layer.
struct LayerPipelines {
    plain: [wgpu::RenderPipeline; 3],
    surface: [wgpu::RenderPipeline; 3],
    /// Transparent primitives composited additively, depth tested and not written.
    /// The plain blended pipeline is source-over.
    additive: wgpu::RenderPipeline,
    /// [`Self::additive`] in a shared pass that writes a surface buffer, whose three
    /// targets it leaves as they are.
    additive_surface: wgpu::RenderPipeline,
    /// The depth prepass of a shared pass a temporal pass reads, which writes the motion
    /// buffer (`fs_velocity`, `Rg16Float`) as its only target.
    prepass_velocity: wgpu::RenderPipeline,
    /// A faded item's shading in a shared pass, after its own prepass;
    /// and beside a surface buffer, whose targets it leaves as they are.
    faded: wgpu::RenderPipeline,
    faded_surface: wgpu::RenderPipeline,
    /// The prepass, beside a surface buffer and writing the motion buffer, for a
    /// [`GpuPrimitive::lean`] primitive: from its positions alone.
    lean_prepass: [wgpu::RenderPipeline; 3],
}

/// The layer's pipelines drawn with `samples`, of the model shader and its
/// pipeline layout: the back-culled set made now, the other [`Cull`]s' left to
/// [`RolePipelines::get`].
fn layer_pipelines(
    gpu: &Gpu,
    (shader, layout): (&wgpu::ShaderModule, &wgpu::PipelineLayout),
    samples: u32,
) -> [OnceLock<LayerPipelines>; Cull::COUNT] {
    let sets = [const { OnceLock::new() }; Cull::COUNT];
    let back = Cull::of(false, false);
    sets[back.index()].get_or_init(|| layer_pipelines_culled(gpu, (shader, layout), samples, back));
    sets
}

/// Which of a [`LayerPipelines`]' pipelines a role draws with.
#[derive(Clone, Copy)]
enum Pick {
    /// `plain[at]`: the prepass (0), the opaque shading (1) or the blended draw (2).
    Plain(usize),
    /// `surface[at]`, as [`Self::Plain`] beside a surface buffer.
    Surface(usize),
    Additive,
    AdditiveSurface,
    PrepassVelocity,
    Faded,
    FadedSurface,
}

impl Pick {
    /// Its pipeline in `set`, for a primitive that is `lean` or not.
    fn of(self, set: &LayerPipelines, lean: bool) -> &wgpu::RenderPipeline {
        match self {
            Self::Plain(0) if lean => &set.lean_prepass[0],
            Self::Surface(0) if lean => &set.lean_prepass[1],
            Self::PrepassVelocity if lean => &set.lean_prepass[2],
            Self::Plain(at) => &set.plain[at],
            Self::Surface(at) => &set.surface[at],
            Self::Additive => &set.additive,
            Self::AdditiveSurface => &set.additive_surface,
            Self::PrepassVelocity => &set.prepass_velocity,
            Self::Faded => &set.faded,
            Self::FadedSurface => &set.faded_surface,
        }
    }
}

/// One role's pipeline for each [`Cull`] at a sample count: a primitive draws with its
/// material's, and a [`Cull`] no draw has needed yet has its set made then.
struct RolePipelines<'a> {
    sets: &'a [OnceLock<LayerPipelines>; Cull::COUNT],
    make: &'a dyn Fn(Cull) -> LayerPipelines,
    pick: Pick,
}

impl<'a> RolePipelines<'a> {
    /// Its pipeline for `p`'s material's `cull`.
    fn get(&self, cull: Cull, p: &GpuPrimitive) -> &'a wgpu::RenderPipeline {
        let set = self.sets[cull.index()].get_or_init(|| (self.make)(cull));
        self.pick.of(set, p.lean)
    }
}

/// [`layer_pipelines`] for one [`Cull`].
fn layer_pipelines_culled(
    gpu: &Gpu,
    (shader, layout): (&wgpu::ShaderModule, &wgpu::PipelineLayout),
    samples: u32,
    cull: Cull,
) -> LayerPipelines {
    let device = &gpu.device;
    // The opaque primitives draw twice: their depth first (`fs_prepass`), then their
    // shading where it is equal, which writes no depth; blended ones test it.
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Prepass,
        Opaque,
        Blended,
        Additive,
        /// A faded item's shading where its own prepass left its depth, source-over:
        /// the opaque shading's test, the blended one's blend.
        Faded,
    }
    // How the prepass and the shading after it draw a cutout edge (`cutout_edge` in
    // `model.wgsl`): by coverage when multisampled, else hashed.
    let soft_cut = [("cutout_edge", if samples > 1 { 1.0 } else { 2.0 })];
    // With `surface`, the pass also has a surface buffer's three targets, which only
    // the opaque shading writes (`fs_with_surface`).
    // With `lean`, from a lean primitive's positions alone (`vs_position`).
    let pipeline = |kind: Kind, surface: bool, velocity: bool, lean: bool| {
        let beside = surface_formats(gpu).map(|format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: if kind == Kind::Opaque {
                    wgpu::ColorWrites::ALL
                } else {
                    wgpu::ColorWrites::empty()
                },
            })
        });
        let blend = match kind {
            Kind::Prepass => None,
            Kind::Additive => Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                // Coverage stays whatever is already there. An additive fragment must
                // not turn a transparent texel opaque, or paint a rectangle of coverage
                // over the ship for a scene bloom to read.
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            Kind::Opaque | Kind::Blended | Kind::Faded => {
                Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)
            }
        };
        let targets = [
            Some(wgpu::ColorTargetState {
                format: LAYER_FORMAT,
                blend,
                write_mask: if kind == Kind::Prepass {
                    wgpu::ColorWrites::empty()
                } else {
                    wgpu::ColorWrites::ALL
                },
            }),
            beside[0].clone(),
            beside[1].clone(),
            beside[2].clone(),
        ];
        let velocity_target = [Some(wgpu::ColorTargetState {
            format: VELOCITY_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let desc = wgpu::RenderPipelineDescriptor {
            label: Some(match (kind, surface) {
                _ if velocity && lean => "jstream-render-model-prepass-velocity-lean",
                _ if velocity => "jstream-render-model-prepass-velocity",
                (Kind::Prepass, false) if lean => "jstream-render-model-prepass-lean",
                (Kind::Prepass, true) if lean => "jstream-render-model-prepass-surface-lean",
                (Kind::Prepass, false) => "jstream-render-model-prepass",
                (Kind::Opaque, false) => "jstream-render-model-opaque",
                (Kind::Blended, false) => "jstream-render-model-blended",
                (Kind::Additive, false) => "jstream-render-model-additive",
                (Kind::Additive, true) => "jstream-render-model-additive-surface",
                (Kind::Prepass, true) => "jstream-render-model-prepass-surface",
                (Kind::Opaque, true) => "jstream-render-model-opaque-surface",
                (Kind::Blended, true) => "jstream-render-model-blended-surface",
                (Kind::Faded, false) => "jstream-render-model-faded",
                (Kind::Faded, true) => "jstream-render-model-faded-surface",
            }),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(if lean { "vs_position" } else { "vs" }),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: if lean {
                    &POSITION_LAYOUT[..]
                } else {
                    &VERTEX_LAYOUTS[..]
                },
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // A front face winds clockwise on the y-down canvas, which is
                // clockwise in clip space too. Which face is culled is the draw's
                // choice ([`Cull::of`]), since a mirrored placement swaps them.
                front_face: wgpu::FrontFace::Cw,
                cull_mode: cull.face(),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(kind == Kind::Prepass),
                depth_compare: Some(if matches!(kind, Kind::Opaque | Kind::Faded) {
                    wgpu::CompareFunction::Equal
                } else {
                    wgpu::CompareFunction::Greater
                }),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                // A cutout edge's alpha becomes the samples it covers;
                // an opaque fragment's alpha is 1, covering them all.
                alpha_to_coverage_enabled: samples > 1 && kind == Kind::Prepass && !velocity,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(match kind {
                    Kind::Prepass if velocity => "fs_velocity",
                    Kind::Prepass => "fs_prepass",
                    Kind::Opaque if surface => "fs_with_surface",
                    Kind::Additive => "fs",
                    _ => "fs",
                }),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: if matches!(kind, Kind::Prepass | Kind::Opaque | Kind::Faded) {
                        &soft_cut
                    } else {
                        &[]
                    },
                    ..Default::default()
                },
                // The prepass draws in the colour pass, so it has its target, and
                // writes none of it.
                targets: if velocity {
                    &velocity_target[..]
                } else if surface {
                    &targets[..]
                } else {
                    &targets[..1]
                },
            }),
            multiview_mask: None,
            cache: None,
        };
        gpu.built.render(device, SOURCE, &(), &desc)
    };
    LayerPipelines {
        plain: [
            pipeline(Kind::Prepass, false, false, false),
            pipeline(Kind::Opaque, false, false, false),
            pipeline(Kind::Blended, false, false, false),
        ],
        surface: [
            pipeline(Kind::Prepass, true, false, false),
            pipeline(Kind::Opaque, true, false, false),
            pipeline(Kind::Blended, true, false, false),
        ],
        additive: pipeline(Kind::Additive, false, false, false),
        additive_surface: pipeline(Kind::Additive, true, false, false),
        prepass_velocity: pipeline(Kind::Prepass, false, true, false),
        faded: pipeline(Kind::Faded, false, false, false),
        faded_surface: pipeline(Kind::Faded, true, false, false),
        lean_prepass: [
            pipeline(Kind::Prepass, false, false, true),
            pipeline(Kind::Prepass, true, false, true),
            pipeline(Kind::Prepass, false, true, true),
        ],
    }
}

/// The pipeline of `surface_merge.wgsl` and the layout of its three layers, and its
/// depth-only seed (`fs_depth`).
fn merge_pipeline(
    gpu: &Gpu,
) -> (
    (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    wgpu::RenderPipeline,
) {
    const SOURCE: &str = include_str!("surface_merge.wgsl");
    let device = &gpu.device;
    let entry = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("jstream-render-model-surface-merge"),
        entries: &[entry(0), entry(1), entry(2)],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("jstream-render-model-surface-merge"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("jstream-render-model-surface-merge"),
        source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
    });
    let plain = surface_formats(gpu).map(|format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    });
    let desc = wgpu::RenderPipelineDescriptor {
        label: Some("jstream-render-model-surface-merge"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &plain,
        }),
        multiview_mask: None,
        cache: None,
    };
    let pipeline = gpu.built.render(device, SOURCE, &(), &desc);
    let seed = wgpu::RenderPipelineDescriptor {
        label: Some("jstream-render-model-surface-seed"),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_depth"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[],
        }),
        ..desc
    };
    let seed = gpu.built.render(device, SOURCE, &(), &seed);
    ((layout, pipeline), seed)
}

/// A live texture's whole picture as a model reads it: its texture and its view.
pub(crate) type LiveView<'a> = Option<(&'a wgpu::Texture, &'a wgpu::TextureView)>;

/// Which part of a model a shared scene pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SharePhase {
    /// Opaque depth only, before any model is shaded.
    Prepass,
    /// Opaque shading, where the prepass left this model's depth.
    Shade,
    /// Transparent primitives, depth tested and not written.
    Transparent,
    /// The sky backdrop, where no opaque model covers a sample.
    Sky,
    /// A faded item drawn as one picture, a render pass each.
    Faded,
}

/// What a shared scene pass draws into: the scene's colour and depth, shared
/// by its models rather than a layer each.
#[derive(Clone, Copy)]
pub(crate) struct SharedPass<'a> {
    /// The layer the pass draws into, or resolves into when multisampled.
    pub(crate) target: &'a Image,
    /// The scene depth, cleared by the pass's first render pass.
    pub(crate) depth: &'a wgpu::TextureView,
    /// Whether the pass clears its colour first rather than drawing over it.
    pub(crate) clear_color: bool,
    /// Whether the pass's first render pass clears `depth`. A pass of transparent steps
    /// drawn between cards keeps the depth the opaque steps left.
    pub(crate) clear_depth: bool,
    /// The scene's surface buffer, which the pass writes as it shades the opaque
    /// primitives: cleared with the depth.
    pub(crate) surface: Option<[&'a wgpu::TextureView; 3]>,
    /// The multisampled colour the pass draws into in place of the target, resolved
    /// into the target after it, and its samples. `None` draws into the
    /// target single-sampled.
    pub(crate) multi: Option<(&'a wgpu::TextureView, u32)>,
    /// The temporal pass this shared pass is drawn for: the frame's jitter,
    /// the motion buffer the prepass writes, and the target's own pass count.
    pub(crate) temporal: Option<([f32; 2], &'a wgpu::TextureView, u64)>,
    /// The sky backdrop's layers, bottom first, each the target's size: drawn by a
    /// [`SharedStep::Sky`] where no opaque model covers a sample.
    pub(crate) sky: &'a [wgpu::TextureView],
}

/// A model of a shared scene pass, made ready once for all its steps
/// ([`ModelRuntime::prepare_shared`]).
pub(crate) struct SharedPrepared<'a> {
    model: &'a Uploaded,
    /// Its upload, which two items showing one model share.
    identity: usize,
    drives: &'a [MaterialDrive<'a>],
    /// Its frame uniform's values.
    frame: Vec<f32>,
    frame_bind: wgpu::BindGroup,
    live_binds: Option<Arc<LiveSet>>,
    /// What it writes into its materials ([`written_materials`]).
    written: u64,
    /// Its transparent primitives draw with the additive pipeline.
    additive: bool,
    /// Its clip transform, which leaves out the primitives it can't show.
    clip: [[f32; 4]; 4],
    /// Drawn mirrored: its one-sided materials cull front faces ([`Cull::of`]).
    mirrored: bool,
    /// Its transparent primitives with how far in front of the camera their centres
    /// are, along its axis: every primitive when the whole item is transparent, unless
    /// it is `faded`.
    pub(crate) transparent: Vec<(f64, usize)>,
    /// For an item faded as one picture ([`SharedStep::Faded`]), how far in front of
    /// the camera its centre is, which its step sorts by among the transparent ones.
    pub(crate) faded: Option<f64>,
}

/// One step of a shared scene pass: a model, by its place in the pass's prepared
/// models, and which part of it is drawn.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SharedStep<'a> {
    /// Its opaque primitives' depth.
    Prepass(usize),
    /// Its opaque primitives' shading.
    Shade(usize),
    /// These of its primitives, far to near, blended.
    Transparent(usize, &'a [usize]),
    /// A faded item as one picture, in a render pass of its own
    /// over a copy of the scene depth: its opaque primitives' depth, their shading
    /// where that is nearest, faded, then these of its blended primitives, far to near.
    Faded(usize, &'a [usize]),
    /// The pass's sky backdrop ([`SharedPass::sky`]), after every opaque model and
    /// before any transparent one.
    Sky,
}

impl SharedStep<'_> {
    fn model(&self) -> Option<usize> {
        match *self {
            Self::Prepass(model)
            | Self::Shade(model)
            | Self::Transparent(model, _)
            | Self::Faded(model, _) => Some(model),
            Self::Sky => None,
        }
    }

    fn phase(&self) -> SharePhase {
        match self {
            Self::Prepass(_) => SharePhase::Prepass,
            Self::Shade(_) => SharePhase::Shade,
            Self::Transparent(..) => SharePhase::Transparent,
            Self::Faded(..) => SharePhase::Faded,
            Self::Sky => SharePhase::Sky,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The render passes shared scene passes have recorded on this thread.
    pub(crate) static SHARED_RENDER_PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// What a shared pass's model drawn for a temporal pass needs.
#[derive(Clone, Copy)]
struct TemporalStep {
    /// The offset of this frame's samples, in pixels.
    jitter: [f32; 2],
    /// Which model of which pass this is, from frame to frame.
    key: u64,
    /// The target's own pass count: a model's transform moves to "before" when it
    /// changes, and is motion only from the pass just before.
    tick: u64,
}

/// A target's temporal pass counts: its own, the runtime's at its last
/// pass, and the compositor tick of its last pass.
struct TargetTicks {
    count: u64,
    seen: u64,
    drawn: u64,
}

/// A model's clip transform this frame and the one before.
struct Motion {
    /// The target's pass this was drawn on last ([`TemporalStep::tick`]).
    tick: u64,
    /// The runtime's temporal pass count then, to forget it after a while.
    seen: u64,
    now: [[f32; 4]; 4],
    prev: [[f32; 4]; 4],
    /// Not drawn on its target's pass before (new, or left out a while, as a model
    /// off its target is): its texels keep no history.
    unseen: bool,
}

/// What a model not drawn on its target's pass before gives as its transform then:
/// `clip` moved two targets' widths to the right, so each of its texels' history lies
/// off the picture and the temporal pass takes the texel as drawn. No motion
/// would read the history in place, which a still texel keeps most of.
fn unseen(clip: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    clip.map(|column| [column[0] + 4.0 * column[3], column[1], column[2], column[3]])
}

/// `clip` with its samples moved by `jitter` pixels on a target of `size`: every clip
/// position's x and y moved by that many pixels' worth of its w.
fn jittered(clip: [[f32; 4]; 4], jitter: [f32; 2], (width, height): (u32, u32)) -> [[f32; 4]; 4] {
    let dx = 2.0 * jitter[0] / width.max(1) as f32;
    let dy = -2.0 * jitter[1] / height.max(1) as f32;
    clip.map(|column| {
        [
            column[0] + dx * column[3],
            column[1] + dy * column[3],
            column[2],
            column[3],
        ]
    })
}

/// The multisampled targets of a shared scene pass, from
/// [`ModelRuntime::begin_shared_multi`].
pub(crate) struct SharedMulti {
    drawn: Drawn,
    samples: u32,
    size: (u32, u32),
}

impl SharedMulti {
    /// The multisampled colour the steps draw into, kept between them.
    pub(crate) fn colour(&self) -> &wgpu::TextureView {
        &self.drawn.colour
    }

    /// The multisampled scene depth the steps test and write.
    pub(crate) fn depth(&self) -> &wgpu::TextureView {
        &self.drawn.depth
    }

    /// The multisampled surface buffer, when the pass writes one.
    pub(crate) fn surface(&self) -> Option<[&wgpu::TextureView; 3]> {
        self.drawn
            .surface
            .as_ref()
            .map(|(views, _)| [&views[0], &views[1], &views[2]])
    }

    pub(crate) fn samples(&self) -> u32 {
        self.samples
    }
}

/// One model of [`crate::Compositor::draw_models_depth`]: its draw, and whether only its
/// blended primitives add depth (a model the shared pass wrote into the scene depth).
#[derive(Clone, Copy, Debug)]
pub struct ModelDepth<'a> {
    /// The model, placed and posed, seen through the depth's camera.
    pub draw: ModelDraw<'a>,
    /// Only the blended primitives, as [`crate::Compositor::draw_model_blended_depth`].
    pub blended_only: bool,
    /// Which of its see-through fragments the depth keeps.
    pub alpha: DepthAlpha,
}

/// Which see-through fragments a model's depth draw keeps: a fragment's alpha is its
/// blended material's, 1 for an opaque one and for a cutout one past its cutoff.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum DepthAlpha {
    /// Those at half alpha or more: a view depth.
    #[default]
    Half,
    /// Those whose alpha times `opacity` (held to 1), its item's, is above a fixed
    /// per-texel noise: a light's shadow map. The map's filtered lookup then shades
    /// about that fraction of a receiver, so a tinted window and a faded model cast a
    /// partial shadow.
    Hashed {
        /// The item's opacity, 0 to 4.
        opacity: f32,
    },
    /// Every one that shows at all: the view depth of a floor's mirror, so the floor
    /// filter places faint glass in the mirror as it places what is opaque.
    Seen,
}

impl DepthAlpha {
    /// The opacity and the keeping mode a frame uniform passes `fs_depth`:
    /// 0 at half alpha, 1 hashed, 2 wherever it shows.
    fn uniform(self) -> (f32, f32) {
        match self {
            Self::Half => (1.0, 0.0),
            Self::Hashed { opacity } => (opacity.clamp(0.0, 1.0), 1.0),
            Self::Seen => (1.0, 2.0),
        }
    }
}

/// Which of a model's primitives [`ModelRuntime::draw_depth`] draws.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct DepthOf {
    /// Only the primitives of a blended material, else every one.
    pub(crate) blended_only: bool,
    /// Which see-through fragments it keeps.
    pub(crate) alpha: DepthAlpha,
}

impl DepthOf {
    /// Every primitive, a blended one at half alpha or more.
    pub(crate) const ALL: Self = Self {
        blended_only: false,
        alpha: DepthAlpha::Half,
    };
    /// Only the blended primitives, at half alpha or more.
    pub(crate) const BLENDED: Self = Self {
        blended_only: true,
        alpha: DepthAlpha::Half,
    };
}

/// What [`ModelRuntime::draw_as`] draws, and the shared-pass step when this draw is one.
pub(crate) struct DrawMode<'a> {
    pub(crate) how: DrawAs<'a>,
    /// The view depth of the other models of its scene this model's own layer goes
    /// behind, of the layer's size and part of the canvas.
    pub(crate) behind: Option<&'a Image>,
}

/// What [`ModelRuntime::setup`] works out for a draw.
struct Setup<'p> {
    camera: Option<jstream_protocol::CameraView>,
    solid: Solid,
    clip: [[f32; 4]; 4],
    /// Drawn mirrored: a one-sided material's back faces wind as front ones
    /// ([`Cull::of`]).
    mirrored: bool,
    /// The frame textures it reads: shadow maps, sky and probe.
    maps: [Option<&'p Image>; FRAME_TEXTURES],
    /// The mip chains read in place of `maps`' panoramas.
    chains: [Option<&'p (wgpu::Texture, wgpu::TextureView)>; FRAME_TEXTURES],
    /// The frame uniform's values.
    frame: Vec<f32>,
}

/// What [`ModelRuntime::draw_as`] draws.
#[derive(Clone, Copy)]
pub(crate) enum DrawAs<'a> {
    /// The model through its camera, into a layer.
    Layer,
    /// The model through its camera, into a layer, and its surface into these three
    /// layers of the layer's size, cleared first.
    LayerWithSurface([&'a Image; 3]),
    /// A lit card's quad, laid flat over the layer in its texture coordinates.
    InTexture,
    /// What a screen-space reflection reads of it, into these three targets.
    Surface([&'a Image; 3]),
}

/// The views of a surface buffer's three `targets`: layers `owner`'s compositor made, all
/// one size.
fn surface_views<'t>(
    gpu: &Gpu,
    owner: &Owner,
    targets: [&'t Image; 3],
) -> Result<[&'t wgpu::TextureView; 3], RenderError> {
    let size = (targets[0].width(), targets[0].height());
    let formats = surface_formats(gpu);
    // Each in its own layer's format, which the pipelines that write them name.
    let view = |n: usize| {
        let target = targets[n];
        target
            .target()
            .filter(|_| target.owner().is(owner) && (target.width(), target.height()) == size)
            .filter(|_| target.texture().format() == formats[n])
            .ok_or_else(|| RenderError::Invalid {
                what: "layer",
                detail: "a surface target is not a surface layer this compositor made, of one size"
                    .into(),
            })
    };
    Ok([view(0)?, view(1)?, view(2)?])
}

fn placement(err: jstream_protocol::GeometryError) -> RenderError {
    RenderError::Invalid {
        what: "placement",
        detail: err.to_string(),
    }
}

/// A scene's lights in the shader's terms: the model's viewing frame, linear light.
pub(crate) struct SceneLighting {
    pub(crate) ambient: [f32; 3],
    /// Four `vec4` per light, as `model.wgsl`'s `Light`.
    pub(crate) lights: Vec<[f32; 16]>,
    /// For each of `lights`, its index in the lights it was made from.
    pub(crate) sources: Vec<usize>,
    /// Whether an ambient light is among them, at any intensity: it then scales the
    /// environment, which otherwise lights a model on its own.
    pub(crate) has_ambient: bool,
}

impl SceneLighting {
    pub(crate) fn new(lights: &[SceneLight], view: &jstream_protocol::CameraView) -> Self {
        let mut ambient = [0.0f32; 3];
        let mut has_ambient = false;
        let mut packed = Vec::with_capacity(MAX_SCENE_LIGHTS);
        let mut sources = Vec::with_capacity(MAX_SCENE_LIGHTS);
        // Slots taken by the shading lights so far, lit or not.
        let mut slots = 0;
        for (source, light) in lights.iter().enumerate() {
            let positive = |v: f32| v.is_finite() && v > 0.0;
            // An ambient light scales the environment even faded out to nothing.
            has_ambient |= light.kind == LightKind::Ambient;
            if light.kind != LightKind::Ambient {
                // Every shading light takes one of the 8 in order, lit or not, so fading
                // one of them out never switches a ninth on.
                slots += 1;
                if slots > MAX_SCENE_LIGHTS {
                    continue;
                }
            }
            // Unlit, or a value no settings check would let through: lights nothing.
            let placed = light.kind == LightKind::Directional
                || light.kind == LightKind::Ambient
                || light.position.iter().all(|c| c.is_finite());
            if !positive(light.intensity)
                || !placed
                || !light.cone_deg.is_finite()
                || !light.softness.is_finite()
                || !light.range_px.is_finite()
            {
                continue;
            }
            let [r, g, b, _] = crate::color::premultiplied_linear(Color {
                a: 1.0,
                ..light.color
            });
            let radiance = [r, g, b].map(|c| c * light.intensity);
            if light.kind == LightKind::Ambient {
                for (sum, c) in ambient.iter_mut().zip(radiance) {
                    *sum += c;
                }
                continue;
            }
            let aim = view.direction_in_view(light.aim);
            let length = aim.iter().map(|c| c * c).sum::<f64>().sqrt();
            let needs_aim = light.kind != LightKind::Point;
            if needs_aim && !(length > 0.0 && length.is_finite()) {
                continue;
            }
            let aim = if length > 0.0 {
                aim.map(|c| (c / length) as f32)
            } else {
                [0.0, 0.0, -1.0]
            };
            let at = view.in_view(light.position).map(|c| c as f32);
            let kind = match light.kind {
                LightKind::Point => 0.0,
                LightKind::Spot => 1.0,
                _ => 2.0,
            };
            let half = (light.cone_deg.clamp(1.0, 170.0) * 0.5).to_radians();
            let softness = light.softness.clamp(0.0, 1.0);
            let outer = half.cos();
            let inner = (half * (1.0 - softness)).cos();
            sources.push(source);
            packed.push([
                at[0],
                at[1],
                at[2],
                kind,
                aim[0],
                aim[1],
                aim[2],
                light.range_px.max(0.0),
                radiance[0],
                radiance[1],
                radiance[2],
                0.0,
                outer,
                inner,
                0.0,
                0.0,
            ]);
        }
        Self {
            ambient,
            lights: packed,
            sources,
            has_ambient,
        }
    }
}

/// The frame bind group over `frame`, the two shadow maps' views, the environment
/// picture's, `sampler`, the reflection probe's picture's and `shadow_sampler`.
fn frame_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    (frame, sampler, shadow_sampler): (&wgpu::Buffer, &wgpu::Sampler, &wgpu::Sampler),
    textures: [&wgpu::TextureView; FRAME_TEXTURES],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("jstream-render-model-frame"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: frame,
                    offset: 0,
                    size: wgpu::BufferSize::new(FRAME_BYTES),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(textures[0]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(textures[1]),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(textures[2]),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(textures[3]),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
        ],
    })
}

/// A shadow map's view in the shader's terms (`model.wgsl`'s `Shadow`): the light's
/// position and axes in `view`'s viewing frame, with the packed light it shadows, its
/// focal length, its principal point and its filter radius in map pixels; `None` when
/// its light isn't packed or its camera can't be seen.
pub(crate) fn shadow_view(
    shadow: &ShadowMap<'_>,
    lighting: &SceneLighting,
    view: &jstream_protocol::CameraView,
) -> Option<[f32; 16]> {
    let slot = lighting.sources.iter().position(|&s| s == shadow.light)?;
    let size = (shadow.image.width(), shadow.image.height());
    let seen = shadow
        .camera
        .view(Canvas {
            width: size.0,
            height: size.1,
        })
        .ok()?;
    let at = view.in_view(seen.position()).map(|c| c as f32);
    let [right, down, forward] = seen
        .axes()
        .map(|axis| view.direction_in_view(axis).map(|c| c as f32));
    // The map is square: one principal coordinate serves both axes.
    let [cx, _] = seen.principal();
    // A hard edge still filters over a pixel; the softest over 12.
    let radius = 0.75 + 11.25 * shadow.softness.clamp(0.0, 1.0);
    Some([
        at[0],
        at[1],
        at[2],
        slot as f32,
        right[0],
        right[1],
        right[2],
        seen.focal_px(),
        down[0],
        down[1],
        down[2],
        cx,
        forward[0],
        forward[1],
        forward[2],
        radius,
    ])
}

/// An environment in the shader's terms (`model.wgsl`'s `Environment`): its colours as
/// linear light times its intensity, its turn, how its picture stores alpha (-1 for
/// none), whether the scene has an ambient light, and the camera's axes, which take the
/// viewing frame back to the scene's space.
pub(crate) fn environment_values(
    environment: &Environment<'_>,
    image: Option<&Image>,
    lighting: &SceneLighting,
    view: &jstream_protocol::CameraView,
) -> [f32; 24] {
    let intensity = if environment.intensity.is_finite() {
        environment.intensity.max(0.0)
    } else {
        0.0
    };
    let linear = |color: Color| {
        let [r, g, b, _] = crate::color::premultiplied_linear(Color { a: 1.0, ..color });
        [r, g, b].map(|c| c * intensity)
    };
    let [sky, horizon, ground] =
        [environment.sky, environment.horizon, environment.ground].map(linear);
    let [right, down, forward] = environment.sky_axes(view.axes());
    [
        sky[0],
        sky[1],
        sky[2],
        1.0,
        horizon[0],
        horizon[1],
        horizon[2],
        0.0,
        ground[0],
        ground[1],
        ground[2],
        image.map_or(-1.0, |image| image.alpha().shader_mode()),
        right[0],
        right[1],
        right[2],
        if lighting.has_ambient { 1.0 } else { 0.0 },
        down[0],
        down[1],
        down[2],
        intensity,
        forward[0],
        forward[1],
        forward[2],
        0.0,
    ]
}

/// The environment uniform for a model's `reflection`: no
/// gradient, the picture at intensity 1 and no turn, its panorama about the camera's
/// axes in a 3D scene, about the viewing frame (x right, y down, looking along -z) in a
/// 2D one. Ambient light scales it only for a model lit by a scene that has some.
fn reflection_values(
    image: &Image,
    lighting: Option<&SceneLighting>,
    view: Option<&jstream_protocol::CameraView>,
) -> [f32; 24] {
    let [right, down, forward] = view.map_or(
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]],
        |view| view.axes().map(|axis| axis.map(|c| c as f32)),
    );
    let ambient = lighting.is_some_and(|l| l.has_ambient);
    [
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        image.alpha().shader_mode(),
        right[0],
        right[1],
        right[2],
        if ambient { 1.0 } else { 0.0 },
        down[0],
        down[1],
        down[2],
        1.0,
        forward[0],
        forward[1],
        forward[2],
        0.0,
    ]
}

/// The frame uniform's values after the lights: the shadow maps' matrices, the
/// environment, the floor cut and the reflection probe.
type FrameTail<'a> = (
    &'a [[f32; 16]],
    Option<&'a [f32; 24]>,
    [f32; 4],
    Option<&'a [f32; 20]>,
);

fn frame_bytes(
    (solid, mirrored): (&Solid, bool),
    clip: &[[f32; 4]; 4],
    lighting: Lighting,
    lights: Option<&SceneLighting>,
    (shadows, environment, cut, probe): FrameTail<'_>,
    (opacity, no_surface, keep): (f32, bool, f32),
) -> Vec<f32> {
    let mut values = Vec::with_capacity((FRAME_BYTES / 4) as usize);
    values.extend(clip.iter().flatten());
    values.extend(solid.view_matrix().iter().flatten());
    for column in solid.normal_matrix() {
        values.extend(column);
        values.push(0.0);
    }
    let perspective = solid.perspective_px().unwrap_or(0.0) as f32;
    values.extend([
        perspective,
        if mirrored { 1.0 } else { 0.0 },
        if lighting == Lighting::Unlit {
            1.0
        } else {
            0.0
        },
        if lights.is_some() { 1.0 } else { 0.0 },
    ]);
    let (ambient, count) = lights.map_or(([0.0; 3], 0), |l| (l.ambient, l.lights.len()));
    values.extend(ambient);
    values.push(count as f32);
    for light in lights.into_iter().flat_map(|l| &l.lights) {
        values.extend(light);
    }
    // The shadow maps' views follow every light slot; an unused one shadows no slot.
    values.resize(
        (64 + 64 + 48 + 16 + 16 + MAX_SCENE_LIGHTS as u64 * LIGHT_BYTES) as usize / 4,
        0.0,
    );
    for slot in 0..MAX_SHADOW_MAPS {
        match shadows.get(slot) {
            Some(shadow) => values.extend(shadow),
            None => {
                let mut none = [0.0f32; 16];
                none[3] = -1.0;
                values.extend(none);
            }
        }
    }
    // The environment follows the shadow maps; none leaves the studio gradient.
    values.extend(environment.copied().unwrap_or([0.0; 24]));
    // The floor's cutting plane follows the environment, and the probe follows it.
    values.extend(cut);
    values.extend(probe.copied().unwrap_or([0.0; 20]));
    // The item's opacity. Existing draws pass 1, so a layer is unchanged; a shared
    // scene pass passes the item's own, and a shadow map's depth draw its caster's.
    // Then whether its surface is left out of the shared pass's surface buffer, and which
    // see-through fragments a depth draw keeps ([`DepthAlpha::uniform`]).
    values.extend([opacity, if no_surface { 1.0 } else { 0.0 }, keep, 0.0]);
    // No motion: the clip transform now and before.
    values.resize(((FRAME_BYTES - MOTION_BYTES) / 4) as usize, 0.0);
    values.extend(clip.iter().flatten());
    values.extend(clip.iter().flatten());
    values
}

/// Whether the viewer sees the side of `solid`'s `z = 0` plane its normal points to:
/// the shaded normal's own side.
fn sees_front(solid: &Solid) -> bool {
    let normal = solid.normal_matrix();
    let n = [0, 1, 2].map(|r| f64::from(normal[2][r]));
    let at = solid.in_view([0.0; 3]);
    let to_viewer = match solid.perspective_px() {
        Some(p) => [-at[0], -at[1], p - at[2]],
        None => [0.0, 0.0, 1.0],
    };
    n[0] * to_viewer[0] + n[1] * to_viewer[1] + n[2] * to_viewer[2] > 0.0
}

/// `probe` in the shader's terms (`model.wgsl`'s `Probe`) as `view` sees it: its box's
/// centre in the viewing frame and the scene's axes there, each with the box's half size
/// along it, then its fade and how its picture stores alpha.
fn probe_values(probe: &ProbeLookup<'_>, view: &jstream_protocol::CameraView) -> [f32; 20] {
    let [right, down, forward] = view.axes();
    let focal = f64::from(view.focal_px());
    let position = view.position();
    // The viewing frame's origin: on the camera's axis, its focal length ahead.
    let origin = [0, 1, 2].map(|i| position[i] + forward[i] * focal);
    let off = [0, 1, 2].map(|i| f64::from(probe.centre[i]) - origin[i]);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let centre = [dot(off, right), dot(off, down), -dot(off, forward)];
    let finite = |value: f32| {
        if value.is_finite() {
            value.max(0.0)
        } else {
            0.0
        }
    };
    let axis = |i: usize| [right[i] as f32, down[i] as f32, -forward[i] as f32];
    let [x, y, z] = [axis(0), axis(1), axis(2)];
    let [hx, hy, hz] = probe.half.map(finite);
    [
        centre[0] as f32,
        centre[1] as f32,
        centre[2] as f32,
        1.0,
        x[0],
        x[1],
        x[2],
        hx,
        y[0],
        y[1],
        y[2],
        hy,
        z[0],
        z[1],
        z[2],
        hz,
        finite(probe.fade),
        probe.image.alpha().shader_mode(),
        0.0,
        0.0,
    ]
}

/// How far past its floor a viewing-frame point `s` is, as the
/// shader reads it: `dot(xyz, s) + w`, at or above 0 at or below `y = floor` of the
/// scene's space, less half a pixel so the floor itself is cut. A camera's frame is
/// `s = (rel · right, rel · down, focal − rel · forward)` of `rel` from its position, so
/// the scene's `y` of `s` is `position.y + right.y s.x + down.y s.y + forward.y (focal −
/// s.z)`. No floor, or no camera, never cuts.
fn floor_cut(floor: Option<f32>, view: Option<&jstream_protocol::CameraView>) -> [f32; 4] {
    let (Some(floor), Some(view)) = (floor.filter(|floor| floor.is_finite()), view) else {
        return [0.0, 0.0, 0.0, -1.0];
    };
    let [right, down, forward] = view.axes();
    let focal = f64::from(view.focal_px());
    let at = view.position()[1] + forward[1] * focal - f64::from(floor) + 0.5;
    [right[1], down[1], -forward[1], at].map(|c| c as f32)
}

/// `values` as the bytes the GPU reads, without a copy. Every target JStream builds for
/// is little-endian, as WGSL's buffers are, so native order is the wire order.
fn f32_bytes(values: &[f32]) -> &[u8] {
    bytemuck::cast_slice(values)
}

const IDENTITY_MAT4: rig::Mat4 = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// A palette's storage buffer, holding `palette`, and its bind group.
fn pose_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    palette: &[rig::Mat4],
    no_morph: &wgpu::Buffer,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("jstream-render-model-pose"),
        contents: bytemuck::cast_slice(palette),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("jstream-render-model-pose"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: no_morph.as_entire_binding(),
            },
        ],
    });
    (buffer, bind)
}

/// Uploads `texture` with its mips, and says in what format: as the loader holds it
/// (straight RGBA8, or BC1, BC3 or BC5), or decoded to RGBA8 when the device
/// samples no BC texture (`bc_sampled` false) or the levels it keeps don't start in whole
/// blocks.
fn upload_texture(
    kit: &UploadKit,
    texture: &ModelTexture,
    bc_sampled: bool,
) -> Result<(wgpu::TextureView, wgpu::TextureFormat, (u32, u32)), RenderError> {
    let limit = kit.max_texture_dimension_2d;
    if texture.width() > limit || texture.height() > limit {
        return Err(RenderError::TooLarge {
            what: "image",
            width: texture.width(),
            height: texture.height(),
            limit,
        });
    }
    let srgb = texture.color() == TextureColor::Srgb;
    let levels = texture.levels();
    // Short of GPU memory, the texture is made without its largest level, then without
    // the next, until it fits: a model drawn a little softer, rather than not at all.
    let mut skip = 0;
    let (uploaded, format, block) = loop {
        let (width, height) = texture.level_size(skip);
        // wgpu takes a compressed texture only in whole blocks at level 0.
        let held = match texture.encoding() {
            _ if !bc_sampled || !width.is_multiple_of(4) || !height.is_multiple_of(4) => {
                TextureEncoding::Rgba8
            }
            encoding => encoding,
        };
        let format = match (held, srgb) {
            (TextureEncoding::Rgba8, true) => wgpu::TextureFormat::Rgba8UnormSrgb,
            (TextureEncoding::Rgba8, false) => wgpu::TextureFormat::Rgba8Unorm,
            (TextureEncoding::Bc1, true) => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            (TextureEncoding::Bc1, false) => wgpu::TextureFormat::Bc1RgbaUnorm,
            (TextureEncoding::Bc3, true) => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
            (TextureEncoding::Bc3, false) => wgpu::TextureFormat::Bc3RgbaUnorm,
            // Two channels have no sRGB form: a normal map is linear data.
            (TextureEncoding::Bc5, _) => wgpu::TextureFormat::Bc5RgUnorm,
        };
        let scope = kit.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let made = kit.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-model-texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: (levels.len() - skip) as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let short = crate::gpu::scope_error(scope).or_else(|| refused_in_test(width, height));
        match short {
            None => {
                if skip > 0 {
                    tracing::warn!(
                        width = texture.width(),
                        height = texture.height(),
                        uploaded_width = width,
                        uploaded_height = height,
                        "the GPU is short of memory: a model texture is uploaded without its largest levels"
                    );
                }
                break (made, format, held.block_bytes());
            }
            Some(detail) if skip + 1 == levels.len() => {
                return Err(RenderError::Uncaptured { detail });
            }
            Some(_) => {
                made.destroy();
                skip += 1;
            }
        }
    };
    // Each level is written from where it is, a band of rows at a time: the queue is
    // locked for one band's copy, not a level's, so a thread that submits meanwhile
    // waits for little. A compressed level's rows are rows of blocks, each
    // four texels high.
    for (level, held) in levels.iter().enumerate().skip(skip) {
        let (width, _) = texture.level_size(level);
        let (bytes, row, texel_rows, copy_width) = match block {
            None => (texture.rgba(level), width as usize * 4, 1, width),
            Some(size) => (
                std::borrow::Cow::Borrowed(held.as_slice()),
                width.div_ceil(4) as usize * size,
                4,
                width.div_ceil(4) * 4,
            ),
        };
        let band = (TEXTURE_BAND_BYTES / row).max(1);
        for (at, rows) in bytes.chunks(row * band).enumerate() {
            let rows_here = (rows.len() / row) as u32;
            kit.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &uploaded,
                    mip_level: (level - skip) as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: (at * band) as u32 * texel_rows,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                rows,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row as u32),
                    rows_per_image: Some(rows_here),
                },
                wgpu::Extent3d {
                    width: copy_width,
                    height: rows_here * texel_rows,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    Ok((
        uploaded.create_view(&wgpu::TextureViewDescriptor::default()),
        format,
        (uploaded.width(), uploaded.height()),
    ))
}

#[cfg(test)]
thread_local! {
    /// In tests, the most texels a model texture's level 0 may have before it is refused
    /// as if the GPU were short of memory ([`upload_texture`]); unlimited when `None`.
    pub(crate) static TEXTURE_MEMORY_TEXELS: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

/// A texture of `width` by `height` refused as a test asked ([`TEXTURE_MEMORY_TEXELS`]).
fn refused_in_test(width: u32, height: u32) -> Option<String> {
    #[cfg(test)]
    {
        let most = TEXTURE_MEMORY_TEXELS.with(std::cell::Cell::get);
        if most.is_some_and(|most| u64::from(width) * u64::from(height) > most) {
            return Some(String::from("out of memory (in a test)"));
        }
    }
    let _ = (width, height);
    None
}

mod depth_resolve;
pub(crate) mod focus;
mod msaa;
mod sky_fill;
mod smooth;
pub use smooth::PostAntialiasing;

#[cfg(test)]
mod tests;
