//! Source images: an uploaded RGBA8 buffer, or a texture already on this device.
//!
//! The composite pass samples with a linear filter. Filtering straight-alpha texels blends
//! the colour of fully transparent neighbours into an edge, which darkens it (a fringe), so
//! uploaded bytes are premultiplied once, on upload, in linear light: sRGB decode, then
//! RGB times alpha, stored as `Rgba16Float`. The conversion runs on the GPU
//! ([`crate::ingest`], ADR-0117 §2). Imported textures are sampled as they are:
//! straight sRGB (a captured frame), or premultiplied sRGB code values (a browser page),
//! which the shader converts to premultiplied linear after the filter.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use jstream_media::{FrameSize, VideoFrame, VideoFrameInfo};
use jstream_platform::{FrameSync, GpuFrame};

#[cfg(test)]
use crate::color::srgb_channel_to_linear;
use crate::error::RenderError;
use crate::gpu::Gpu;
use crate::ingest::{Ingest, Planes, Written};
use crate::mips::{MipFormat, Mips, Region};

/// How many mip chains an image keeps, one per crop it was placed in 3D or drawn small
/// with, the most recently used first. An animated crop makes a chain per crop, so older ones go.
const MAX_CHAINS: usize = 4;

/// The format uploaded images are stored in: premultiplied linear light.
pub(crate) const UPLOAD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The format a compact upload is stored in (ADR-0270): the same premultiplied linear
/// light encoded as sRGB, which the sampler decodes before it filters, in half the
/// memory. An upload's bytes are 8-bit sRGB, so a texel with alpha 1 holds the byte it
/// was given; a partly transparent one is within half a code value of its light.
pub(crate) const COMPACT_UPLOAD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The format of a composited scene placed as an image: the composite pass's own,
/// premultiplied linear light, the same as an upload.
pub(crate) const LAYER_FORMAT: wgpu::TextureFormat = UPLOAD_FORMAT;

/// The formats of a surface buffer's three layers on `gpu` (ADR-0170 decision 4,
/// ADR-0311): the shading normal folded into two half floats (octahedral), `1 / w` and
/// the flag that its reflection may be replaced, in half floats; the BRDF and the
/// roughness, which lie in 0 to 1, in 8-bit unorm; the reflected light in three small
/// floats (`Rg11b10Ufloat`) where the device can draw and multisample into them, else in
/// half floats. 16 bytes a pixel, or 20, rather than 24.
pub(crate) fn surface_formats(gpu: &Gpu) -> [wgpu::TextureFormat; 3] {
    [
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureFormat::Rgba8Unorm,
        if packs_reflected(gpu) {
            PACKED_LAYER_FORMAT
        } else {
            wgpu::TextureFormat::Rgba16Float
        },
    ]
}

/// Whether `gpu` draws a surface buffer's reflected light packed (`Rg11b10Ufloat`):
/// where it can render into the format and, wherever it multisamples a colour layer,
/// multisample and resolve that format too, so a multisampled surface is drawn at the
/// same samples.
fn packs_reflected(gpu: &Gpu) -> bool {
    if !packs_layers(gpu) {
        return false;
    }
    if !gpu
        .device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
    {
        return true;
    }
    let colour = gpu.adapter.get_texture_format_features(LAYER_FORMAT).flags;
    let packed = gpu
        .adapter
        .get_texture_format_features(wgpu::TextureFormat::Rg11b10Ufloat)
        .flags;
    [2, 4, 8]
        .into_iter()
        .filter(|&count| colour.sample_count_supported(count))
        .all(|count| packed.sample_count_supported(count))
}

/// The format of a packed layer (ADR-0311): three small floats in four bytes a texel,
/// half of [`LAYER_FORMAT`]'s eight, and no alpha, which reads as 1. Six bits of mantissa
/// hold each colour to within about 1.6 % of its value, and none is negative. Only a
/// picture opaque everywhere goes in one: a fully opaque sky backdrop.
pub(crate) const PACKED_LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg11b10Ufloat;

/// Whether `gpu` can draw into a packed layer ([`PACKED_LAYER_FORMAT`]).
pub(crate) fn packs_layers(gpu: &Gpu) -> bool {
    gpu.device
        .features()
        .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
}

/// A new packed layer ([`PACKED_LAYER_FORMAT`]), where the device can draw one, else a
/// [`layer`].
pub(crate) fn packed_layer(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
) -> Result<Image, RenderError> {
    let format = if packs_layers(maker.gpu) {
        PACKED_LAYER_FORMAT
    } else {
        LAYER_FORMAT
    };
    layer_of(maker, width, height, format)
}

/// The format of a depth layer: one channel, red, holding `1 / w` as a half
/// float, the same bits a colour layer's red held. It blends, so the larger value wins,
/// and it can be sampled as any float texture; green and blue read 0 and alpha 1.
pub(crate) const DEPTH_LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// How the composite shader reads an image's samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alpha {
    /// Premultiplied linear (uploads and rendered images). Filtering is exact at transparent edges.
    Premultiplied,
    /// Straight sRGB (imports). The shader premultiplies after the filter, which is exact
    /// where alpha is 1, as in a captured frame, and fringes at partly transparent edges.
    Straight,
    /// sRGB code values already multiplied by alpha (imports of a browser page, CEF's
    /// layout), sampled as raw `Unorm`. Filtering premultiplied texels keeps transparent
    /// edges clean; the shader then divides by alpha, decodes sRGB and multiplies by
    /// alpha again in linear light.
    PremultipliedSrgb,
    /// Opaque sRGB (imports of a captured frame), decoded by the sampler with alpha read
    /// as 1 whatever the texture holds, as the CPU capture path ignores it (#451).
    Opaque,
}

impl Alpha {
    /// The shaders' number for this mode: how they turn a filtered sample into
    /// premultiplied linear light.
    pub(crate) fn shader_mode(self) -> f32 {
        match self {
            Alpha::Premultiplied => 0.0,
            Alpha::Straight => 1.0,
            Alpha::PremultipliedSrgb => 2.0,
            Alpha::Opaque => 3.0,
        }
    }
}

