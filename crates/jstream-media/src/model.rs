//! 3D models on the CPU (ADR-0107): triangle meshes, metallic-roughness materials and
//! their textures, in the scene's axes, ready for a GPU upload.
//!
//! A [`Model`] is built off the render thread (a loader or [`shapes`]) and checked once:
//! its indices are in range, its materials and textures exist, and it fits the caps of
//! ADR-0107 decision 2. Its axes are a scene's: x right, y down, z toward the viewer.
//! A front face's vertices `a`, `b`, `c` wind so that `(b − a) × (c − a)` points out of
//! it, which is clockwise on the y-down canvas when it faces the viewer.

mod bc;
mod pick;
pub mod rig;
pub mod shapes;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;

/// The most triangles any model may have (ADR-0107 decision 2): the ceiling of what a
/// loader's [`ModelLimits`] may allow.
pub const MAX_TRIANGLES: usize = 20_000_000;
/// The most textures any model may have: the ceiling of [`ModelLimits::textures`].
pub const MAX_TEXTURES: usize = 512;
/// The longest side any model's texture may have, in texels: the ceiling of
/// [`ModelLimits::texture_side`]. A loader scales a larger one down.
pub const MAX_TEXTURE_SIDE: u32 = 16_384;
/// The most memory any model may take on the GPU, its vertex and index data and its
/// textures with their mips: the ceiling of [`ModelLimits::bytes`].
pub const MAX_MODEL_BYTES: u64 = 8 << 30;

/// How large a model a loader builds (the engine's 3D rendering settings set them):
/// past any of them a file is refused, but for its textures' side, which a loader
/// scales down to fit. Each is at most its `MAX_` ceiling, which [`Model::new`] holds
/// every model to. With them, whether the loader block compresses the textures
/// (ADR-0269), which sets what they take of the memory limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModelLimits {
    /// The most GPU memory: vertex and index data and textures with their mips.
    pub bytes: u64,
    /// The most triangles.
    pub triangles: usize,
    /// The most textures.
    pub textures: usize,
    /// The longest side a texture keeps, in texels.
    pub texture_side: u32,
    /// Whether the textures are block compressed as they are loaded
    /// ([`ModelTexture::compress`]), or kept as straight RGBA8.
    pub compress_textures: bool,
}

impl ModelLimits {
    /// What a loader allows until the engine's settings change it: 512 MiB, 2 million
    /// triangles, 64 textures of up to 4096 texels a side, compressed.
    pub const DEFAULT: Self = Self {
        bytes: 512 << 20,
        triangles: 2_000_000,
        textures: 64,
        texture_side: 4096,
        compress_textures: true,
    };

    /// These limits, each held to its ceiling.
    #[must_use]
    pub fn capped(self) -> Self {
        Self {
            bytes: self.bytes.min(MAX_MODEL_BYTES),
            triangles: self.triangles.min(MAX_TRIANGLES),
            textures: self.textures.min(MAX_TEXTURES),
            texture_side: self.texture_side.clamp(1, MAX_TEXTURE_SIDE),
            compress_textures: self.compress_textures,
        }
    }
}

impl Default for ModelLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Why a model can't be built.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// A triangle names a vertex the primitive doesn't have.
    #[error("primitive {primitive} names vertex {index} of {vertices}")]
    Index {
        /// The primitive.
        primitive: usize,
        /// The index.
        index: u32,
        /// How many vertices the primitive has.
        vertices: usize,
    },
    /// The index count is not a multiple of three.
    #[error("primitive {primitive} has {indices} indices, not whole triangles")]
    Triangles {
        /// The primitive.
        primitive: usize,
        /// How many indices it has.
        indices: usize,
    },
    /// A primitive names a material the model doesn't have.
    #[error("primitive {primitive} names material {material} of {materials}")]
    Material {
        /// The primitive.
        primitive: usize,
        /// The material.
        material: usize,
        /// How many materials the model has.
        materials: usize,
    },
    /// A material names a texture the model doesn't have.
    #[error("material {material} names texture {texture} of {textures}")]
    Texture {
        /// The material.
        material: usize,
        /// The texture.
        texture: usize,
        /// How many textures the model has.
        textures: usize,
    },
    /// A texture's bytes don't match its size, or it is empty or too large.
    #[error("texture {texture} is {width}x{height} with {bytes} bytes")]
    TextureBytes {
        /// The texture.
        texture: usize,
        /// Its width.
        width: u32,
        /// Its height.
        height: u32,
        /// How many bytes it has.
        bytes: usize,
    },
    /// A vertex position is not finite.
    #[error("primitive {primitive} has a vertex that is not finite")]
    NotFinite {
        /// The primitive.
        primitive: usize,
    },
    /// The model is past one of ADR-0107's caps.
    #[error("the model has {got} {what}, more than the {limit} a model may have")]
    TooLarge {
        /// What is counted.
        what: &'static str,
        /// How many it has.
        got: u64,
        /// The cap.
        limit: u64,
    },
    /// The model has no triangles.
    #[error("the model has no triangles")]
    Empty,
    /// A weighted vertex names a palette slot the rig doesn't have, or the model has no
    /// rig.
    #[error("primitive {primitive} names joint {joint} of {slots}")]
    Joint {
        /// The primitive.
        primitive: usize,
        /// The palette slot.
        joint: u16,
        /// How many slots the rig has, 0 with none.
        slots: usize,
    },
    /// A primitive's morph targets don't match its rig's weights or its vertices
    /// (ADR-0278).
    #[error("primitive {primitive}'s morph targets don't match its rig's weights or its vertices")]
    Morph {
        /// The primitive.
        primitive: usize,
    },
}

/// One vertex of a mesh, in the model's own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelVertex {
    /// Position: x right, y down, z toward the viewer.
    pub position: [f32; 3],
    /// Unit normal, pointing out of the front face.
    pub normal: [f32; 3],
    /// Unit tangent along increasing u, with the bitangent's sign in `w` (glTF's
    /// convention), for normal maps.
    pub tangent: [f32; 4],
    /// Texture coordinate: (0, 0) the top-left of a texture, v down.
    pub uv: [f32; 2],
    /// The second texture coordinate set (glTF's `TEXCOORD_1`), which a texture reads
    /// with when its [`TextureRef::set`] is 1. `uv` again for a mesh that has none.
    pub uv1: [f32; 2],
    /// Vertex colour, linear and straight, multiplying the base colour.
    pub color: [f32; 4],
    /// The rig's palette slots that place it (ADR-0151 decision 7), with `weights`.
    pub joints: [u16; 4],
    /// How much each of `joints` places it. All zero for a vertex of a model without a
    /// rig, which stands where `position` says.
    pub weights: [f32; 4],
}

impl ModelVertex {
    /// A white vertex at `position` with `normal` and `uv`, and a tangent along x.
    pub fn new(position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> Self {
        Self {
            position,
            normal,
            tangent: [1.0, 0.0, 0.0, 1.0],
            uv,
            uv1: uv,
            color: [1.0; 4],
            joints: [0; 4],
            weights: [0.0; 4],
        }
    }
}

/// How a material's alpha is used (glTF's `alphaMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum AlphaMode {
    /// Alpha is ignored; the surface is opaque.
    #[default]
    Opaque,
    /// A fragment under the cutoff is not drawn; the rest is opaque.
    Mask {
        /// The cutoff, glTF's `alphaCutoff` (0.5 by default).
        cutoff: f32,
    },
    /// Alpha blends the surface over what is behind it.
    Blend,
}