/// Which [`crate::Compositor`] made an image. The image keeps a clone, so the allocation
/// the identity compares by cannot be reused while the image is alive.
#[derive(Clone, Debug, Default)]
pub(crate) struct Owner(Arc<()>);

impl Owner {
    pub(crate) fn is(&self, other: &Owner) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Everything an image needs from the compositor that makes it.
pub(crate) struct Maker<'a> {
    pub gpu: &'a Gpu,
    pub layout: &'a wgpu::BindGroupLayout,
    pub sampler: &'a wgpu::Sampler,
    pub owner: &'a Owner,
    pub ingest: &'a Mutex<Option<Ingest>>,
    /// Whether uploads are made compact ([`COMPACT_UPLOAD_FORMAT`]).
    pub compact: bool,
}

/// A sampled image on the compositor's device.
///
/// The bind group is created once, with the compositor's linear sampler, so a frame that
/// redraws the same images does not allocate one. An image only draws in the
/// [`crate::Compositor`] that made it; another one refuses it with
/// [`RenderError::Invalid`].
///
/// A clone shares the same texture, so a filter can read a layer the caller keeps (a
/// scene that a `scene_mask` reads); the texture lives until its last clone is dropped.
#[derive(Clone)]
pub struct Image {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    /// The size it is placed at ([`Self::extent`]).
    extent: (u32, u32),
    alpha: Alpha,
    owner: Owner,
    sync: Option<Arc<dyn FrameSync>>,
    /// The render-target view of a layer, kept so drawing into it again allocates no
    /// view. `None` for uploads and imports, which are never drawn into.
    target: Option<wgpu::TextureView>,
    /// How many times the texels have changed: an upload rewritten, a layer drawn into,
    /// or an import given a new frame ([`Self::mark_changed`]). A mip chain is rebuilt
    /// when this moved since its last build (ADR-0050 decision 5), so once per change,
    /// however many calls draw it.
    generation: Arc<AtomicU64>,
    /// The last frame an import was given, by its hold and its info, so the same frame
    /// given again is not a change. A platform may hand out one hold for every frame it
    /// writes into a texture (the Windows capture ring keeps one per slot), so the hold
    /// alone can't tell frames apart; the info carries the presentation time. `Weak`, so
    /// the allocation it compares by can't be reused while it is held here.
    last_frame: Option<(Weak<dyn FrameSync>, VideoFrameInfo)>,
    /// Mip chains, one per crop the image was placed in 3D with, most recently used
    /// first, at most [`MAX_CHAINS`].
    mips: Arc<Mutex<Vec<Arc<Mips>>>>,
    /// An upload's bind group for the conversion that writes it ([`crate::ingest`]);
    /// `None` for every other image.
    ingest: Option<Written>,
    /// The size of the frame an upload holds, which its texture can be smaller than
    /// (#1139), or of the picture a layer drawn smaller stands for (ADR-0249); the
    /// texture's own size for every other image.
    full: (u32, u32),
    /// The most of the frame's resolution a draw needed since [`Self::take_need`] last
    /// read it, as `f32` bits: 1 is every texel of [`Self::full`], 0.25 a quarter each
    /// way, infinity a 3D placement. 0 when nothing drew it.
    need: Arc<AtomicU32>,
    /// The texels a layer's last [`crate::Compositor::render_into`] can have drawn
    /// anything into, everything else transparent, with the [`Self::generation`] it was
    /// drawn at (#1070). Only that generation's: any other write moves the generation on
    /// ([`Self::mark_changed`]), and the bounds go with it. `None` when unknown.
    content: Arc<Mutex<Option<(u64, Region)>>>,
    /// What a layer's last [`crate::Compositor::render_into`] drew into it
    /// ([`Self::drawn_as`]).
    drawn: Arc<Mutex<Option<crate::compositor::Drawn>>>,
    /// The part of a canvas a model's layer holds, when it holds only part of it
    /// ([`Self::window`]).
    window: Option<Window>,
    /// Whether every texel's alpha is 1 whatever the image shows ([`Self::is_opaque`]).
    /// Shared with its clones, as a rewrite can change it.
    opaque: Arc<AtomicBool>,
}

/// Where a layer that holds only part of its canvas sits on it (ADR-0251): a model's
/// layer drawn only over the box its model can cover. The layer stands for
/// [`Image::extent`] canvas pixels from `x`, `y`; [`crate::Placement::Layer`] places it
/// there, and [`crate::Compositor::draw_model`] draws the model as the whole canvas's
/// camera sees it, cut to that part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    /// The part's left edge, in canvas pixels.
    pub x: u32,
    /// The part's top edge, in canvas pixels.
    pub y: u32,
    /// The whole canvas's width and height.
    pub canvas: (u32, u32),
}

/// What an image held when it was looked at ([`Image::seen`]): which image, and how many
/// times its texels had changed. It doesn't keep the image's texture alive, and it never
/// matches another image, even one made where a dropped one was. Two are equal when
/// they are of one image with the same texels.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The counter the image and its clones share. `Weak`, so the allocation it compares
    /// by can't be reused while this is held.
    image: Weak<AtomicU64>,
    generation: u64,
}

impl Seen {
    /// Whether `image` is the one this was taken of, with nothing written to it since.
    pub fn still(&self, image: &Image) -> bool {
        *self == image.seen()
    }
}

impl PartialEq for Seen {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.image, &other.image) && self.generation == other.generation
    }
}

/// What an image covered when it was looked at ([`Image::outline`]): which image, the
/// sizes it is placed by, and how many times its texels had changed, unless it is
/// opaque. Two are equal when a draw that keeps only where the image's alpha is at least
/// one half, such as a shadow map's or a view depth's, would draw both the same: an
/// opaque image covers its whole rectangle whatever it shows, so a new frame of a live
/// picture doesn't change it.
#[derive(Clone, Debug)]
pub struct Outline {
    /// The counter the image and its clones share, as [`Seen`] holds it.
    image: Weak<AtomicU64>,
    /// How many times the texels had changed; `None` for an opaque image.
    generation: Option<u64>,
    size: (u32, u32),
    extent: (u32, u32),
    full: (u32, u32),
    window: Option<Window>,
}