/// A texture a material reads, and which texture coordinates it reads with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureRef {
    /// The texture's index in [`Model::textures`].
    pub texture: usize,
    /// The texture coordinate set it reads: 0 for [`ModelVertex::uv`], 1 for
    /// [`ModelVertex::uv1`].
    pub set: u8,
    /// How its coordinates are moved before it is read (glTF's
    /// `KHR_texture_transform`): a 2 × 3 matrix by rows, `u' = m[0]·u + m[1]·v + m[2]`
    /// and `v' = m[3]·u + m[4]·v + m[5]`. [`UV_IDENTITY`] leaves them as they are.
    pub transform: [f32; 6],
    /// How it is read outside 0 to 1 along u, then v (a glTF sampler's `wrapS` and
    /// `wrapT`).
    pub wrap: [Wrap; 2],
}

/// How a texture is read at coordinates outside 0 to 1, along one axis (glTF's sampler
/// wrap modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Wrap {
    /// It tiles: glTF's default.
    #[default]
    Repeat,
    /// Its edge texels stretch on, and filtering at an edge reads no texel of the
    /// opposite one.
    Clamp,
    /// It tiles, every other tile mirrored.
    Mirror,
}

/// The alpha, out of 255, under which [`ModelTexture::fill_transparent`] mixes a texel's
/// colour with the colour that shows near it: alpha 0 takes all of the latter.
pub const NEARLY_TRANSPARENT: u32 = 16;

/// A [`TextureRef::transform`] that moves nothing.
pub const UV_IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

impl TextureRef {
    /// Texture `texture`, read with the first coordinate set as it is.
    pub fn new(texture: usize) -> Self {
        Self {
            texture,
            set: 0,
            transform: UV_IDENTITY,
            wrap: [Wrap::Repeat; 2],
        }
    }
}

/// A metallic-roughness material (glTF 2.0's core material).
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    /// Its name in the file, or the shape's (`"shape"`).
    pub name: String,
    /// Base colour, linear and straight.
    pub base_color: [f32; 4],
    /// The base colour texture (sRGB), multiplied by `base_color`.
    pub base_color_texture: Option<TextureRef>,
    /// Metalness, 0 to 1.
    pub metallic: f32,
    /// Roughness, 0 to 1.
    pub roughness: f32,
    /// Roughness in green and metalness in blue (linear), multiplying the factors.
    pub metallic_roughness_texture: Option<TextureRef>,
    /// A tangent-space normal map (linear).
    pub normal_texture: Option<TextureRef>,
    /// How much the normal map bends the normal.
    pub normal_scale: f32,
    /// Ambient occlusion in red (linear).
    pub occlusion_texture: Option<TextureRef>,
    /// How much the occlusion texture darkens.
    pub occlusion_strength: f32,
    /// Emitted light, linear; may be above 1.
    pub emissive: [f32; 3],
    /// The emissive texture (sRGB), multiplied by `emissive`.
    pub emissive_texture: Option<TextureRef>,
    /// How alpha is used.
    pub alpha_mode: AlphaMode,
    /// Whether back faces are drawn too, lit from their own side.
    pub double_sided: bool,
    /// Whether it shows base colour and emission only, with no lighting.
    pub unlit: bool,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: String::new(),
            base_color: [1.0; 4],
            base_color_texture: None,
            metallic: 0.0,
            roughness: 0.5,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive: [0.0; 3],
            emissive_texture: None,
            alpha_mode: AlphaMode::Opaque,
            double_sided: false,
            unlit: false,
        }
    }
}

/// How a model is lit (ADR-0107 decision 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lighting {
    /// The studio rig, fixed to the camera: a key light above and to the left, a fill
    /// opposite it, and a soft environment.
    #[default]
    Studio,
    /// Base colour and emission as authored.
    Unlit,
    /// The lights of the 3D scene it is placed in, in place of the studio rig (ADR-0143
    /// decision 3). In a 2D scene, which has no shared space for lights, it is
    /// [`Lighting::Studio`].
    Scene,
}

impl Lighting {
    /// Its name as a setting spells it.
    pub fn name(self) -> &'static str {
        match self {
            Lighting::Studio => "studio",
            Lighting::Unlit => "unlit",
            Lighting::Scene => "scene",
        }
    }

    /// The lighting a setting names.
    pub fn from_name(name: &str) -> Option<Self> {
        [Lighting::Studio, Lighting::Unlit, Lighting::Scene]
            .into_iter()
            .find(|lighting| lighting.name() == name)
    }
}

/// Whether a texture holds colour (sRGB-encoded) or data (linear).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureColor {
    /// sRGB colour: base colour and emissive textures.
    Srgb,
    /// Linear data: normals, metalness and roughness, occlusion.
    Linear,
}

/// How a texture's levels hold their texels (ADR-0269).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureEncoding {
    /// Straight RGBA8, four bytes a texel.
    Rgba8,
    /// BC1: opaque colour, 8 bytes for each 4 × 4 block.
    Bc1,
    /// BC3: colour with alpha, 16 bytes a block.
    Bc3,
    /// BC5: red and green only, 16 bytes a block; a normal map's x and y, its z made
    /// from them where it is sampled.
    Bc5,
}

impl TextureEncoding {
    /// The bytes of one 4 × 4 block, or `None` for RGBA8.
    pub fn block_bytes(self) -> Option<usize> {
        self.block().map(bc::Block::bytes)
    }

    fn block(self) -> Option<bc::Block> {
        match self {
            TextureEncoding::Rgba8 => None,
            TextureEncoding::Bc1 => Some(bc::Block::Bc1),
            TextureEncoding::Bc3 => Some(bc::Block::Bc3),
            TextureEncoding::Bc5 => Some(bc::Block::Bc5),
        }
    }
}

/// What a texture's alpha is, which sets how its mips average its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureAlpha {
    /// How much of each texel shows (a blended or masked base colour): a mip weighs
    /// each colour by it, so a transparent texel's colour lends nothing.
    Coverage,
    /// Read by nothing: every texel's colour counts alike.
    Ignored,
}

/// What a texture is for, which sets how [`ModelTexture::compress`] holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureUse {
    /// Colour or data whose four channels are all read: BC1, or BC3 with alpha.
    Color,
    /// A normal map, whose red and green are read and blue made from them: BC5.
    Normal,
}

/// A texture with its mips, built off the render thread: straight RGBA8, or block
/// compressed once [`ModelTexture::compress`] holds it so (ADR-0269).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelTexture {
    width: u32,
    height: u32,
    color: TextureColor,
    encoding: TextureEncoding,
    /// Level 0 first, each half the size of the one before, down to 1x1.
    levels: Vec<Vec<u8>>,
}

impl ModelTexture {
    /// A texture of `width` by `height` straight RGBA8, with its mips built here: each
    /// level a 2×2 box filter of the one above (on an odd side the last row or column
    /// is left out), in linear light for an sRGB texture.
    ///
    /// # Errors
    /// [`ModelError::TextureBytes`] (with texture 0; [`Model::new`] names the real index)
    /// when `rgba` is not `width * height * 4` bytes, or a side is 0 or past
    /// [`MAX_TEXTURE_SIDE`].
    pub fn new(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        color: TextureColor,
    ) -> Result<Self, ModelError> {
        Self::with_alpha(width, height, rgba, color, TextureAlpha::Coverage)
    }

    /// As [`Self::new`], its mips weighing each texel's colour by its alpha only when
    /// `alpha` is [`TextureAlpha::Coverage`]. A texture whose alpha nothing reads (an
    /// opaque material's base colour, emissive, data, normals) averages every texel's
    /// colour alike, as it is drawn.
    ///
    /// # Errors
    /// As [`Self::new`].
    pub fn with_alpha(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        color: TextureColor,
        alpha: TextureAlpha,
    ) -> Result<Self, ModelError> {
        let expected = u64::from(width) * u64::from(height) * 4;
        if width == 0
            || height == 0
            || width > MAX_TEXTURE_SIDE
            || height > MAX_TEXTURE_SIDE
            || rgba.len() as u64 != expected
        {
            return Err(ModelError::TextureBytes {
                texture: 0,
                width,
                height,
                bytes: rgba.len(),
            });
        }
        let mut levels = vec![rgba];
        let (mut w, mut h) = (width, height);
        while w > 1 || h > 1 {
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let above = levels.last().map(Vec::as_slice).unwrap_or_default();
            levels.push(downsample(above, (w, h), (nw, nh), color, alpha));
            (w, h) = (nw, nh);
        }
        Ok(Self {
            width,
            height,
            color,
            encoding: TextureEncoding::Rgba8,
            levels,
        })
    }

    /// Gives each fully transparent texel of every level the colour of the texel over
    /// it one level smaller, the level smallest first, so it takes the mean colour of
    /// the nearest texels that show. A nearly transparent texel (alpha under
    /// [`NEARLY_TRANSPARENT`]) takes that colour mixed with its own by its alpha. For a base colour whose alpha is coverage (a
    /// blended or masked material): a sampler filters straight colour, so a transparent
    /// texel's colour, which a file may hold as anything, would otherwise tint the
    /// edges it is filtered into. An opaque material shows the colour such a texel
    /// holds, so its textures keep it. Only RGBA8 levels change: call it before
    /// [`Self::compress`].
    pub fn fill_transparent(&mut self) {
        if self.encoding != TextureEncoding::Rgba8 {
            return;
        }
        for level in (0..self.levels.len().saturating_sub(1)).rev() {
            let (w, h) = self.level_size(level);
            let (nw, nh) = self.level_size(level + 1);
            let (fine, coarse) = self.levels.split_at_mut(level + 1);
            let (fine, coarse) = (&mut fine[level], &coarse[0]);
            for y in 0..h {
                for x in 0..w {
                    let at = ((y * w + x) * 4) as usize;
                    let alpha = u32::from(fine[at + 3]);
                    if alpha >= NEARLY_TRANSPARENT {
                        continue;
                    }
                    // As `downsample` reads it: an odd side's last row or column is left
                    // out, so it takes the one before's.
                    let (cx, cy) = ((x / 2).min(nw - 1), (y / 2).min(nh - 1));
                    let from = ((cy * nw + cx) * 4) as usize;
                    // A nearly transparent texel keeps its own colour in proportion to
                    // its alpha, so filtering lends its colour about as much as it shows.
                    for c in 0..3 {
                        let own = u32::from(fine[at + c]) * alpha;
                        let near = u32::from(coarse[from + c]) * (NEARLY_TRANSPARENT - alpha);
                        fine[at + c] = ((own + near) / NEARLY_TRANSPARENT) as u8;
                    }
                }
            }
        }
    }

    /// Width of level 0.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height of level 0.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Whether it is colour or data.
    pub fn color(&self) -> TextureColor {
        self.color
    }

    /// How its levels hold their texels.
    pub fn encoding(&self) -> TextureEncoding {
        self.encoding
    }

    /// Its levels, level 0 first, with no row padding: straight RGBA8, or rows of blocks
    /// as [`ModelTexture::encoding`] says (a level smaller than a block still takes a
    /// whole one).
    pub fn levels(&self) -> &[Vec<u8>] {
        &self.levels
    }

    /// Level `level` as straight RGBA8: as it is, or decoded as a GPU samples it.
    ///
    /// # Panics
    /// When there is no level `level`.
    pub fn rgba(&self, level: usize) -> std::borrow::Cow<'_, [u8]> {
        let texels = &self.levels[level];
        match self.encoding.block() {
            None => std::borrow::Cow::Borrowed(texels),
            Some(block) => {
                let (w, h) = self.level_size(level);
                std::borrow::Cow::Owned(bc::decompress(texels, w, h, block))
            }
        }
    }

    /// The width and height of level `level`.
    pub fn level_size(&self, level: usize) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }

    /// The bytes all its levels take: what it takes on a GPU that samples it as it is.
    pub fn bytes(&self) -> u64 {
        self.levels.iter().map(|level| level.len() as u64).sum()
    }

    /// Block compresses an RGBA8 texture for `usage` (ADR-0269): BC5 for a normal map,
    /// else BC1 when every texel is opaque and BC3 when not. False, changing nothing,
    /// when it is compressed already or its sides aren't whole blocks (a GPU takes a
    /// compressed texture only in whole blocks at level 0).
    pub fn compress(&mut self, usage: TextureUse) -> bool {
        if self.encoding != TextureEncoding::Rgba8 || !whole_blocks(self.width, self.height) {
            return false;
        }
        let encoding = match usage {
            TextureUse::Normal => TextureEncoding::Bc5,
            // A level's alpha is its texels' mean, so level 0 opaque is all of it.
            TextureUse::Color if bc::opaque(&self.levels[0]) => TextureEncoding::Bc1,
            TextureUse::Color => TextureEncoding::Bc3,
        };
        let block = encoding.block().unwrap_or(bc::Block::Bc1);
        for level in 0..self.levels.len() {
            let (w, h) = self.level_size(level);
            self.levels[level] = bc::compress(&self.levels[level], w, h, block);
        }
        self.encoding = encoding;
        true
    }

    /// Halves the texture: its level 1 becomes level 0 and the rest stay, so nothing
    /// is filtered again. A compressed texture whose new level 0 isn't whole blocks is
    /// decoded to RGBA8 (it is at most a few texels a side). False, changing nothing,
    /// for a texture of one level (1 by 1).
    pub fn halve(&mut self) -> bool {
        if self.levels.len() < 2 {
            return false;
        }
        if self.encoding != TextureEncoding::Rgba8
            && !whole_blocks((self.width / 2).max(1), (self.height / 2).max(1))
        {
            self.levels = (0..self.levels.len())
                .map(|level| self.rgba(level).into_owned())
                .collect();
            self.encoding = TextureEncoding::Rgba8;
        }
        self.levels.remove(0);
        self.width = (self.width / 2).max(1);
        self.height = (self.height / 2).max(1);
        true
    }
}