impl PartialEq for Outline {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.image, &other.image)
            && self.generation == other.generation
            && self.size == other.size
            && self.extent == other.extent
            && self.full == other.full
            && self.window == other.window
    }
}

impl Image {
    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The size the compositor places it at, in source pixels: what an item's crop and a
    /// legacy transform's scale count in, and whose aspect ratio a fit mode keeps. The
    /// texture is sampled across it. It is the image's own size unless
    /// [`Self::set_extent`] gave another.
    pub fn extent(&self) -> (u32, u32) {
        self.extent
    }

    /// Places the image as if it were `extent`, for an image drawn with more pixels than
    /// the size it stands for: a source drawn sharp for an item that shows it enlarged
    /// (ADR-0073, docs/adr/0073-sources-drawn-at-their-shown-size.md).
    pub fn set_extent(&mut self, extent: FrameSize) {
        self.extent = (extent.width(), extent.height());
    }

    /// The part of its canvas a layer holds ([`Window`]), or `None` for one that holds
    /// all of it from its top-left, as every image does unless [`Self::set_window`] says
    /// otherwise.
    pub fn window(&self) -> Option<Window> {
        self.window
    }

    /// Makes the image stand for the part `window` of its canvas, its
    /// [`Self::extent`] wide and high, or for all of it with `None`.
    pub fn set_window(&mut self, window: Option<Window>) {
        self.window = window;
    }

    /// The sampled texture. For an uploaded or rendered image it is `Rgba16Float` holding
    /// premultiplied linear light; for an imported one it is the texture that was given.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    pub(crate) fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Says that the texels changed where this crate can't see it: the platform wrote a
    /// new frame into an imported texture. A 3D placement's mip chains are rebuilt from
    /// the image only after a change (ADR-0050 decision 5), so the caller marks each new
    /// frame. [`crate::ResourceCache::import`] does this for each new frame it hands an
    /// import (not for the same frame shown again); [`crate::Compositor::rewrite_rgba8`]
    /// and [`crate::Compositor::render_into`] mark an upload and a layer themselves. An
    /// image never placed in 3D ignores it.
    pub fn mark_changed(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// This frame drew nothing into the layer. A composite that still places it trims
    /// it away, so an undrawn model layer cannot leave a rectangle of stale texels.
    pub fn mark_undrawn(&self) {
        self.mark_changed();
        self.set_content(Some(Region {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        }));
    }

    /// The layer may hold a picture at any texel. A filter reads all of it, and a
    /// composite does not trim it to a smaller box.
    pub fn mark_everywhere(&self) {
        self.set_content(None);
    }

    /// Records the texels the write that just marked a change ([`Self::mark_changed`])
    /// drew into, all others transparent: `None` when they may be anywhere.
    pub(crate) fn set_content(&self, content: Option<Region>) {
        let generation = self.generation();
        *self.content.lock().unwrap_or_else(PoisonError::into_inner) =
            content.map(|region| (generation, region));
    }

    /// Whether the last write named the texels that can be other than transparent.
    /// `false` means they may be anywhere, so a filter reads the whole image.
    pub fn names_its_content(&self) -> bool {
        self.content().is_some()
    }

    /// Whether that named region is empty. A composite then draws none of the image.
    pub fn content_is_empty(&self) -> bool {
        self.content().is_some_and(crate::wipe::is_empty)
    }

    /// The texels outside of which the image is transparent, when its last write said
    /// so ([`Self::set_content`]) and nothing has changed it since.
    pub(crate) fn content(&self) -> Option<Region> {
        let generation = self.generation();
        self.content
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .filter(|(drawn_at, _)| *drawn_at == generation)
            .map(|(_, region)| region)
    }

    /// What the last [`crate::Compositor::render_into`] into this layer drew, for it
    /// to read and replace (ADR-0194).
    pub(crate) fn drawn_as(&self) -> std::sync::MutexGuard<'_, Option<crate::compositor::Drawn>> {
        self.drawn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many times the texels have changed, as [`Self::mark_changed`] counts them.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// What the image holds now, to ask later whether it still does ([`Seen::still`]).
    pub fn seen(&self) -> Seen {
        Seen {
            image: Arc::downgrade(&self.generation),
            generation: self.generation(),
        }
    }

    /// Whether every texel's alpha is 1 whatever the image shows: an import of a captured
    /// frame ([`crate::Compositor::import_opaque`]), or an upload last written from a CPU
    /// video frame, which is read as opaque.
    pub fn is_opaque(&self) -> bool {
        self.alpha == Alpha::Opaque || self.opaque.load(Ordering::Relaxed)
    }

    /// What the image covers now ([`Outline`]): as [`Self::seen`], but new texels of an
    /// opaque image don't change it.
    pub fn outline(&self) -> Outline {
        Outline {
            image: Arc::downgrade(&self.generation),
            generation: (!self.is_opaque()).then(|| self.generation()),
            size: (self.width, self.height),
            extent: self.extent,
            full: self.full,
            window: self.window,
        }
    }

    /// What tells this image and its clones from every other: the counter they share.
    /// A `Weak` to it remembers the image without keeping its texture.
    pub(crate) fn identity(&self) -> &Arc<AtomicU64> {
        &self.generation
    }

    /// The mip chain of `region` starting `skip` levels down, held as `format`, made by
    /// `make` the first time it is asked for. The chain stays on the image, and goes
    /// when the image does or when [`MAX_CHAINS`] newer ones pushed it out.
    pub(crate) fn chain(
        &self,
        (region, skip): (Region, u32),
        format: MipFormat,
        make: impl FnOnce() -> Mips,
    ) -> Arc<Mips> {
        let mut chains = self.mips.lock().unwrap_or_else(PoisonError::into_inner);
        let found = chains.iter().position(|chain| {
            chain.region() == region && chain.skip() == skip && chain.format() == format
        });
        let chain = match found {
            Some(index) => chains.remove(index),
            None => Arc::new(make()),
        };
        chains.insert(0, Arc::clone(&chain));
        chains.truncate(MAX_CHAINS);
        chain
    }

    /// About how many bytes the textures made for this image take besides its own: its
    /// mip chains and their panoramas' blurred levels ([`texture_bytes`] each). For
    /// the GPU memory log.
    pub(crate) fn attached_bytes(&self) -> u64 {
        let chains = self.mips.lock().unwrap_or_else(PoisonError::into_inner);
        chains
            .iter()
            .map(|chain| {
                texture_bytes(&chain.whole.0)
                    + chain
                        .blurred
                        .get()
                        .map_or(0, |blurred| texture_bytes(&blurred.whole.0))
            })
            .sum()
    }

    /// How many times the image's mip chains were built in all, 0 without one.
    #[cfg(test)]
    pub(crate) fn mip_builds(&self) -> u64 {
        self.chain_builds().1
    }

    /// How many chains the image keeps, and how many builds they recorded in all.
    #[cfg(test)]
    pub(crate) fn chain_builds(&self) -> (usize, u64) {
        let chains = self.mips.lock().unwrap_or_else(PoisonError::into_inner);
        (
            chains.len(),
            chains.iter().map(|chain| chain.builds()).sum(),
        )
    }

    /// How many levels down each chain the image keeps starts, the most recently used
    /// first.
    #[cfg(test)]
    pub(crate) fn chain_skips(&self) -> Vec<u32> {
        let chains = self.mips.lock().unwrap_or_else(PoisonError::into_inner);
        chains.iter().map(|chain| chain.skip()).collect()
    }

    /// The texture format of each chain the image keeps, the most recently used first.
    #[cfg(test)]
    pub(crate) fn chain_formats(&self) -> Vec<wgpu::TextureFormat> {
        let chains = self.mips.lock().unwrap_or_else(PoisonError::into_inner);
        chains.iter().map(|chain| chain.whole.0.format()).collect()
    }

    pub(crate) fn alpha(&self) -> Alpha {
        self.alpha
    }

    /// The size of the frame an upload holds: its texture's, or larger when it was
    /// uploaded smaller than its frame ([`crate::ResourceCache::upload_drawn`]), or a
    /// layer drawn smaller than its picture ([`crate::ResourceCache::layer_drawn`]).
    pub(crate) fn full(&self) -> (u32, u32) {
        self.full
    }

    /// Sets [`Self::full`], for a layer drawn with fewer texels than the picture it
    /// stands for ([`crate::ResourceCache::layer_drawn`]), so its draws' needs count in
    /// that picture's resolution.
    pub(crate) fn set_full(&mut self, full: (u32, u32)) {
        self.full = full;
    }

    /// Notes that a draw sampled `texels_per_pixel` of the texture's texels per canvas
    /// pixel along its less minified axis (infinity for a 3D placement, which needs them
    /// all): it needed that much of [`Self::full`]'s resolution.
    pub(crate) fn record_draw(&self, texels_per_pixel: f32) {
        let held = self.width as f32 / self.full.0.max(1) as f32;
        let need = if texels_per_pixel > 0.0 {
            held / texels_per_pixel
        } else {
            f32::INFINITY
        };
        // A non-negative float's bits order as it does, so the largest need wins.
        if need >= 0.0 {
            self.need.fetch_max(need.to_bits(), Ordering::Relaxed);
        }
    }

    /// The most resolution a draw needed since the last call ([`Self::record_draw`]),
    /// and starts counting again: 0 when nothing drew the image.
    pub(crate) fn take_need(&self) -> f32 {
        f32::from_bits(self.need.swap(0, Ordering::Relaxed))
    }

    pub(crate) fn owner(&self) -> &Owner {
        &self.owner
    }

    pub(crate) fn sync(&self) -> Option<&Arc<dyn FrameSync>> {
        self.sync.as_ref()
    }

    /// Drops the hold staged on each frame that draws the image: the cache attaches a
    /// frame's hold only while that frame uses the import ([`Self::set_frame`]).
    pub(crate) fn clear_sync(&mut self) {
        self.sync = None;
    }

    /// Attaches `frame`'s hold, staged on each frame that draws the image, and counts a
    /// change ([`Self::mark_changed`]) unless it is the frame last given: the same hold with
    /// the same info, as [`GpuFrame`]'s equality has it. A source repeating its last
    /// frame is not a change; a new frame in the same texture under the same hold is.
    pub(crate) fn set_frame(&mut self, frame: &GpuFrame) {
        let sync = frame.sync();
        let same = self.last_frame.as_ref().is_some_and(|(hold, info)| {
            std::ptr::addr_eq(hold.as_ptr(), Arc::as_ptr(sync)) && info == frame.info()
        });
        if !same {
            self.mark_changed();
            self.last_frame = Some((Arc::downgrade(sync), *frame.info()));
        }
        self.sync = Some(Arc::clone(sync));
    }

    /// Whether this is an import ([`import`]) read with `alpha`.
    pub(crate) fn is_import_as(&self, alpha: Alpha) -> bool {
        alpha != Alpha::Premultiplied && self.alpha == alpha
    }

    /// The view a layer is drawn into; `None` unless the image is a colour layer
    /// ([`layer`]). A depth layer has none here, so nothing draws colour into one.
    pub(crate) fn target(&self) -> Option<&wgpu::TextureView> {
        self.target.as_ref().filter(|_| !self.is_depth_layer())
    }

    /// The view a depth layer is drawn into; `None` unless the image is one
    /// ([`depth_layer`]).
    pub(crate) fn depth_target(&self) -> Option<&wgpu::TextureView> {
        self.target.as_ref().filter(|_| self.is_depth_layer())
    }

    /// Whether this is a depth layer ([`crate::Compositor::depth_layer`]): one channel
    /// holding `1 / w`, which only the depth draws write.
    pub fn is_depth_layer(&self) -> bool {
        self.target.is_some() && self.texture.format() == DEPTH_LAYER_FORMAT
    }

    /// Whether this is an upload, which [`rewrite`] can refill in place.
    pub(crate) fn is_upload(&self) -> bool {
        self.alpha == Alpha::Premultiplied
            && self.target.is_none()
            && matches!(self.texture.format(), UPLOAD_FORMAT | COMPACT_UPLOAD_FORMAT)
            && self.ingest.is_some()
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("extent", &self.extent)
            .field("window", &self.window)
            .field("format", &self.texture.format())
            .field("alpha", &self.alpha)
            .field("synced", &self.sync.is_some())
            .finish_non_exhaustive()
    }
}

pub(crate) fn upload(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Image, RenderError> {
    upload_into(maker, width, height, rgba, (width, height))
}

/// [`upload`] into a texture of `to` texels, the frame's size or smaller each way: each
/// texel averages the frame's under it (#1139). The image is placed at the frame's size.
pub(crate) fn upload_into(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    rgba: &[u8],
    to: (u32, u32),
) -> Result<Image, RenderError> {
    check_bytes(width, height, rgba)?;
    upload_planes(maker, &Planes::straight(width, height, rgba), to)
}

/// [`upload`] of a CPU video frame read as opaque ([`Planes::opaque`]).
pub(crate) fn upload_frame(maker: &Maker<'_>, frame: &VideoFrame) -> Result<Image, RenderError> {
    let planes = Planes::opaque(frame)?;
    let to = (planes.width(), planes.height());
    upload_planes(maker, &planes, to)
}

/// [`upload_frame`] into a texture of `to` texels, the frame's size or smaller each way,
/// as [`upload_into`] holds one. The image is placed at the frame's size.
pub(crate) fn upload_frame_into(
    maker: &Maker<'_>,
    frame: &VideoFrame,
    to: (u32, u32),
) -> Result<Image, RenderError> {
    upload_planes(maker, &Planes::opaque(frame)?, to)
}

fn upload_planes(
    maker: &Maker<'_>,
    planes: &Planes<'_>,
    to: (u32, u32),
) -> Result<Image, RenderError> {
    let full = (planes.width(), planes.height());
    let (width, height) = to;
    if width == 0 || height == 0 {
        return Err(RenderError::Invalid {
            what: "image",
            detail: format!("size is {width}x{height}; both dimensions must be non-zero"),
        });
    }
    check_dimension(maker.gpu, width, height)?;
    // A compact upload is drawn into; a full one written as storage.
    let (format, written) = if maker.compact {
        (
            COMPACT_UPLOAD_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
    } else {
        (UPLOAD_FORMAT, wgpu::TextureUsages::STORAGE_BINDING)
    };
    let texture = maker.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("jstream-render-image"),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // `COPY_SRC` so a test can read back what the conversion wrote.
        usage: wgpu::TextureUsages::TEXTURE_BINDING | written | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut ingest = maker.ingest.lock().unwrap_or_else(PoisonError::into_inner);
    let ingest = match &mut *ingest {
        Some(ingest) => ingest,
        empty => empty.insert(Ingest::new(maker.gpu)?),
    };
    let bind = ingest.written(maker.gpu, &texture);
    ingest.convert(maker.gpu, &bind, planes, to)?;
    let mut image = finish(maker, texture, width, height, Alpha::Premultiplied, None);
    image.ingest = Some(bind);
    image.full = full;
    image.extent = full;
    image.opaque.store(planes.is_opaque(), Ordering::Relaxed);
    Ok(image)
}

/// Uploads `texels` (RGBA, row-major, `width * height` of them) as `Rgba16Float` exactly
/// as given, each channel clamped to `0..=1`, and samples them as premultiplied. For data
/// that is not colour, such as a colour lookup table (`filter::assets`).
pub(crate) fn upload_unit_f16(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    texels: &[[f32; 4]],
) -> Result<Image, RenderError> {
    upload_f16(maker, (width, height), texels, |v| {
        f16_bits(v.clamp(0.0, 1.0))
    })
}

/// [`upload_unit_f16`] with each channel clamped to the half float's finite range
/// instead: for data a test hands a pass, such as a signed normal.
#[cfg(test)]
pub(crate) fn upload_any_f16(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    texels: &[[f32; 4]],
) -> Result<Image, RenderError> {
    upload_f16(maker, (width, height), texels, f16_signed_bits)
}

/// [`upload_any_f16`], but a channel that is infinite or NaN is held as one: for a test
/// that hands a pass a texel a highlight overflowed.
#[cfg(test)]
pub(crate) fn upload_raw_f16(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    texels: &[[f32; 4]],
) -> Result<Image, RenderError> {
    upload_f16(maker, (width, height), texels, |v| {
        if v.is_nan() {
            0x7e00
        } else if v.is_infinite() {
            if v > 0.0 { 0x7c00 } else { 0xfc00 }
        } else {
            f16_signed_bits(v)
        }
    })
}

/// Uploads `texels` as `Rgba16Float`, each channel's bits as `bits` makes them.
fn upload_f16(
    maker: &Maker<'_>,
    (width, height): (u32, u32),
    texels: &[[f32; 4]],
    bits: fn(f32) -> u16,
) -> Result<Image, RenderError> {
    if width == 0 || height == 0 || texels.len() as u64 != u64::from(width) * u64::from(height) {
        return Err(RenderError::Invalid {
            what: "image",
            detail: format!("{} texels for a {width}x{height} image", texels.len()),
        });
    }
    check_dimension(maker.gpu, width, height)?;
    let texture = maker.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("jstream-render-data"),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: UPLOAD_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = texels
        .iter()
        .flatten()
        .flat_map(|v| bits(*v).to_le_bytes())
        .collect();
    maker.gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 8),
            rows_per_image: Some(height),
        },
        extent(width, height),
    );
    Ok(finish(
        maker,
        texture,
        width,
        height,
        Alpha::Premultiplied,
        None,
    ))
}