/// Whether a `width` by `height` level is whole 4 × 4 blocks.
fn whole_blocks(width: u32, height: u32) -> bool {
    width.is_multiple_of(4) && height.is_multiple_of(4)
}

/// A linear-light value, clamped to 0 to 1, as the byte of its sRGB encoding.
fn srgb_byte(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0 + 0.5) as u8
}

/// A value, clamped to 0 to 1, as a byte.
fn encode_linear(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// [`srgb_byte`] without a `powf`: the count of the 255 thresholds at or below `c`,
/// where threshold `v` is the least value [`srgb_byte`] makes `v` or more of. Being
/// rising, it gives the same byte for every value (`an_srgb_byte_is_found_as_computed`).
fn encode_srgb(c: f32) -> u8 {
    static THRESHOLDS: std::sync::OnceLock<[f32; 255]> = std::sync::OnceLock::new();
    let thresholds = THRESHOLDS.get_or_init(|| {
        std::array::from_fn(|at| {
            let v = at as u8 + 1;
            // The least f32 in 0 to 1 that makes `v`: a search over the bit patterns,
            // which rise with the value for positive floats.
            let (mut lo, mut hi) = (0u32, 1.0f32.to_bits());
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if srgb_byte(f32::from_bits(mid)) >= v {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            f32::from_bits(lo)
        })
    });
    // `clamp` keeps a NaN, which casts to 0.
    if c.is_nan() {
        return 0;
    }
    thresholds.partition_point(|t| *t <= c) as u8
}

fn downsample(
    above: &[u8],
    (w, h): (u32, u32),
    (nw, nh): (u32, u32),
    color: TextureColor,
    alpha: TextureAlpha,
) -> Vec<u8> {
    let weighted = alpha == TextureAlpha::Coverage;
    // Each of a byte's 256 values once, not a `powf` for every texel read.
    let decoded: [f32; 256] = std::array::from_fn(|v| {
        let c = f32::from(v as u8) / 255.0;
        match color {
            TextureColor::Linear => c,
            TextureColor::Srgb if c <= 0.04045 => c / 12.92,
            TextureColor::Srgb => ((c + 0.055) / 1.055).powf(2.4),
        }
    });
    let decode = |v: u8| decoded[usize::from(v)];
    let encode = |c: f32| match color {
        TextureColor::Linear => encode_linear(c),
        TextureColor::Srgb => encode_srgb(c),
    };
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0.0f32; 4];
            let mut count = 0.0;
            let mut weights = 0.0;
            for sy in (y * 2)..((y * 2 + 2).min(h)) {
                for sx in (x * 2)..((x * 2 + 2).min(w)) {
                    let at = ((sy * w + sx) * 4) as usize;
                    let a = f32::from(above[at + 3]) / 255.0;
                    // Weighted by alpha, so a transparent texel's colour doesn't bleed;
                    // alike when its alpha is not coverage.
                    let weight = if weighted { a } else { 1.0 };
                    for c in 0..3 {
                        sum[c] += decode(above[at + c]) * weight;
                    }
                    sum[3] += a;
                    weights += weight;
                    count += 1.0;
                }
            }
            let alpha = sum[3] / count;
            for channel in &sum[..3] {
                let value = if weights > 0.0 {
                    channel / weights
                } else {
                    0.0
                };
                out.push(encode(value));
            }
            out.push((alpha * 255.0 + 0.5) as u8);
        }
    }
    out
}

/// One mesh with one material.
#[derive(Clone, Debug, PartialEq)]
pub struct Primitive {
    /// Its vertices.
    pub vertices: Vec<ModelVertex>,
    /// Three indices per triangle into `vertices`.
    pub indices: Vec<u32>,
    /// Its material's index in [`Model::materials`].
    pub material: usize,
    /// The names, in the file, of the node and the mesh it is drawn for, when they have
    /// one: what a live texture names it by besides its material's (ADR-0250).
    pub names: Vec<String>,
    /// Its morph targets a clip's weights blend in as it plays (ADR-0278). `None` for a
    /// primitive whose shape only its rig's slots move: its targets, if it had any, were
    /// blended in at their default weights when it was built.
    pub morph: Option<Morph>,
}

/// A primitive's morph targets, blended in by one of its rig's morph weight sets
/// (ADR-0278): a vertex stands at its own position plus each target's delta times that
/// target's weight, before its slots place it, and its normal and tangent move the same
/// way. The vertices hold the shape with every weight 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Morph {
    /// The weight set's index in [`rig::Rig::morphs`].
    pub set: usize,
    /// How many targets: the set's weight count.
    pub targets: usize,
    /// Each target's deltas, target by target and within one vertex by vertex: the
    /// position's, the normal's and the tangent's direction, in the model's axes.
    pub deltas: Vec<[[f32; 3]; 3]>,
}

/// The bytes one vertex's deltas of one morph target take on the GPU: three `vec4`s.
pub const MORPH_DELTA_BYTES: u64 = 48;

impl Primitive {
    /// Where vertex `i` stands under `palette` of `rig`: its morph targets blended in by
    /// the palette's weights, then placed by its slots ([`rig::skin`]).
    pub fn posed(&self, i: usize, palette: &[rig::Mat4], rig: Option<&rig::Rig>) -> [f32; 3] {
        let v = &self.vertices[i];
        let mut p = v.position;
        if let Some(m) = &self.morph
            && let Some(base) = rig.and_then(|r| r.weight_base(m.set))
        {
            let n = self.vertices.len();
            for t in 0..m.targets {
                let w = rig::weight(palette, base + t);
                if w != 0.0
                    && let Some(d) = m.deltas.get(t * n + i)
                {
                    for c in 0..3 {
                        p[c] += w * d[0][c];
                    }
                }
            }
        }
        rig::skin(palette, v.joints, v.weights, p)
    }
}

/// The box around a model, in its own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    /// The smallest x, y and z.
    pub min: [f32; 3],
    /// The largest x, y and z.
    pub max: [f32; 3],
}

impl Bounds {
    /// The centre.
    pub fn center(&self) -> [f32; 3] {
        [0, 1, 2].map(|i| (self.min[i] + self.max[i]) * 0.5)
    }

    /// Width, height and depth.
    pub fn size(&self) -> [f32; 3] {
        [0, 1, 2].map(|i| self.max[i] - self.min[i])
    }

    /// The box around both.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: [0, 1, 2].map(|i| self.min[i].min(other.min[i])),
            max: [0, 1, 2].map(|i| self.max[i].max(other.max[i])),
        }
    }
}

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

/// The most objects [`Model::objects`] lists. A file with more lists the first ones.
pub const MAX_OBJECTS: usize = 256;

/// One named object of a model: the primitives drawn for one name of its file, a node's
/// or, for a node with none, its mesh's, and the box around them in the model's space.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    /// Its name in the file.
    pub name: String,
    /// The box around the vertices its triangles use, where the rest pose puts them.
    pub bounds: Bounds,
}

/// Where one named object of a model stands within it (ADR-0268): turned about its box
/// centre by `rotation_deg`, about z, then y, then x as an item's `rotation_deg`,
/// `turn_deg` and `tilt_deg` turn it, then moved by `offset` in the model's own units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ObjectPose {
    /// How far it moves along x, y and z, in the model's units.
    pub offset: [f32; 3],
    /// Degrees about x (its tilt), y (its turn) and z (its roll).
    pub rotation_deg: [f32; 3],
}