/// Refills an uploaded `image` with new bytes of the frame size it holds
/// ([`Image::full`]), in place, at its texture's size. The write is ordered after every
/// submit already on the queue, so frames that sampled the old contents still see them.
pub(crate) fn rewrite(maker: &Maker<'_>, image: &Image, rgba: &[u8]) -> Result<(), RenderError> {
    let (width, height) = image.full;
    check_bytes(width, height, rgba)?;
    rewrite_planes(maker, image, &Planes::straight(width, height, rgba))
}

/// [`rewrite`] with a CPU video frame read as opaque ([`Planes::opaque`]).
pub(crate) fn rewrite_frame(
    maker: &Maker<'_>,
    image: &Image,
    frame: &VideoFrame,
) -> Result<(), RenderError> {
    rewrite_planes(maker, image, &Planes::opaque(frame)?)
}

fn rewrite_planes(
    maker: &Maker<'_>,
    image: &Image,
    planes: &Planes<'_>,
) -> Result<(), RenderError> {
    let bind = match &image.ingest {
        Some(bind) if image.owner.is(maker.owner) && image.is_upload() => bind,
        _ => {
            return Err(RenderError::Invalid {
                what: "image",
                detail: "only an upload made by this compositor can be rewritten".into(),
            });
        }
    };
    if (planes.width(), planes.height()) != image.full {
        return Err(RenderError::Invalid {
            what: "image",
            detail: format!(
                "a {}x{} frame can't refill a {}x{} upload",
                planes.width(),
                planes.height(),
                image.full.0,
                image.full.1
            ),
        });
    }
    let mut ingest = maker.ingest.lock().unwrap_or_else(PoisonError::into_inner);
    let ingest = match &mut *ingest {
        Some(ingest) => ingest,
        empty => empty.insert(Ingest::new(maker.gpu)?),
    };
    ingest.convert(maker.gpu, bind, planes, (image.width, image.height))?;
    image.opaque.store(planes.is_opaque(), Ordering::Relaxed);
    image.mark_changed();
    Ok(())
}