impl ObjectPose {
    /// Whether it leaves the object where the file puts it.
    pub fn is_rest(&self) -> bool {
        self.offset == [0.0; 3] && self.rotation_deg == [0.0; 3]
    }

    /// Its turn as a matrix of rows: `Rx(tilt) · Ry(turn) · Rz(roll)`, the order an item's
    /// angles turn it in.
    pub fn matrix(&self) -> [[f32; 3]; 3] {
        let [x, y, z] = self.rotation_deg.map(f32::to_radians);
        let (sx, cx) = x.sin_cos();
        let (sy, cy) = y.sin_cos();
        let (sz, cz) = z.sin_cos();
        let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
        let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
        let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
        let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
            [0, 1, 2].map(|r| [0, 1, 2].map(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
        };
        mul(rx, mul(ry, rz))
    }
}

/// A checked model: its primitives, materials and textures, its bounds, and a version
/// that is new for every model built, so a GPU upload can be cached by it.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// Shared with each model [`Model::with_materials`] makes of it, as they are the
    /// most of its memory and it changes neither (ADR-0269).
    primitives: Arc<[Primitive]>,
    materials: Vec<Material>,
    textures: Arc<[ModelTexture]>,
    bounds: Bounds,
    objects: Arc<[Object]>,
    rig: Option<Arc<rig::Rig>>,
    version: u64,
    picker: pick::Picker,
}

impl Model {
    /// Checks and builds a model.
    ///
    /// # Errors
    /// A [`ModelError`] naming the first problem: an index, material or texture out of
    /// range, a vertex that isn't finite, no triangles at all, or a cap of ADR-0107.
    pub fn new(
        primitives: Vec<Primitive>,
        materials: Vec<Material>,
        textures: Vec<ModelTexture>,
    ) -> Result<Self, ModelError> {
        Self::rigged(primitives, materials, textures, None)
    }

    /// Checks and builds a model whose vertices `rig` places (ADR-0151 decision 7): its
    /// bounds are those of its rest pose.
    ///
    /// # Errors
    /// As [`Self::new`], and [`ModelError::Joint`] for a weighted vertex that names a
    /// slot the rig doesn't have, or any weighted vertex with no rig.
    pub fn rigged(
        primitives: Vec<Primitive>,
        materials: Vec<Material>,
        textures: Vec<ModelTexture>,
        rig: Option<Arc<rig::Rig>>,
    ) -> Result<Self, ModelError> {
        let rest = rig.as_ref().map(|r| r.rest()).unwrap_or_default();
        let slots = rig.as_ref().map_or(0, |r| r.slots());
        if textures.len() > MAX_TEXTURES {
            return Err(too_large(
                "textures",
                textures.len() as u64,
                MAX_TEXTURES as u64,
            ));
        }
        for (material, m) in materials.iter().enumerate() {
            let refs = [
                m.base_color_texture,
                m.metallic_roughness_texture,
                m.normal_texture,
                m.occlusion_texture,
                m.emissive_texture,
            ];
            for texture in refs.into_iter().flatten() {
                if texture.texture >= textures.len() {
                    return Err(ModelError::Texture {
                        material,
                        texture: texture.texture,
                        textures: textures.len(),
                    });
                }
            }
        }
        let mut triangles = 0u64;
        let mut bytes: u64 = textures.iter().map(ModelTexture::bytes).sum();
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut objects: Vec<Object> = Vec::new();
        for (primitive, p) in primitives.iter().enumerate() {
            if p.material >= materials.len() {
                return Err(ModelError::Material {
                    primitive,
                    material: p.material,
                    materials: materials.len(),
                });
            }
            if p.indices.len() % 3 != 0 {
                return Err(ModelError::Triangles {
                    primitive,
                    indices: p.indices.len(),
                });
            }
            if let Some(&index) = p.indices.iter().find(|&&i| i as usize >= p.vertices.len()) {
                return Err(ModelError::Index {
                    primitive,
                    index,
                    vertices: p.vertices.len(),
                });
            }
            for v in &p.vertices {
                if !v.position.iter().all(|c| c.is_finite())
                    || !v.weights.iter().all(|c| c.is_finite())
                {
                    return Err(ModelError::NotFinite { primitive });
                }
                if let Some((&joint, _)) = v
                    .joints
                    .iter()
                    .zip(&v.weights)
                    .find(|&(&j, &w)| w != 0.0 && usize::from(j) >= slots)
                {
                    return Err(ModelError::Joint {
                        primitive,
                        joint,
                        slots,
                    });
                }
            }
            if let Some(m) = &p.morph {
                let set = rig.as_ref().and_then(|r| r.morphs().get(m.set));
                if set.is_none_or(|s| s.rest.len() != m.targets)
                    || m.deltas.len() != m.targets.saturating_mul(p.vertices.len())
                    || m.deltas.iter().flatten().flatten().any(|d| !d.is_finite())
                {
                    return Err(ModelError::Morph { primitive });
                }
                bytes += m.deltas.len() as u64 * MORPH_DELTA_BYTES;
            }
            // Only vertices that a triangle uses count toward the bounds, where the rest
            // pose places them.
            let mut own = Bounds {
                min: [f32::INFINITY; 3],
                max: [f32::NEG_INFINITY; 3],
            };
            for &i in &p.indices {
                let at = p.posed(i as usize, &rest, rig.as_deref());
                for (c, at) in at.iter().enumerate() {
                    own.min[c] = own.min[c].min(*at);
                    own.max[c] = own.max[c].max(*at);
                }
            }
            for c in 0..3 {
                min[c] = min[c].min(own.min[c]);
                max[c] = max[c].max(own.max[c]);
            }
            // Its object: the first name it is drawn for, its node's, else its mesh's.
            if let Some(name) = p.names.first().filter(|_| !p.indices.is_empty()) {
                if let Some(object) = objects.iter_mut().find(|object| &object.name == name) {
                    object.bounds = object.bounds.union(own);
                } else if objects.len() < MAX_OBJECTS {
                    objects.push(Object {
                        name: name.clone(),
                        bounds: own,
                    });
                }
            }
            triangles += p.indices.len() as u64 / 3;
            bytes += p.vertices.len() as u64 * VERTEX_BYTES + p.indices.len() as u64 * 4;
        }
        if triangles == 0 {
            return Err(ModelError::Empty);
        }
        if triangles > MAX_TRIANGLES as u64 {
            return Err(too_large("triangles", triangles, MAX_TRIANGLES as u64));
        }
        if bytes > MAX_MODEL_BYTES {
            return Err(too_large("bytes of GPU memory", bytes, MAX_MODEL_BYTES));
        }
        Ok(Self {
            primitives: primitives.into(),
            materials,
            textures: textures.into(),
            bounds: Bounds { min, max },
            objects: objects.into(),
            rig,
            version: NEXT_VERSION.fetch_add(1, Ordering::Relaxed),
            picker: pick::Picker::default(),
        })
    }

    /// Its primitives.
    pub fn primitives(&self) -> &[Primitive] {
        &self.primitives
    }