fn check_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<(), RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::Invalid {
            what: "image",
            detail: format!("size is {width}x{height}; both dimensions must be non-zero"),
        });
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(RenderError::ImageBytes {
            width,
            height,
            len: rgba.len(),
            expected: usize::MAX,
        })?;
    if rgba.len() != expected {
        return Err(RenderError::ImageBytes {
            width,
            height,
            len: rgba.len(),
            expected,
        });
    }
    Ok(())
}

/// An import of `texture` read with `alpha`, `Straight`, `Opaque` or `PremultipliedSrgb`.
/// A straight or opaque import must be `Rgba8UnormSrgb` or `Bgra8UnormSrgb`, so sampling
/// decodes it; a premultiplied one `Rgba8Unorm` or `Bgra8Unorm`, so sampling returns the
/// code values the shader unpremultiplies before decoding.
pub(crate) fn import(
    maker: &Maker<'_>,
    texture: wgpu::Texture,
    sync: Option<Arc<dyn FrameSync>>,
    alpha: Alpha,
) -> Result<Image, RenderError> {
    use wgpu::TextureFormat as F;
    let format = texture.format();
    let accepted = match alpha {
        Alpha::Straight | Alpha::Opaque => {
            matches!(format, F::Rgba8UnormSrgb | F::Bgra8UnormSrgb)
        }
        Alpha::PremultipliedSrgb => matches!(format, F::Rgba8Unorm | F::Bgra8Unorm),
        Alpha::Premultiplied => false,
    };
    if !accepted {
        return Err(RenderError::UnsupportedFormat { format });
    }
    let width = texture.width();
    let height = texture.height();
    if texture.dimension() != wgpu::TextureDimension::D2
        || texture.sample_count() != 1
        || texture.size().depth_or_array_layers != 1
        || !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return Err(RenderError::UnsupportedTexture {
            detail: format!(
                "{width}x{height} {:?}, {} sample(s), usage {:?}",
                texture.dimension(),
                texture.sample_count(),
                texture.usage()
            ),
        });
    }
    check_dimension(maker.gpu, width, height)?;
    Ok(finish(maker, texture, width, height, alpha, sync))
}

pub(crate) fn import_frame(maker: &Maker<'_>, frame: &GpuFrame) -> Result<Image, RenderError> {
    import(
        maker,
        frame.texture().clone(),
        Some(Arc::clone(frame.sync())),
        Alpha::Straight,
    )
}

/// A new layer: a texture [`crate::Compositor::render_into`] composites into, placed as
/// an image. Its contents are undefined until the first composite.
pub(crate) fn layer(maker: &Maker<'_>, width: u32, height: u32) -> Result<Image, RenderError> {
    layer_of(maker, width, height, LAYER_FORMAT)
}

/// A new layer of a surface buffer: layer `n` (0 to 2) of the three
/// [`crate::Compositor::draw_model_surface`] and the shared pass write, in
/// [`surface_formats`]`[n]`.
pub(crate) fn surface_layer(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    n: usize,
) -> Result<Image, RenderError> {
    let format =
        surface_formats(maker.gpu)
            .get(n)
            .copied()
            .ok_or_else(|| RenderError::Invalid {
                what: "layer",
                detail: format!("a surface buffer has three layers, not layer {n}"),
            })?;
    layer_of(maker, width, height, format)
}

/// A new depth layer: a one-channel texture
/// [`crate::Compositor::render_view_depth`] and [`crate::Compositor::draw_model_depth`]
/// draw `1 / w` into, read as any image. Its contents are undefined until the first draw.
pub(crate) fn depth_layer(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
) -> Result<Image, RenderError> {
    layer_of(maker, width, height, DEPTH_LAYER_FORMAT)
}

fn layer_of(
    maker: &Maker<'_>,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Result<Image, RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::Invalid {
            what: "layer",
            detail: format!("size is {width}x{height}; both dimensions must be non-zero"),
        });
    }
    check_dimension(maker.gpu, width, height)?;
    let texture = maker.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(if format == DEPTH_LAYER_FORMAT {
            "jstream-render-depth-layer"
        } else {
            "jstream-render-layer"
        }),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // `COPY_SRC` for a blend mode that reads what is below the item (ADR-0082),
        // which no draw into a depth layer does.
        usage: if format == DEPTH_LAYER_FORMAT {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
        },
        view_formats: &[],
    });
    let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut image = finish(maker, texture, width, height, Alpha::Premultiplied, None);
    image.target = Some(target);
    Ok(image)
}

fn finish(
    maker: &Maker<'_>,
    texture: wgpu::Texture,
    width: u32,
    height: u32,
    alpha: Alpha,
    sync: Option<Arc<dyn FrameSync>>,
) -> Image {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = maker
        .gpu
        .device
        .create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-image"),
            layout: maker.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(maker.sampler),
                },
            ],
        });
    Image {
        texture,
        bind_group,
        width,
        height,
        extent: (width, height),
        alpha,
        owner: maker.owner.clone(),
        last_frame: None,
        sync,
        target: None,
        generation: Arc::new(AtomicU64::new(0)),
        mips: Arc::new(Mutex::new(Vec::new())),
        ingest: None,
        full: (width, height),
        need: Arc::new(AtomicU32::new(0)),
        content: Arc::new(Mutex::new(None)),
        drawn: Arc::new(Mutex::new(None)),
        window: None,
        opaque: Arc::new(AtomicBool::new(false)),
    }
}

fn check_dimension(gpu: &Gpu, width: u32, height: u32) -> Result<(), RenderError> {
    let limit = gpu.max_texture_dimension_2d;
    if width > limit || height > limit {
        Err(RenderError::TooLarge {
            what: "image",
            width,
            height,
            limit,
        })
    } else {
        Ok(())
    }
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// Straight sRGB RGBA8 to premultiplied linear `Rgba16Float` texels, little-endian.
///
/// RGB is decoded with the sRGB transfer, then multiplied by alpha. Alpha is linear in the
/// source and stays so. A fully transparent texel becomes all zero whatever its RGB was.
///
/// The CPU reference for the GPU conversion ([`crate::ingest`]), which tests compare
/// with: it reads each texel's four halves from [`PremultiplyTable`].
#[cfg(test)]
pub(crate) fn premultiply_to_f16(rgba: &[u8]) -> Vec<u8> {
    let table = PremultiplyTable::get();
    let mut out = vec![0; rgba.len() / 4 * 8];
    for (texel, px) in out.chunks_exact_mut(8).zip(rgba.chunks_exact(4)) {
        let row = table.row(px[3]);
        let halves = [
            row[usize::from(px[0])],
            row[usize::from(px[1])],
            row[usize::from(px[2])],
            table.alpha[usize::from(px[3])],
        ];
        for (half, bits) in texel.chunks_exact_mut(2).zip(halves) {
            half.copy_from_slice(&bits.to_le_bytes());
        }
    }
    out
}

/// Every half [`premultiply_to_f16`] can write, built once per process: for each alpha
/// `a` and channel byte `c`, `f16(linear(c / 255) * a / 255)`, and for each alpha the
/// half of `a / 255`: about 128 KiB.
#[cfg(test)]
struct PremultiplyTable {
    /// Indexed by `a * 256 + c`.
    color: Vec<u16>,
    alpha: [u16; 256],
}

#[cfg(test)]
impl PremultiplyTable {
    fn get() -> &'static PremultiplyTable {
        static TABLE: std::sync::OnceLock<PremultiplyTable> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            let linear: [f32; 256] =
                std::array::from_fn(|i| srgb_channel_to_linear(i as f32 / 255.0));
            let mut color = Vec::with_capacity(256 * 256);
            for a in 0..=255u8 {
                let a = f32::from(a) / 255.0;
                color.extend(linear.iter().map(|&c| f16_bits(c * a)));
            }
            PremultiplyTable {
                color,
                alpha: std::array::from_fn(|a| f16_bits(a as f32 / 255.0)),
            }
        })
    }

    /// The halves of the 256 channel bytes at alpha `a`.
    fn row(&self, a: u8) -> &[u16] {
        let start = usize::from(a) * 256;
        &self.color[start..start + 256]
    }
}

/// Rewrites `image`, a data image of [`upload_unit_f16`] at `width` by `height`, with
/// `bytes`: its texels as little-endian `f16` RGBA, each channel 0 to 1 (see
/// [`unit_f16_bytes`]). Writes nothing for bytes of another length.
pub(crate) fn rewrite_unit_f16(gpu: &Gpu, image: &Image, bytes: &[u8]) {
    let (width, height) = (image.width(), image.height());
    if bytes.len() as u64 != u64::from(width) * u64::from(height) * 8 {
        return;
    }
    gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: image.texture(),
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 8),
            rows_per_image: Some(height),
        },
        extent(width, height),
    );
    // As every write of an image's texels is (ADR-0194 decision 5).
    image.mark_changed();
}

/// Writes `value`, clamped to 0 to 1 (a NaN as 0), as the little-endian `f16` of a data
/// image's channel into `out` (two bytes).
pub(crate) fn unit_f16_bytes(value: f32, out: &mut [u8]) {
    let value = if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    };
    out.copy_from_slice(&f16_bits(value).to_le_bytes());
}

/// IEEE 754 binary16 bits of `value`, rounded to nearest, ties to even.
///
/// Only for finite values in `0..=1` ([`premultiply_to_f16`]'s and [`unit_f16_bytes`]'s),
/// so there is no sign, overflow, infinity or NaN to handle.
pub(crate) fn f16_bits(value: f32) -> u16 {
    debug_assert!((0.0..=1.0).contains(&value), "{value} is outside 0..=1");
    f16_magnitude(value)
}

/// [`f16_bits`] of any finite `value` a half float holds: its sign, then its magnitude.
#[cfg(test)]
fn f16_signed_bits(value: f32) -> u16 {
    let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
    sign | f16_magnitude(value.abs().min(65504.0))
}