    /// Its materials.
    pub fn materials(&self) -> &[Material] {
        &self.materials
    }

    /// Its textures.
    pub fn textures(&self) -> &[ModelTexture] {
        &self.textures
    }

    /// The box around the vertices its triangles use.
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// Its named objects, in the order the file draws them, which `source.sizes` lists
    /// (protocol 0.198): at most
    /// [`MAX_OBJECTS`]. Empty for a model whose primitives have no names, a built-in
    /// shape's.
    pub fn objects(&self) -> &Arc<[Object]> {
        &self.objects
    }

    /// Its rig, for a model that can be posed (ADR-0151 decision 7).
    pub fn rig(&self) -> Option<&Arc<rig::Rig>> {
        self.rig.as_ref()
    }

    /// New for every model built: what a GPU upload is cached by.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The same model with its materials changed by `change`, under a new version: how a
    /// live material setting (a colour, `unlit`) applies without reloading the mesh.
    pub fn with_materials(&self, change: impl Fn(&mut Material)) -> Self {
        let mut out = self.clone();
        for material in &mut out.materials {
            change(material);
        }
        out.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        out
    }

    /// The same model with some of its named objects moved and turned, under a new
    /// version (ADR-0268): each primitive drawn for an object `poses` names (by the first
    /// name it is drawn for, as [`Self::objects`] groups them) is turned about that
    /// object's box centre and then moved, its normals and tangents turned with it. The
    /// bounds and the objects' boxes stay the file's, so the item that places the model
    /// doesn't rescale it as an object moves. A rigged model's rig places its vertices,
    /// so it is returned as it is. `None` when nothing moves.
    pub fn with_object_poses(&self, poses: &[(String, ObjectPose)]) -> Option<Self> {
        if self.rig.is_some() {
            return None;
        }
        let posed: Vec<(&Object, &ObjectPose)> = self
            .objects
            .iter()
            .filter_map(|object| {
                let (_, pose) = poses
                    .iter()
                    .find(|(name, pose)| *name == object.name && !pose.is_rest())?;
                Some((object, pose))
            })
            .collect();
        if posed.is_empty() {
            return None;
        }
        let mut out = self.clone();
        // Posing moves vertices, so the posed model holds its own copy of the meshes.
        let mut primitives = self.primitives.to_vec();
        for primitive in &mut primitives {
            let Some(name) = primitive.names.first() else {
                continue;
            };
            let Some((object, pose)) = posed.iter().find(|(object, _)| object.name == *name) else {
                continue;
            };
            let turn = pose.matrix();
            let pivot = object.bounds.center();
            let apply = |m: &[[f32; 3]; 3], v: [f32; 3]| {
                [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
            };
            for vertex in &mut primitive.vertices {
                let rel = [0, 1, 2].map(|i| vertex.position[i] - pivot[i]);
                let turned = apply(&turn, rel);
                vertex.position = [0, 1, 2].map(|i| pivot[i] + turned[i] + pose.offset[i]);
                vertex.normal = apply(&turn, vertex.normal);
                let [x, y, z, w] = vertex.tangent;
                let [x, y, z] = apply(&turn, [x, y, z]);
                vertex.tangent = [x, y, z, w];
            }
        }
        out.primitives = primitives.into();
        out.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        // The picker's hierarchy is of the vertices as they were.
        out.picker = pick::Picker::default();
        Some(out)
    }

    /// Triangles in all.
    pub fn triangles(&self) -> usize {
        self.primitives.iter().map(|p| p.indices.len() / 3).sum()
    }
}

/// Fills in each vertex's tangent from the texture coordinates of the triangles that use
/// it, by MikkTSpace (glTF's rule for a mesh that has none, and what normal-map bakers
/// assume): along increasing u, perpendicular to the normal, with the sign of the
/// bitangent along increasing v in `w`. A vertex MikkTSpace gives no tangent (its
/// triangles have no usable texture coordinates) gets any tangent perpendicular to its
/// normal.
pub fn compute_tangents(primitive: &mut Primitive) {
    let mut found: Vec<Option<[f32; 4]>> = vec![None; primitive.vertices.len()];
    let mut geometry = Tangents {
        primitive,
        found: &mut found,
    };
    // Its error type has no values: it can't fail.
    let _ = bevy_mikktspace::generate_tangents(&mut geometry);
    for (vertex, tangent) in primitive.vertices.iter_mut().zip(found) {
        vertex.tangent = match tangent {
            Some(t) if t[..3].iter().all(|c| c.is_finite()) => t,
            _ => any_tangent(vertex.normal),
        };
    }
}

/// Any unit tangent perpendicular to `normal`, with a bitangent sign of 1.
fn any_tangent(normal: [f32; 3]) -> [f32; 4] {
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let other = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let along = dot(other, normal);
    let t = [0, 1, 2].map(|c| other[c] - normal[c] * along);
    let length = dot(t, t).sqrt().max(1e-8);
    [t[0] / length, t[1] / length, t[2] / length, 1.0]
}

/// A primitive's triangles as MikkTSpace reads them, and the tangent it gives each vertex.
struct Tangents<'a> {
    primitive: &'a Primitive,
    found: &'a mut [Option<[f32; 4]>],
}

impl Tangents<'_> {
    fn vertex(&self, face: usize, vert: usize) -> &ModelVertex {
        &self.primitive.vertices[self.primitive.indices[face * 3 + vert] as usize]
    }
}

impl bevy_mikktspace::Geometry for Tangents<'_> {
    fn num_faces(&self) -> usize {
        self.primitive.indices.len() / 3
    }

    fn num_vertices_of_face(&self, _: usize) -> usize {
        3
    }

    fn position(&self, face: usize, vert: usize) -> [f32; 3] {
        self.vertex(face, vert).position
    }

    fn normal(&self, face: usize, vert: usize) -> [f32; 3] {
        self.vertex(face, vert).normal
    }

    fn tex_coord(&self, face: usize, vert: usize) -> [f32; 2] {
        self.vertex(face, vert).uv
    }

    fn set_tangent(
        &mut self,
        tangent: Option<bevy_mikktspace::TangentSpace>,
        face: usize,
        vert: usize,
    ) {
        let index = self.primitive.indices[face * 3 + vert] as usize;
        // A vertex shared by faces MikkTSpace gives different tangents keeps the last,
        // as every glTF importer does; files split vertices at texture seams.
        if let Some(t) = tangent {
            self.found[index] = Some(t.tangent_encoded());
        }
    }
}

/// The bytes one vertex takes on the GPU: 16 `f32`s, then its four joints as `u16`s, its
/// four weights as `f32`s and its second texture coordinates as two `f32`s.
pub const VERTEX_BYTES: u64 = 96;