/// The binary16 bits of `value`, finite, not negative and at most 65504.
fn f16_magnitude(value: f32) -> u16 {
    let bits = value.to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7f_ffff;
    let (full, shift) = if exponent >= 1 {
        // Normal in binary16: rebias the exponent and drop 13 mantissa bits.
        ((exponent as u32) << 23 | mantissa, 13)
    } else if exponent >= -10 {
        // Subnormal in binary16: the implicit leading 1 becomes a mantissa bit.
        (mantissa | 0x80_0000, (14 - exponent) as u32)
    } else {
        // Below half the smallest subnormal (2^-25), including zero: rounds to zero.
        return 0;
    };
    let kept = full >> shift;
    let rest = full & ((1 << shift) - 1);
    let half = 1 << (shift - 1);
    // A carry out of the mantissa moves into the exponent, which is the correct result.
    let rounded = if rest > half || (rest == half && kept & 1 == 1) {
        kept + 1
    } else {
        kept
    };
    rounded as u16
}

/// About how many bytes `texture` takes: each level and layer at its format's texel
/// size (a block-compressed format's block size, per texel, which overstates it), times
/// its samples.
pub(crate) fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    let size = texture.size();
    let texel = u64::from(texture.format().block_copy_size(None).unwrap_or(4));
    let samples = u64::from(texture.sample_count());
    (0..texture.mip_level_count())
        .map(|level| {
            let side = |n: u32| u64::from((n >> level).max(1));
            side(size.width) * side(size.height) * u64::from(size.depth_or_array_layers)
        })
        .sum::<u64>()
        * texel
        * samples
}

#[cfg(test)]
mod tests {
    use super::{Owner, f16_bits, premultiply_to_f16};

    /// [`premultiply_to_f16`] computed texel by texel, as it was before the table.
    fn premultiply_reference(rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(rgba.len() * 2);
        for px in rgba.chunks_exact(4) {
            let a = f32::from(px[3]) / 255.0;
            let linear = |c: u8| super::srgb_channel_to_linear(f32::from(c) / 255.0);
            for value in [linear(px[0]) * a, linear(px[1]) * a, linear(px[2]) * a, a] {
                out.extend_from_slice(&f16_bits(value).to_le_bytes());
            }
        }
        out
    }

    #[test]
    fn the_table_writes_the_same_bits_as_computing_each_texel() {
        // Every channel byte at every alpha: 256 texels per alpha, one per byte.
        let rgba: Vec<u8> = (0..=255u8)
            .flat_map(|a| (0..=255u8).flat_map(move |c| [c, c.wrapping_add(85), 255 - c, a]))
            .collect();
        assert_eq!(premultiply_to_f16(&rgba), premultiply_reference(&rgba));
    }

    /// binary16 bits to f32, written independently of [`f16_bits`].
    fn decode(bits: u16) -> f32 {
        let exponent = i32::from((bits >> 10) & 0x1f);
        let mantissa = f32::from(bits & 0x3ff);
        if exponent == 0 {
            mantissa * 2f32.powi(-24)
        } else {
            (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15)
        }
    }

    fn texel(bytes: &[u8], channel: usize) -> f32 {
        decode(u16::from_le_bytes([
            bytes[channel * 2],
            bytes[channel * 2 + 1],
        ]))
    }

    #[test]
    fn f16_known_values() {
        assert_eq!(f16_bits(0.0), 0x0000);
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(0.25), 0x3400);
        // Smallest normal and smallest subnormal.
        assert_eq!(f16_bits(2f32.powi(-14)), 0x0400);
        assert_eq!(f16_bits(2f32.powi(-24)), 0x0001);
        // Half of the smallest subnormal ties to even (zero); just above rounds up.
        assert_eq!(f16_bits(2f32.powi(-25)), 0x0000);
        assert_eq!(f16_bits(2f32.powi(-25) * 1.5), 0x0001);
        // 1 - 2^-12 is halfway between 0x3bff (odd) and 1.0; ties to even goes up.
        assert_eq!(f16_bits(1.0 - 2f32.powi(-12)), 0x3c00);
        // 0.5 + 2^-12 is halfway between 0x3800 (even) and 0x3801; it stays down.
        assert_eq!(f16_bits(0.5 + 2f32.powi(-12)), 0x3800);
    }

    #[test]
    fn f16_round_trips_within_half_an_ulp() {
        // Every value an upload can produce: linear(r/255) * a/255, and alpha itself.
        for r in 0..=255u16 {
            let linear = super::srgb_channel_to_linear(f32::from(r) / 255.0);
            for a in 0..=255u16 {
                let value = linear * f32::from(a) / 255.0;
                let got = decode(f16_bits(value));
                // Half an ulp: 2^-11 relative for normals, 2^-25 absolute below them.
                let tolerance = (value * 2f32.powi(-11)).max(2f32.powi(-25));
                assert!((got - value).abs() <= tolerance, "{value} encoded as {got}");
            }
        }
    }

    #[test]
    fn transparent_texels_premultiply_to_zero_and_opaque_ones_keep_their_colour() {
        let bytes = premultiply_to_f16(&[255, 0, 0, 255, 255, 255, 255, 0]);
        assert_eq!(bytes.len(), 16);
        assert_eq!(
            [0, 1, 2, 3].map(|c| texel(&bytes[..8], c)),
            [1.0, 0.0, 0.0, 1.0]
        );
        assert!(bytes[8..].iter().all(|b| *b == 0), "{:?}", &bytes[8..]);
    }

    #[test]
    fn premultiplication_happens_after_the_srgb_decode() {
        // sRGB 188 is about 0.5029 linear; at alpha 128 (0.502) that is about 0.2524.
        let bytes = premultiply_to_f16(&[188, 188, 188, 128]);
        let a = 128.0 / 255.0;
        let expected = super::srgb_channel_to_linear(188.0 / 255.0) * a;
        assert!((texel(&bytes, 0) - expected).abs() < 1e-3);
        assert!((texel(&bytes, 3) - a).abs() < 1e-3);
    }

    #[test]
    fn owners_compare_by_identity() {
        let one = Owner::default();
        let other = Owner::default();
        assert!(one.is(&one.clone()));
        assert!(!one.is(&other));
    }
}