fn too_large(what: &'static str, got: u64, limit: u64) -> ModelError {
    ModelError::TooLarge { what, got, limit }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sRGB byte found among thresholds is the one computed with `powf`. Every
    /// `STRIDE`th float from 0 to 1 is tried here; `JSTREAM_EVERY_FLOAT=1` tries all
    /// of them (about a billion, for a release build).
    #[test]
    fn an_srgb_byte_is_found_as_computed() {
        let stride = if std::env::var_os("JSTREAM_EVERY_FLOAT").is_some() {
            1
        } else {
            9973
        };
        let mut bits = 0u32;
        while bits <= 1.0f32.to_bits() {
            let c = f32::from_bits(bits);
            assert_eq!(encode_srgb(c), srgb_byte(c), "{c}");
            bits += stride;
        }
        for c in [
            -1.0,
            0.0,
            1.0,
            2.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            assert_eq!(encode_srgb(c), srgb_byte(c), "{c}");
        }
        // Each threshold and the float below it.
        for v in 1..=255u8 {
            let mut bits = 1.0f32.to_bits();
            let (mut lo, mut hi) = (0u32, bits);
            while lo < hi {
                bits = lo + (hi - lo) / 2;
                if srgb_byte(f32::from_bits(bits)) >= v {
                    hi = bits;
                } else {
                    lo = bits + 1;
                }
            }
            for c in [f32::from_bits(lo), f32::from_bits(lo.saturating_sub(1))] {
                assert_eq!(encode_srgb(c), srgb_byte(c), "{c}");
            }
        }
    }

    fn triangle(material: usize) -> Primitive {
        let v = |x, y| ModelVertex::new([x, y, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0]);
        Primitive {
            vertices: vec![v(0.0, 0.0), v(1.0, 0.0), v(0.0, 1.0)],
            indices: vec![0, 1, 2],
            material,
            names: Vec::new(),
            morph: None,
        }
    }

    /// A quad in the xy plane facing +z, as two triangles, with `uv` at its corners
    /// (0, 0), (1, 0), (1, 1) and (0, 1).
    fn quad(uv: impl Fn([f32; 2]) -> [f32; 2]) -> Primitive {
        let v = |x: f32, y: f32| ModelVertex::new([x, y, 0.0], [0.0, 0.0, 1.0], uv([x, y]));
        let mut p = Primitive {
            vertices: vec![v(0.0, 0.0), v(1.0, 0.0), v(1.0, 1.0), v(0.0, 1.0)],
            indices: vec![0, 1, 2, 0, 2, 3],
            material: 0,
            names: Vec::new(),
            morph: None,
        };
        for v in &mut p.vertices {
            v.tangent = [0.0; 4];
        }
        p
    }

    /// MikkTSpace: the tangent runs along increasing u, and `w` is the sign of the
    /// bitangent along increasing v against normal × tangent.
    #[test]
    fn tangents_follow_u_with_vs_side_in_w() {
        let mut p = quad(|xy| xy);
        compute_tangents(&mut p);
        for v in &p.vertices {
            assert!((v.tangent[0] - 1.0).abs() < 1e-5, "{:?}", v.tangent);
            assert!(v.tangent[1].abs() < 1e-5 && v.tangent[2].abs() < 1e-5);
            // v along +y, and normal (+z) × tangent (+x) is +y.
            assert_eq!(v.tangent[3], 1.0);
        }

        // u along -y, v along +x: normal × tangent is +x, along v.
        let mut p = quad(|[x, y]| [1.0 - y, x]);
        compute_tangents(&mut p);
        for v in &p.vertices {
            assert!((v.tangent[1] + 1.0).abs() < 1e-5, "{:?}", v.tangent);
            assert_eq!(v.tangent[3], 1.0);
        }

        // A mirrored map: v runs down y, against normal × tangent.
        let mut p = quad(|[x, y]| [x, 1.0 - y]);
        compute_tangents(&mut p);
        for v in &p.vertices {
            assert!((v.tangent[0] - 1.0).abs() < 1e-5, "{:?}", v.tangent);
            assert_eq!(v.tangent[3], -1.0);
        }
    }

    /// No usable texture coordinates: still a unit tangent perpendicular to the normal.
    #[test]
    fn a_vertex_without_texture_coordinates_gets_a_perpendicular_tangent() {
        let mut p = quad(|_| [0.0, 0.0]);
        compute_tangents(&mut p);
        for v in &p.vertices {
            let t = v.tangent;
            let length = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
            assert!((length - 1.0).abs() < 1e-5, "{t:?}");
            assert!(t[2].abs() < 1e-5, "{t:?}");
            assert!(t[3].abs() == 1.0);
        }
    }

    #[test]
    fn a_model_knows_its_bounds_and_gets_a_new_version() {
        let a = Model::new(vec![triangle(0)], vec![Material::default()], vec![]).unwrap();
        assert_eq!(a.bounds().min, [0.0, 0.0, 0.0]);
        assert_eq!(a.bounds().max, [1.0, 1.0, 0.0]);
        assert_eq!(a.triangles(), 1);
        let b = a.with_materials(|m| m.unlit = true);
        assert_ne!(a.version(), b.version());
        assert!(b.materials()[0].unlit);
    }

    /// A model lists each name its primitives are drawn for once, with the box
    /// around all of that name's primitives, in the order the file draws them.
    #[test]
    fn a_model_lists_its_named_objects_with_their_bounds() {
        let named = |name: &str, dx: f32| {
            let mut p = triangle(0);
            for v in &mut p.vertices {
                v.position[0] += dx;
            }
            p.names = vec![name.to_owned(), format!("{name}_mesh")];
            p
        };
        let model = Model::new(
            vec![
                named("hull", 0.0),
                named("wing", 2.0),
                named("hull", 5.0),
                triangle(0),
            ],
            vec![Material::default()],
            vec![],
        )
        .unwrap();
        let objects = model.objects();
        assert_eq!(objects.len(), 2);
        assert_eq!(objects[0].name, "hull");
        assert_eq!(objects[0].bounds.min, [0.0, 0.0, 0.0]);
        assert_eq!(objects[0].bounds.max, [6.0, 1.0, 0.0]);
        assert_eq!(objects[1].name, "wing");
        assert_eq!(objects[1].bounds.min, [2.0, 0.0, 0.0]);
        let plain = Model::new(vec![triangle(0)], vec![Material::default()], vec![]).unwrap();
        assert!(plain.objects().is_empty());
    }

    /// A pose moves and turns only its object's primitives, about the object's centre,
    /// and keeps the model's bounds, so its item doesn't rescale it.
    #[test]
    fn an_object_pose_moves_and_turns_only_that_object() {
        let named = |name: &str, dx: f32| {
            let mut p = triangle(0);
            for v in &mut p.vertices {
                v.position[0] += dx;
            }
            p.names = vec![name.to_owned()];
            p
        };
        let model = Model::new(
            vec![named("door", 0.0), named("wall", 4.0)],
            vec![Material::default()],
            vec![],
        )
        .unwrap();
        assert_eq!(model.with_object_poses(&[]), None);
        let rest = [("door".to_owned(), ObjectPose::default())];
        assert_eq!(model.with_object_poses(&rest), None);
        let pose = ObjectPose {
            offset: [0.0, 0.0, 2.0],
            rotation_deg: [0.0, 0.0, 90.0],
        };
        let posed = model
            .with_object_poses(&[("door".to_owned(), pose)])
            .expect("moved");
        assert_ne!(posed.version(), model.version());
        assert_eq!(posed.bounds(), model.bounds());
        let centre = model.objects()[0].bounds.center();
        for (before, after) in model.primitives()[0]
            .vertices
            .iter()
            .zip(&posed.primitives()[0].vertices)
        {
            // A quarter turn about z (x to y, y down) about the centre, then 2 along z.
            let rel = [0, 1, 2].map(|i| before.position[i] - centre[i]);
            let expected = [
                centre[0] - rel[1],
                centre[1] + rel[0],
                centre[2] + rel[2] + 2.0,
            ];
            for (got, want) in after.position.iter().zip(expected) {
                assert!((got - want).abs() < 1e-5, "{after:?}");
            }
            let n = [-before.normal[1], before.normal[0], before.normal[2]];
            for (got, want) in after.normal.iter().zip(n) {
                assert!((got - want).abs() < 1e-5);
            }
        }
        assert_eq!(posed.primitives()[1], model.primitives()[1]);
    }

    #[test]
    fn out_of_range_references_are_refused() {
        let mut bad = triangle(0);
        bad.indices = vec![0, 1, 3];
        assert!(matches!(
            Model::new(vec![bad], vec![Material::default()], vec![]),
            Err(ModelError::Index { index: 3, .. })
        ));
        assert!(matches!(
            Model::new(vec![triangle(1)], vec![Material::default()], vec![]),
            Err(ModelError::Material { material: 1, .. })
        ));
        let textured = Material {
            base_color_texture: Some(TextureRef::new(0)),
            ..Material::default()
        };
        assert!(matches!(
            Model::new(vec![triangle(0)], vec![textured], vec![]),
            Err(ModelError::Texture { texture: 0, .. })
        ));
        assert_eq!(
            Model::new(vec![], vec![Material::default()], vec![]),
            Err(ModelError::Empty)
        );
        let mut nan = triangle(0);
        nan.vertices[0].position[0] = f32::NAN;
        assert!(matches!(
            Model::new(vec![nan], vec![Material::default()], vec![]),
            Err(ModelError::NotFinite { .. })
        ));
    }

    #[test]
    fn textures_build_their_mips_down_to_one_texel() {
        let texture = ModelTexture::new(4, 2, vec![255; 32], TextureColor::Srgb).unwrap();
        let sizes: Vec<usize> = texture.levels().iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![32, 8, 4]);
        assert!(ModelTexture::new(2, 2, vec![0; 3], TextureColor::Linear).is_err());
        assert!(
            ModelTexture::new(
                MAX_TEXTURE_SIDE + 1,
                1,
                vec![0; 4 * 4097],
                TextureColor::Linear
            )
            .is_err()
        );
    }

    #[test]
    fn a_mip_of_srgb_averages_in_linear_light_and_ignores_transparent_colour() {
        // Black and white average to linear 0.5, which is sRGB 188, not 128.
        let rgba = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let texture = ModelTexture::new(2, 1, rgba, TextureColor::Srgb).unwrap();
        assert_eq!(texture.levels()[1], vec![188, 188, 188, 255]);
        // A transparent red texel lends no red.
        let rgba = vec![255, 0, 0, 0, 0, 0, 255, 255];
        let texture = ModelTexture::new(2, 1, rgba, TextureColor::Linear).unwrap();
        assert_eq!(texture.levels()[1], vec![0, 0, 255, 128]);
    }

    /// A transparent texel takes the colour of the texels that show near it, on every
    /// level, so filtering into it from them adds no other colour; its alpha stays 0.
    #[test]
    fn a_transparent_texel_takes_the_colour_that_shows_near_it() {
        // 4x2: opaque red, then transparent green; the right half wholly transparent.
        let red = [255, 0, 0, 255];
        let junk = [0, 255, 0, 0];
        let rgba = [red, junk, junk, junk, red, red, junk, junk].concat();
        let mut texture = ModelTexture::new(4, 2, rgba, TextureColor::Srgb).unwrap();
        texture.fill_transparent();
        let levels = texture.levels();
        for (level, texels) in levels.iter().enumerate() {
            for texel in texels.chunks_exact(4) {
                assert_eq!(texel[..3], [255, 0, 0], "level {level}: {texels:?}");
            }
        }
        assert_eq!(levels[0][7], 0, "alpha is kept");
        assert_eq!(levels[1], vec![255, 0, 0, 191, 255, 0, 0, 0]);
        // Wholly transparent: nothing to take, and nothing shows.
        let mut clear = ModelTexture::new(2, 2, junk.repeat(4), TextureColor::Srgb).unwrap();
        clear.fill_transparent();
        assert!(clear.levels()[0].chunks_exact(4).all(|t| t == [0, 0, 0, 0]));
    }

    /// A nearly transparent texel keeps its own colour only as much as it shows.
    #[test]
    fn a_nearly_transparent_texel_mixes_its_colour_by_its_alpha() {
        let rgba = [[255, 0, 0, 255], [0, 255, 0, 8]].concat();
        let mut texture = ModelTexture::new(2, 1, rgba, TextureColor::Srgb).unwrap();
        texture.fill_transparent();
        // Level 1 is red with 3% green in linear light (sRGB 252, 49); at alpha 8 of
        // 16 the texel keeps half its own green and takes half of that.
        let level = &texture.levels()[0];
        assert_eq!(texture.levels()[1][..3], [252, 49, 0]);
        assert_eq!(level[4..8], [126, 152, 0, 8], "{level:?}");
    }

    /// A texture whose alpha nothing reads averages every texel's colour alike: a
    /// transparent texel's colour is what an opaque material shows.
    #[test]
    fn a_mip_of_a_texture_whose_alpha_is_ignored_counts_every_colour() {
        let rgba = vec![255, 0, 0, 0, 0, 0, 255, 255];
        let texture =
            ModelTexture::with_alpha(2, 1, rgba, TextureColor::Linear, TextureAlpha::Ignored)
                .unwrap();
        assert_eq!(texture.levels()[1], vec![128, 0, 128, 128]);
    }

    #[test]
    fn a_rigged_model_is_bounded_where_its_rest_pose_places_it() {
        use rig::{Rest, Rig, RigNode, Slot};
        let mut moved = [0.0f64; 16];
        for i in [0, 5, 10, 15] {
            moved[i] = 1.0;
        }
        // The node stands 2 up (glTF's y up), so the scene's y is -2.
        let rig = Rig::new(
            vec![RigNode {
                parent: None,
                rest: Rest::Trs {
                    translation: [0.0, 2.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                },
            }],
            vec![Slot {
                node: 0,
                inverse_bind: moved,
            }],
            vec![],
        )
        .unwrap();
        let mut p = triangle(0);
        for v in &mut p.vertices {
            v.weights = [1.0, 0.0, 0.0, 0.0];
        }
        let rigged = Model::rigged(
            vec![p.clone()],
            vec![Material::default()],
            vec![],
            Some(Arc::new(rig)),
        )
        .unwrap();
        assert_eq!(rigged.bounds().min, [0.0, -2.0, 0.0]);
        assert_eq!(rigged.bounds().max, [1.0, -1.0, 0.0]);
        // A weighted vertex with no rig names a slot that doesn't exist.
        assert_eq!(
            Model::new(vec![p], vec![Material::default()], vec![]),
            Err(ModelError::Joint {
                primitive: 0,
                joint: 0,
                slots: 0
            })
        );
    }
}
