//! The compositor: composite in FP16 linear light, then resolve to straight sRGB.
//!
//! **A frame, in order.**
//! 1. *Upload* (`ingest.rs`), when an image or its version is new: the bytes are copied as
//!    they are and one compute dispatch writes premultiplied linear texels. Imports are
//!    sampled as they are.
//! 2. *Mips* (`mips.rs`), for each source a visible 3D item, or a 2D item drawn small,
//!    samples, rebuilt only when the image changed.
//! 3. *Composite.* One render pass clears the FP16 target to the background (premultiplied
//!    linear) and draws each visible item as a convex polygon, a triangle fan of up to
//!    five vertices whose `w` makes the UVs perspective-correct. The fragment shader
//!    clamps the UV to the item's bounds, converts the image's alpha mode to premultiplied
//!    linear, and multiplies by opacity and edge coverage. The pipeline is the item's
//!    blend mode's; a mode that reads the backdrop ends the pass, copies the texels under
//!    the item into the backdrop, and draws it in a new pass. Runs of items that share a
//!    camera with depth sorting are drawn far to near; there is no depth buffer unless an
//!    item carries a model's depth or the pass resumes over models drawn into the scene
//!    depth. No cull, so a negative scale still draws.
//! 4. *Resolve.* One fullscreen triangle into the `Rgba8UnormSrgb` output: un-premultiply
//!    and store, the format encoding sRGB. A GPU starts the pass cleared; a software
//!    adapter starts it loaded, sparing a clear that costs about 0.5 ms a 1080p frame.
//! 5. *Readback*, only when asked: a map and a pack into tight RGBA8, which waits on the
//!    GPU. The tick that feeds an encoder uses a `ReadbackRing` instead (`readback.rs`).
//! 6. *NV12* (`convert/`), when the caller records it.
//!
//! Composite and resolve are one command buffer and one submit. `FrameSync::stage` runs
//! for every distinct hold the scene samples after every step that can fail, under the
//! queue's `SubmitLock` from the first stage through the submit, and the submit ends by
//! moving each staged texture to `PRESENT`. The holds are let go after the submit, so no
//! platform texture is kept busy between frames. The output texture is the compositor's
//! own and the next `render` overwrites it.
//!
//! **Shortcuts that never change a pixel.**
//! - *One whole layer.* A scene whose only item is a canvas-sized premultiplied layer laid
//!   texel for texel at opacity 1 in `normal` (what a filter chain hands back) skips the
//!   composite: one pass reads the layer and writes the output, within one 8-bit step.
//! - *A layer that still holds its draw* (`holds`): `render_into` keeps what it last drew
//!   (the vertices byte for byte, each image with its count of writes, its modes, chains,
//!   background and space), and when nothing has changed records nothing and marks
//!   nothing. So every write into an image's texels must mark it (`Image::mark_changed`).
//! - *Only what changed* (`changed`): over a transparent background, a redraw of up to 8
//!   boxes of under half the layer makes each box transparent and draws what reaches it,
//!   bit for bit the same as a whole redraw.
//! - *Content bounds.* A layer drawn over a transparent background keeps the box its items
//!   could reach, so a 2D placement draws only that part of its quad, and filters and
//!   models over it cost that box, not the canvas.
//!
//! **Blending space** (`set_blending`). In `linear`, the target holds premultiplied linear
//! light. In `srgb`, items draw sRGB-encoded (the `ENCODED` override), so the same blend
//! states give a browser's composite, and one decode pass after a layer's last item leaves
//! it linear; a frame's own target is decoded by its resolve. The curves are written so
//! that 1 encodes and decodes to exactly 1, so white survives nested scenes.
//!
//! **Nested scenes** are not walked here: `render_image` and `render_into` stop after the
//! composite and leave an `Rgba16Float` layer, read as premultiplied, so nothing is
//! quantised to 8 bits between levels. The layer must be this compositor's, the canvas
//! size, and not placed by the scene drawn into it.
//!
//! **What is kept, and when it goes.** Targets are kept per size (the size last rendered
//! at, and up to 3 others for 240 renders, about 25 MB a set at 1080p); the vertex buffer
//! only grows. What the compositor keeps to draw models with (depth, multisampled, surface
//! and anti-aliasing targets, the frame bind group holding shadow maps, depth of field's
//! layers) and the scene depth targets go once no draw has used them for `IDLE_TICKS`
//! (240) calls of `end_tick`, which the engine makes after each tick's last submit; the
//! backdrop that blend modes read shrinks back on the same clock. So turning a 3D option
//! off frees what it held within seconds. `end_tick` also logs the allocator's bytes
//! (`gpu memory`, and by allocation label) when the reserve moved by 64 MiB or more. A
//! compositor that draws now and then calls `let_go_of_kept` once idle.
//!
//! **Errors from other threads.** On a shared context the uncaptured-error slot is per
//! device, so an error another thread raised is taken by whichever compositor's `render`
//! comes next. `keeping_own_errors` makes a compositor push wgpu's error scopes around its
//! own calls instead (the preview and snapshot threads use it), so neither compositor's
//! errors fail the other's frames.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jstream_platform::FrameSync;

use crate::blend::{self, BlendPipelines, Layouts, Steps};
use crate::color::{self, premultiplied_linear, premultiplied_srgb};
use crate::error::RenderError;
use crate::filter::{self, FilterClock, VideoFilter};
use crate::gpu::{Faults, Gpu, OpenOptions};
use crate::image::{self, Alpha, Image, Maker, Owner};
use crate::ingest::Ingest;
use crate::mips::{MAX_SKIP, MipFormat, MipPipelines, Mips, Region};
use crate::model::{
    CardDraw, DepthOf, GpuModel, ModelDepth, ModelDraw, ModelRuntime, Panoramas, SharedModel,
};
use crate::panorama_blur::{BlurPipeline, Blurred};
use crate::place::{self, MAX_VERTICES, Shape};
use crate::scene::{Output, Placement, Scene, Snapshot};
use crate::wipe::Wipe;
use jstream_protocol::{BlendMode, Blending};

/// Bytes from one vertex to the next: 29 `f32`s (position, UV, opacity, alpha mode, `w`,
/// the item's five edge lines of three each, its UV bounds, and its camera's depth of
/// field with the shape's largest blur), tightly packed. wgpu only needs the stride and attribute offsets to be
/// multiples of 4.
pub(crate) const VERTEX_STRIDE: u64 = 116;
/// How many texels a 2D item's canvas pixel spans, along its more minified axis, past
/// which it samples a mip chain. One
/// bilinear tap reads a 2×2 texel footprint, so drawn smaller it skips texels and fine
/// detail aliases. Against a box-filtered reference on lavapipe a chain is better from
/// about 1.1 (mean error 3.2 against 4.7 with one level), at 1.2 (3.1 against 5.5) and
/// much better at 2 (6 against 10). Up to this an item drawn nearly at its size stays
/// on the one level, which costs no chain.
const MINIFIED: f32 = 1.15;

/// The most vertices one item draws: a five-vertex polygon as a fan of three triangles.
const MAX_VERTICES_PER_ITEM: u32 = 3 * (MAX_VERTICES as u32 - 2);

#[derive(Clone)]
struct Draw {
    index: usize,
    first_vertex: u32,
    vertex_count: u32,
    /// A 3D item's mip chain, of its crop of its image, which it
    /// samples instead of the image.
    mips: Option<Arc<Mips>>,
    blend: BlendMode,
    /// For a mode that reads the backdrop, the target's texels it covers, which are
    /// copied into the backdrop before it draws.
    rect: Option<Rect>,
    /// Whether it is a premultiplied linear image of the canvas's size laid over the
    /// whole canvas texel for texel, opaque and in `normal`: a scene of that alone is
    /// resolved straight from the image ([`Compositor::record_layer_resolve`]).
    whole: bool,
    /// The target's texels it can touch ([`covered`]), `None` when it is off the target.
    reach: Option<Rect>,
}

/// What a layer's last [`Compositor::render_into`] drew into it, kept on the layer
/// ([`Image::drawn_as`]) so the same draw of unchanged images is not made again.
#[derive(Default)]
pub(crate) struct Drawn {
    /// The layer's generation once it was drawn: any write since moves it on.
    at: u64,
    blending: Blending,
    background: [u32; 4],
    /// The vertices as they were written: each item's place, texture coordinates,
    /// opacity, alpha mode, edges and blur.
    vertices: Vec<u8>,
    draws: Vec<DrawnDraw>,
}

/// One draw of a [`Drawn`]: what its vertices don't say.
#[derive(PartialEq)]
struct DrawnDraw {
    first_vertex: u32,
    vertex_count: u32,
    /// The image and the texels it held.
    image: image::Seen,
    /// Its mip chain, by identity: kept weakly, so no other chain takes its place.
    mips: Option<WeakMips>,
    blend: BlendMode,
    rect: Option<Rect>,
    reach: Option<Rect>,
}

/// A mip chain remembered without keeping it, equal only to itself.
struct WeakMips(std::sync::Weak<Mips>);

impl PartialEq for WeakMips {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl DrawnDraw {
    fn of(draw: &Draw, item: &crate::Item<'_>) -> Self {
        Self {
            first_vertex: draw.first_vertex,
            vertex_count: draw.vertex_count,
            image: item.image.seen(),
            mips: draw
                .mips
                .as_ref()
                .map(|mips| WeakMips(Arc::downgrade(mips))),
            blend: draw.blend,
            rect: draw.rect,
            reach: draw.reach,
        }
    }

    /// Whether it draws what `other` does, wherever in the vertex buffer each is.
    fn shows(&self, other: &Self) -> bool {
        self.image == other.image
            && self.mips == other.mips
            && self.blend == other.blend
            && self.rect == other.rect
    }

    /// Its vertices' bytes in `vertices`, the buffer it was built into.
    fn bytes<'a>(&self, vertices: &'a [u8]) -> &'a [u8] {
        let stride = VERTEX_STRIDE as usize;
        let first = self.first_vertex as usize * stride;
        vertices
            .get(first..first + self.vertex_count as usize * stride)
            .unwrap_or(&[])
    }
}

/// Adds `rect` to `patches`, joined with every box there it shares a texel with, so
/// the boxes stay apart.
fn join(patches: &mut Vec<Rect>, mut rect: Rect) {
    while let Some(met) = patches.iter().position(|at| at.meets(rect)) {
        rect = rect.union(patches.swap_remove(met));
    }
    patches.push(rect);
}

/// A background colour as the bits compared for [`Drawn`].
fn background_bits(color: crate::Color) -> [u32; 4] {
    [color.r, color.g, color.b, color.a].map(f32::to_bits)
}

/// Texels of the target: `x`, `y`, `width`, `height`, none of them past its edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Rect {
    /// Whether the two share a texel.
    fn meets(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    /// The smallest rectangle holding both.
    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

/// The most boxes a layer is redrawn in ([`Compositor::changed`]): with more changed
/// places than this the whole layer is drawn.
const MAX_PATCHES: usize = 8;

/// How many sets of targets of sizes other than the last one rendered at are kept.
pub(crate) const SPARE_TARGETS: usize = 3;

/// How many renders a set of targets is kept for after the last render into it: a few
/// seconds of an output's picture and a preview's, and long enough for a preview that
/// gives way to the outputs to come back to its own.
pub(crate) const SPARE_RENDERS: u64 = 240;

/// How many ticks ([`Compositor::end_tick`]) a target or buffer the compositor keeps
/// for itself between draws stays after the last draw that used it: a few seconds of
/// frames, so a pass turned off, a model removed or anti-aliasing turned down frees its
/// memory soon after, while a draw that skips a frame or two keeps its own.
pub(crate) const IDLE_TICKS: u64 = 240;

/// The copy of what is below an item that the modes reading it sample. It
/// grows to the largest target that reads it, so targets of different sizes in one frame
/// share it, each copying to the same texels it reads from. Every `IDLE_TICKS` ticks it is
/// let go if no draw since needed all of it ([`Compositor::end_tick`]).
struct Backdrop {
    /// The most texels each way a scene asked for since [`Compositor::end_tick`] last
    /// looked: a backdrop larger than that is let go, so one grown for a large draw
    /// shrinks back once no draw needs it.
    asked: (u32, u32),
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
}

/// What a scene pass with a model's depth draws with, made the
/// first time a scene has one: the blend pipelines of each space, tested against the
/// depth target (`tested`, for items that test) or not (`untested`, for a model's own
/// layer), and the pipeline that writes a model's depth.
struct DepthPipelines {
    tested: [BlendPipelines; 2],
    untested: [BlendPipelines; 2],
    writer: wgpu::RenderPipeline,
}

/// A scene pass's depth target, of the canvas size it was made for. The texture is
/// kept with the view: the pass samples it after drawing, and dropping the texture
/// while a later submit still holds the view is a use of a freed GPU resource.
struct SceneDepth {
    size: (u32, u32),
    /// [`Compositor::ticks`] when a scene last drew with it.
    used: u64,
    /// wgpu 30's `TextureView` owns its `Texture` (`texture_view.rs`), so the view
    /// keeps the image alive for every submit that attaches it.
    view: wgpu::TextureView,
}

struct Targets {
    width: u32,
    height: u32,
    /// For a set kept aside, [`Compositor::renders`] when it was last rendered into.
    used: u64,
    /// The FP16 texture, which a backdrop copies from.
    working: wgpu::Texture,
    working_view: wgpu::TextureView,
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    resolve_bind: wgpu::BindGroup,
}

/// Draws one scene on a wgpu device.
///
/// Build it with [`Self::open`] when the platform has no GPU interop, or with
/// [`Self::on_context`] on the device `jstream-platform` opened. Images uploaded or
/// imported here are the only ones [`Self::render`] samples; an image from another
/// compositor is [`RenderError::Invalid`].
pub struct Compositor {
    gpu: Gpu,
    owner: Owner,
    sampler: wgpu::Sampler,
    image_layout: wgpu::BindGroupLayout,
    blends: BlendPipelines,
    /// Adds a model's view depth layer to a scene's view depth ([`crate::Item::depth`]).
    depth_copier: wgpu::RenderPipeline,
    /// The same, drawing into an sRGB-encoded target.
    encoded_blends: BlendPipelines,
    /// The composite shader, which [`DepthPipelines`] are built from when first needed.
    composite_shader: wgpu::ShaderModule,
    depth_pipelines: Option<DepthPipelines>,
    /// The depth target of the scene being drawn, when it places a model's depth
    /// ([`crate::Item::depth`]); `None` for a scene that doesn't. Kept between scenes of
    /// one size.
    scene_depth: Option<SceneDepth>,
    /// The scene depth of the size drawn before the current one, kept so a frame that
    /// draws two sizes of 3D pass (its canvas and a reflection probe's faces) doesn't make
    /// one again for each.
    spare_scene_depth: Option<SceneDepth>,
    /// Whether the scene [`Self::load`] prepared draws with `scene_depth`.
    depth_on: bool,
    /// The next composite loads the target's colour and depth instead of clearing
    /// them, and tests depth even when no item carries its own ([`Self::render_over`]).
    resume: bool,
    /// The space every scene this compositor draws mixes in.
    blending: Blending,
    backdrop: Option<Backdrop>,
    resolve_layout: wgpu::BindGroupLayout,
    /// The resolve's input: the working target and a nearest sampler, since sampling
    /// it costs a software renderer less than loading its texels.
    resolve_input: wgpu::BindGroupLayout,
    resolve_sampler: wgpu::Sampler,
    resolve: wgpu::RenderPipeline,
    /// The resolve of a working target left sRGB-encoded (`fs_encoded`).
    resolve_encoded: wgpu::RenderPipeline,
    /// Decodes an sRGB-encoded target back to linear light, from the backdrop.
    decode: wgpu::RenderPipeline,
    /// Resolves a scene that is one whole layer straight from the layer (`fs_layer`),
    /// with the background and the space it is laid over in in `over`.
    resolve_layer: wgpu::RenderPipeline,
    over: wgpu::Buffer,
    over_bind: wgpu::BindGroup,
    /// Whether the last [`Self::render`] resolved straight from a layer.
    #[cfg(test)]
    resolved_layer: bool,
    /// The targets of the size last rendered at.
    targets: Option<Targets>,
    /// The targets of the other sizes rendered at lately, so a tick that renders at two
    /// sizes (an output's picture and a preview's) makes no texture: at most
    /// [`SPARE_TARGETS`], each let go [`SPARE_RENDERS`] renders after its last.
    spare: Vec<Targets>,
    /// How many times [`Self::render`] has readied its targets.
    renders: u64,
    /// How many ticks [`Self::end_tick`] has ended: what the compositor keeps for itself
    /// is let go [`IDLE_TICKS`] after the last tick that used it.
    ticks: u64,
    /// The allocator reserve [`Self::log_gpu_memory`] last logged.
    logged_reserve: u64,
    /// What [`Self::note_cache_bytes`] last said the caller's cache holds, for the log.
    cache_bytes: u64,
    /// How many sets of targets were made, for tests.
    #[cfg(test)]
    targets_made: usize,
    /// How many [`Self::render_into`] calls left their layer as it was, for tests.
    #[cfg(test)]
    kept_layers: usize,
    /// The boxes of its layer the [`Self::render_into`] under way redraws, when it
    /// redraws less than all of it ([`Self::changed`]). Kept for its capacity.
    patches: Vec<Rect>,
    /// How many texels the last [`Self::render_into`] redrew as boxes, 0 when it drew
    /// the whole layer or none of it, for tests.
    #[cfg(test)]
    patched_texels: u32,
    vertices: Vec<u8>,
    vertex_buffer: wgpu::Buffer,
    draws: Vec<Draw>,
    /// The texels the prepared draws can reach, or `None` when they reach none.
    drawn: Option<Rect>,
    /// The order a 3D scene's items draw in, kept to reuse its
    /// allocation: each item's depth along the camera's axis and its index.
    order: Vec<(f64, usize)>,
    /// The holds staged for the submit being built, and their textures, which the
    /// submit hands back to the platform (`PRESENT`) after its last use.
    staged: Vec<(Arc<dyn FrameSync>, wgpu::Texture)>,
    filters: filter::Runtime,
    /// Writes transparent over part of a layer, in place of clearing all of it.
    wipe: Wipe,
    mip_pipelines: MipPipelines,
    /// What the chains of items placed in 3D or drawn small and of models' live
    /// textures are held as ([`Self::set_compact_textures`]). A panorama's is always
    /// [`MipFormat::Full`].
    mip_format: MipFormat,
    /// What makes a panorama's blurred reflections, made with the first one.
    panorama_blur: std::sync::OnceLock<BlurPipeline>,
    models: ModelRuntime,
    /// Depth of field on models: its passes and the layers a model with depth
    /// of field is drawn into first, made on first use.
    model_focus: ModelFocusRun,
    /// The depth a model's own layer goes behind, the view depth of its
    /// scene's other models, kept with the tick it was last used at while its size holds.
    model_behind: Option<(Image, u64)>,
    /// The sky backdrop's pipeline, built the first time one draws.
    sky: Option<crate::sky::SkyRuntime>,
    /// The ground's pipeline, built the first time one draws.
    ground: Option<crate::ground::GroundRuntime>,
    /// The reflection probes' resampling pipeline, built the first
    /// time a probe resamples.
    probe: Option<crate::probe::ProbeRuntime>,
    /// How long the last [`Self::render`] waited for its readback.
    readback_wait: std::time::Duration,
    /// Times effect-pack passes once [`Self::time_passes`] asked, on a device that can
    /// (`timer.rs`).
    timer: Option<crate::timer::PassTimer>,
    /// The CPU frame conversion, built on the first upload. Behind a lock
    /// because uploads take `&self`; only the thread drawing with the compositor takes it.
    ingest: Mutex<Option<Ingest>>,
    /// Whether each call collects its own uncaptured wgpu errors ([`Self::keeping_own_errors`])
    /// instead of leaving them to the device's shared slot.
    own_errors: bool,
}

/// Where a call's uncaptured wgpu errors go.
enum Errors {
    /// The device's handler, which keeps the first for [`Compositor::take_error`].
    Shared,
    /// Error scopes this thread pushed for the call, which catch every error it raises.
    Scoped(Scopes),
}

/// The scopes of one call. Fields drop in order, so the innermost scope is popped first
/// when a call returns early, as wgpu requires.
struct Scopes {
    validation: wgpu::ErrorScopeGuard,
    internal: wgpu::ErrorScopeGuard,
    out_of_memory: wgpu::ErrorScopeGuard,
}

impl Errors {
    /// Opens scopes on `device` when `own`.
    fn open(device: &wgpu::Device, own: bool) -> Self {
        if !own {
            return Self::Shared;
        }
        let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        Self::Scoped(Scopes {
            validation,
            internal,
            out_of_memory,
        })
    }

    /// Pops the scopes, innermost first: the first error any of them caught. `None` for
    /// [`Errors::Shared`], whose errors are taken from the device's slot instead.
    fn end(self) -> Option<String> {
        let Self::Scoped(scopes) = self else {
            return None;
        };
        let Scopes {
            validation,
            internal,
            out_of_memory,
        } = scopes;
        let validation = crate::gpu::scope_error(validation);
        let internal = crate::gpu::scope_error(internal);
        let out_of_memory = crate::gpu::scope_error(out_of_memory);
        validation.or(internal).or(out_of_memory)
    }

    /// `result`, or [`RenderError::Uncaptured`] for an error the call's scopes caught
    /// when it succeeded. A shared-slot call's errors stay in the slot, for the next
    /// `render`.
    fn close<T>(self, result: Result<T, RenderError>) -> Result<T, RenderError> {
        let caught = self.end();
        let value = result?;
        match caught {
            Some(detail) => Err(RenderError::Uncaptured { detail }),
            None => Ok(value),
        }
    }
}

/// Uploads 3D models for the [`Compositor`] that made it
/// ([`Compositor::model_uploader`]), on whichever thread calls it. Cheap to clone.
#[derive(Clone)]
pub struct ModelUploader {
    kit: Arc<crate::model::UploadKit>,
    own_errors: bool,
}

impl ModelUploader {
    /// Uploads `model` as [`Compositor::upload_model`] does. It submits nothing: what it
    /// wrote goes with the next submit on the compositor's queue, so the model can be
    /// drawn as soon as this returns.
    ///
    /// # Errors
    /// What [`Compositor::upload_model`] reports.
    pub fn upload(&self, model: &jstream_media::model::Model) -> Result<GpuModel, RenderError> {
        let errors = Errors::open(self.kit.device(), self.own_errors);
        errors.close(self.kit.upload(model))
    }
}

impl Compositor {
    /// Opens a device and compiles the compositor pipelines.
    ///
    /// # Errors
    /// [`RenderError::NoAdapter`] when nothing can be created, and [`RenderError::Device`]
    /// when an adapter refuses the device.
    pub fn open(options: OpenOptions) -> Result<Self, RenderError> {
        Ok(Self::new(Gpu::open(options)?))
    }

    /// Pipelines on the platform's device. The context's own drop order is unchanged:
    /// this only clones the device, queue and adapter.
    pub fn on_context(ctx: &jstream_platform::GpuContext) -> Self {
        Self::new(Gpu::from_context(ctx))
    }

    /// This compositor, with each call collecting the uncaptured wgpu errors it raises
    /// itself: error scopes on the calling thread around the call, so they come
    /// back as that call's [`RenderError::Uncaptured`] and never reach the device's
    /// shared slot, and `render` no longer takes the slot. For a compositor that shares
    /// a context with another one that renders on another thread (the preview's, the
    /// snapshot thread's, beside the program stage's): wgpu keeps one uncaptured-error
    /// handler per device, so without it either one's error fails the other's next
    /// frame. wgpu's error scopes are per thread, so the other threads' errors still
    /// reach the slot, and a loss is still seen by [`Self::lost`].
    #[must_use]
    pub fn keeping_own_errors(mut self) -> Self {
        self.own_errors = true;
        self
    }

    /// Uploads tightly packed straight-alpha sRGB RGBA8.
    ///
    /// The bytes are premultiplied in linear light on the GPU and stored as
    /// `Rgba16Float`, so the linear filter cannot darken transparent edges. This thread
    /// only copies them into a buffer and records the conversion.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] for a zero dimension, [`RenderError::ImageBytes`] when
    /// `rgba` is not `width * height * 4` bytes, and [`RenderError::TooLarge`] when a
    /// side exceeds the adapter limit.
    pub fn upload_rgba8(&self, width: u32, height: u32, rgba: &[u8]) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::upload(&self.maker(), width, height, rgba))
    }

    /// [`Self::upload_rgba8`] into a texture of `to` texels, smaller than the frame each
    /// way or its size, placed at the frame's size: each texel is the mean of the
    /// frame's texels under it, in premultiplied linear light.
    pub(crate) fn upload_rgba8_into(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
        to: (u32, u32),
    ) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::upload_into(&self.maker(), width, height, rgba, to))
    }

    /// Samples `texture`, which must already be on this device: 2D, one sample,
    /// `Rgba8UnormSrgb` or `Bgra8UnormSrgb`, with `TEXTURE_BINDING`. `sync` is staged
    /// on each frame that draws the image.
    ///
    /// The texture is read as straight alpha and premultiplied after filtering. That is
    /// exact for an opaque texture, such as a captured frame. Where alpha is between 0
    /// and 1 a scaled, rotated or off-pixel edge picks up a dark fringe; upload such
    /// sources with [`Self::upload_rgba8`] instead.
    ///
    /// # Errors
    /// [`RenderError::UnsupportedFormat`], [`RenderError::UnsupportedTexture`] or
    /// [`RenderError::TooLarge`].
    pub fn import(
        &self,
        texture: wgpu::Texture,
        sync: Option<Arc<dyn FrameSync>>,
    ) -> Result<Image, RenderError> {
        self.import_as(texture, sync, Alpha::Straight)
    }

    /// Samples `texture`, as [`Self::import`] does, but holding sRGB code values already
    /// multiplied by alpha, as a browser page paints (CEF's layout). It must be
    /// `Rgba8Unorm` or `Bgra8Unorm`, so sampling does not decode it.
    ///
    /// The texels are filtered premultiplied, so transparent edges keep no fringe, then
    /// divided by alpha, decoded from sRGB and multiplied by alpha again in linear light.
    /// Filtering the code values rather than linear light differs from an upload only
    /// where the filter mixes texels of different colour.
    ///
    /// # Errors
    /// As for [`Self::import`].
    pub fn import_premultiplied(
        &self,
        texture: wgpu::Texture,
        sync: Option<Arc<dyn FrameSync>>,
    ) -> Result<Image, RenderError> {
        self.import_as(texture, sync, Alpha::PremultipliedSrgb)
    }

    /// Samples `texture`, as [`Self::import`] does, reading every texel's alpha as 1:
    /// for a captured frame, whose alpha means nothing (a display or window capture can
    /// deliver alpha below 1 under some drivers or HDR modes), so it draws as the CPU
    /// capture path does, which ignores alpha.
    ///
    /// # Errors
    /// As for [`Self::import`].
    pub fn import_opaque(
        &self,
        texture: wgpu::Texture,
        sync: Option<Arc<dyn FrameSync>>,
    ) -> Result<Image, RenderError> {
        self.import_as(texture, sync, Alpha::Opaque)
    }

    /// [`Self::import`], [`Self::import_premultiplied`] or [`Self::import_opaque`], by
    /// `alpha`.
    pub(crate) fn import_as(
        &self,
        texture: wgpu::Texture,
        sync: Option<Arc<dyn FrameSync>>,
        alpha: Alpha,
    ) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::import(&self.maker(), texture, sync, alpha))
    }

    /// [`Self::import`] of a [`jstream_platform::GpuFrame`], keeping its [`FrameSync`] hold.
    ///
    /// # Errors
    /// As for [`Self::import`].
    pub fn import_frame(&self, frame: &jstream_platform::GpuFrame) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::import_frame(&self.maker(), frame))
    }

    /// Composites `scene`. When `readback` is set, the output carries a CPU copy.
    ///
    /// Readback waits on the GPU. A tick that only feeds an encoder leaves it false.
    /// Does not wait on the control plane and does no file or network I/O (R-RT-002).
    /// Bind groups live on the [`Image`]s; the vertex buffer and the scratch lists grow
    /// only when the scene outgrows them.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] for a bad colour, opacity or placement, or an image
    /// another compositor made,
    /// [`RenderError::TooLarge`] for the canvas, [`RenderError::Sync`] when staging a
    /// source frame fails, [`RenderError::TooManyItems`] or [`RenderError::Readback`].
    /// A failed `stage` may already have armed the queue's next submit: the platform
    /// attaches the fences to whichever submit happens next.
    pub fn render(&mut self, scene: &Scene<'_>, readback: bool) -> Result<Output, RenderError> {
        self.readback_wait = std::time::Duration::ZERO;
        let errors = self.errors();
        self.load(scene)?;
        let width = scene.canvas.width();
        let height = scene.canvas.height();
        self.ensure_targets(width, height)?;

        let readback_buffer = if readback {
            Some(self.readback_buffer(width, height)?)
        } else {
            None
        };
        // Last, so no error between the staging and the submit it arms, and with
        // the queue's submit lock held until that submit, so no other thread's submit
        // takes what was staged.
        let lock = self.gpu.submit.clone();
        let submitting = lock.lock();
        self.stage_sources(scene)?;
        let mut encoder = self.gpu.work_encoder("jstream-render");
        let targets = self
            .targets
            .as_ref()
            .expect("invariant: ensure_targets just set them");
        // A scene that is one finished layer over the whole canvas (a scene's filter
        // chain's output, a master or an output chain's) is resolved straight from the
        // layer: no composite of it into the working target first.
        let whole = match self.draws.as_slice() {
            [draw] if draw.whole => Some(scene.items[draw.index].image),
            _ => None,
        };
        #[cfg(test)]
        {
            self.resolved_layer = whole.is_some();
        }
        match whole {
            Some(layer) => self.record_layer_resolve(&mut encoder, targets, scene, layer),
            None => {
                self.record_mips(&mut encoder, scene);
                self.record_composite(
                    &mut encoder,
                    (&targets.working_view, &targets.working),
                    scene,
                    None,
                    // The resolve reads the encoded colour itself.
                    false,
                );
                self.record_resolve(&mut encoder, targets);
            }
        }
        if let Some(buffer) = &readback_buffer {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &targets.output,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded_row_bytes(width)),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.record_release(&mut encoder);
        self.gpu.submit_work(encoder);
        drop(submitting);
        // The platform reuses a frame's texture once nothing holds it.
        self.staged.clear();
        // wgpu validates the commands as they are recorded and submitted, so an error in
        // this frame has been raised by now. On the shared slot, one from an earlier call
        // fails this frame too; a compositor that keeps its own errors sees only this
        // frame's.
        let pending = match errors {
            Errors::Shared => self.take_error(),
            scoped @ Errors::Scoped(..) => scoped.end(),
        };
        if let Some(detail) = pending {
            return Err(RenderError::Uncaptured { detail });
        }

        let output = targets.output.clone();
        let waiting = std::time::Instant::now();
        let pixels = match readback_buffer {
            Some(buffer) => Some(map_snapshot(&self.gpu, buffer, width, height)?),
            None => None,
        };
        self.readback_wait = waiting.elapsed();
        Ok(Output::new(output, width, height, pixels))
    }

    /// Sets the space every scene this compositor draws from now on mixes in: the
    /// project's [`Blending`]. A new compositor mixes in linear light. In
    /// [`Blending::Srgb`] each composite target holds sRGB-encoded colour while its
    /// items draw. A layer's is decoded by one pass after the last, so a layer holds
    /// premultiplied linear light either way; a frame's own is decoded by its resolve.
    pub fn set_blending(&mut self, blending: Blending) {
        self.blending = blending;
    }

    /// The space set by [`Self::set_blending`].
    pub fn blending(&self) -> Blending {
        self.blending
    }

    /// Sets the samples every 3D model this compositor draws from now on is drawn with:
    /// multisampled anti-aliasing of its layer, resolved into the layer
    /// before any filter runs over it. 1 draws models without it, as a new compositor
    /// does. A count the device can't draw steps down to the most it can; returns the
    /// count models now draw with. A lit card's quad isn't multisampled, as it has no
    /// edge inside its layer.
    pub fn set_model_antialiasing(&mut self, samples: u32) -> u32 {
        self.models.set_samples(&self.gpu, samples)
    }

    /// Sets whether the textures this compositor makes from now on are held compact:
    /// the mip chains of items placed in 3D or drawn small and of models' live
    /// textures in 8-bit sRGB rather than half floats, and a sky's baked nebulae in
    /// three packed floats rather than four half floats, where the device can draw into
    /// them. Each takes half the memory. A chain or bake made the other way is made
    /// again the next time it is drawn. A new compositor holds them full, as before.
    pub fn set_compact_textures(&mut self, compact: bool) {
        self.mip_format = if compact {
            MipFormat::Compact
        } else {
            MipFormat::Full
        };
    }

    /// The features of the device this compositor draws on.
    #[cfg(test)]
    pub(crate) fn device_features(&self) -> wgpu::Features {
        self.gpu.device.features()
    }

    /// Whether `image` is an upload of this compositor's held as uploads are made now:
    /// compact or not as [`Self::set_compact_textures`] last set. One that isn't is
    /// uploaded again rather than rewritten ([`crate::ResourceCache`]).
    pub(crate) fn holds_upload_now(&self, image: &Image) -> bool {
        image.is_upload()
            && (image.texture().format() == crate::image::COMPACT_UPLOAD_FORMAT)
                == (self.mip_format == MipFormat::Compact)
    }

    /// Whether [`Self::set_compact_textures`] made textures compact.
    pub fn compact_textures(&self) -> bool {
        self.mip_format == MipFormat::Compact
    }

    /// Sets the post-process anti-aliasing 3D models are smoothed with after they are
    /// drawn, multisampled or not: the shared scene pass once its models are
    /// resolved, before the cards are drawn over them, and a model's own layer before its
    /// filters run. [`PostAntialiasing::Off`](crate::PostAntialiasing::Off), what a new
    /// compositor has, adds no pass.
    pub fn set_model_post_antialiasing(&mut self, post: crate::PostAntialiasing) {
        self.models.set_post_antialiasing(post);
    }

    /// How many temporal passes started their history again, for tests.
    #[cfg(test)]
    pub(crate) fn temporal_restarts(&self) -> u64 {
        self.models.temporal_restarts()
    }

    /// How many temporal-pass models were not drawn on their target's pass before, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn temporal_models_unseen(&self) -> usize {
        self.models.temporal_models_unseen()
    }

    /// How many models of temporal passes moved since their target's pass before, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn temporal_models_moving(&self) -> usize {
        self.models.temporal_models_moving()
    }

    /// The post-process anti-aliasing [`Self::set_model_post_antialiasing`] last set.
    pub fn model_post_antialiasing(&self) -> crate::PostAntialiasing {
        self.models.post_antialiasing()
    }

    /// Ends one tick of drawing: call it once after a tick's last submit. The
    /// targets and buffers this compositor keeps for itself between draws (a model's
    /// depth and multisampled targets, its surface buffer's, the frame bind group that
    /// holds shadow maps and reflection pictures, depth of field's layers and a 3D
    /// scene's depth) that no draw has used for `IDLE_TICKS` (240) ticks are let go, so
    /// turning a 3D option off or removing a model frees what it held within a bounded
    /// time. A caller that never calls it keeps them as before: until something of
    /// another size or count pushes them out.
    ///
    /// Dropping a texture here is a wgpu call, which frees it once the GPU is done
    /// with it; the textures are this compositor's own, never a cache's (R-RT-003).
    /// Returns whether it logged the GPU memory line, so a caller can log beside it.
    pub fn end_tick(&mut self) -> bool {
        self.ticks += 1;
        let now = self.ticks;
        let idle = |used: u64| now.saturating_sub(used) > IDLE_TICKS;
        self.models.trim(now, IDLE_TICKS);
        if self
            .model_behind
            .as_ref()
            .is_some_and(|(_, used)| idle(*used))
        {
            self.model_behind = None;
        }
        if self.model_focus.used.is_some_and(idle) {
            self.model_focus.layers = None;
            self.model_focus.shared = None;
            *self
                .model_focus
                .filter
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            self.model_focus.used = None;
        }
        if self
            .scene_depth
            .as_ref()
            .is_some_and(|depth| idle(depth.used))
            && !self.depth_on
        {
            self.scene_depth = None;
        }
        // The other size kept (a probe face's, or the canvas's while faces draw) is
        // never the one a resumed pass draws with, so it goes once idle regardless.
        if self
            .spare_scene_depth
            .as_ref()
            .is_some_and(|depth| idle(depth.used))
        {
            self.spare_scene_depth = None;
        }
        if !now.is_multiple_of(IDLE_TICKS) {
            return false;
        }
        self.trim_backdrop();
        self.log_gpu_memory()
    }

    /// Lets go of the backdrop when no draw over the last `IDLE_TICKS` ticks needed all
    /// of it: the next draw that reads one makes it again at the size it needs. It only
    /// grows between these looks, so a draw of a large canvas (a probe's or a nested
    /// scene's) no longer holds its size for good.
    fn trim_backdrop(&mut self) {
        let Some(backdrop) = &mut self.backdrop else {
            return;
        };
        let (width, height) = (backdrop.texture.width(), backdrop.texture.height());
        if backdrop.asked.0 < width || backdrop.asked.1 < height {
            self.backdrop = None;
        } else {
            backdrop.asked = (0, 0);
        }
    }

    /// Whether the next [`Self::end_tick`] may log the GPU memory line, so a caller
    /// works out [`Self::note_cache_bytes`] only then.
    pub fn logs_memory_next(&self) -> bool {
        (self.ticks + 1).is_multiple_of(IDLE_TICKS)
    }

    /// Says how many bytes the caller's `ResourceCache` holds
    /// ([`crate::ResourceCache::bytes`]), which the GPU memory line reports beside what
    /// this compositor keeps for itself.
    pub fn note_cache_bytes(&mut self, bytes: u64) {
        self.cache_bytes = bytes;
    }

    /// Lets go at once of everything [`Self::end_tick`] lets go of once idle, for a
    /// compositor that draws now and then rather than every tick (the snapshot thread's):
    /// its next draw makes what it needs again.
    pub fn let_go_of_kept(&mut self) {
        self.ticks += IDLE_TICKS + 1;
        self.backdrop = None;
        let _ = self.end_tick();
    }

    /// Logs the device allocator's bytes, allocated and reserved, when its reserve moved
    /// by 64 MiB or more since the last line: so a profile can tell memory the engine
    /// still holds from memory the allocator keeps in blocks a few live allocations pin.
    /// Backends without a suballocator report nothing.
    fn log_gpu_memory(&mut self) -> bool {
        const STEP: u64 = 64 << 20;
        let Some(report) = self.gpu.device.generate_allocator_report() else {
            return false;
        };
        let reserved = report.total_reserved_bytes;
        if self.logged_reserve.abs_diff(reserved) < STEP {
            return false;
        }
        self.logged_reserve = reserved;
        let mib = |bytes: u64| bytes >> 20;
        let (models, ..) = self.models.held();
        tracing::info!(
            allocated_mib = mib(report.total_allocated_bytes),
            reserved_mib = mib(reserved),
            blocks = report.blocks.len(),
            model_targets_mib = mib(models),
            cache_mib = mib(self.cache_bytes),
            "gpu memory"
        );
        tracing::info!(
            by_label = %by_label(&report.allocations, BY_LABEL_TOP),
            "gpu memory by allocation label"
        );
        true
    }

    /// The bytes of the model targets kept, whether a model's surface depth and frame
    /// bind group are, and whether depth of field's layers and a scene depth are, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn held_for_models(&self) -> (u64, [bool; 4]) {
        let (bytes, surface_depth, frame_bind) = self.models.held();
        (
            bytes,
            [
                surface_depth,
                frame_bind,
                self.model_focus.layers.is_some(),
                self.scene_depth.is_some() || self.spare_scene_depth.is_some(),
            ],
        )
    }

    /// The backdrop's width and height, `None` while there is none, for tests.
    #[cfg(test)]
    pub(crate) fn backdrop_size(&self) -> Option<(u32, u32)> {
        self.backdrop
            .as_ref()
            .map(|backdrop| (backdrop.texture.width(), backdrop.texture.height()))
    }

    /// The sizes of the scene depth and of the spare one kept, for tests.
    #[cfg(test)]
    pub(crate) fn held_scene_depths(&self) -> [Option<(u32, u32)>; 2] {
        [&self.scene_depth, &self.spare_scene_depth].map(|depth| depth.as_ref().map(|d| d.size))
    }

    /// How many sets of multisampled model targets are kept, and how many hold a
    /// surface buffer's, for tests.
    #[cfg(test)]
    pub(crate) fn held_msaa(&self) -> (usize, usize) {
        self.models.held_msaa()
    }

    /// Sets the part of its target, `[x0, y0, x1, y1]` in texels, each shared scene pass
    /// ([`Self::draw_shared_models`] and the calls like it) draws its models into from
    /// now on, cut to the target; `None`, the default, draws all of it. The rest is left
    /// cleared, so only a pass whose reader looks at nothing outside the part should be
    /// cut (a floor's mirror). Returns the one it replaces, to set back after.
    pub fn set_model_clip(&mut self, clip: Option<[u32; 4]>) -> Option<[u32; 4]> {
        self.models.set_clip(clip)
    }

    /// The samples set by [`Self::set_model_antialiasing`], as the device draws them.
    pub fn model_antialiasing(&self) -> u32 {
        self.models.samples()
    }

    /// The samples [`Self::draw_shared_models_over`] draws with: the models',
    /// or one under the temporal pass.
    pub fn shared_pass_samples(&self) -> u32 {
        if self.models.post_antialiasing().is_temporal() {
            1
        } else {
            self.models.samples()
        }
    }

    /// How long the last [`Self::render`] spent waiting for its readback: the GPU
    /// finishing the frame and the copy to the CPU. Zero for a render with no readback.
    /// A profile counts it apart from the composite it follows.
    pub fn readback_wait(&self) -> std::time::Duration {
        self.readback_wait
    }

    /// Whether a pipeline labelled `label` was made on this compositor's device and is
    /// kept there for every compositor on it (`pipelines.rs`).
    #[cfg(test)]
    pub(crate) fn device_keeps_pipeline(&self, label: &str) -> bool {
        self.gpu.built.keeps(label)
    }

    /// Whether the last [`Self::render`] resolved its scene straight from a layer.
    #[cfg(test)]
    pub(crate) fn resolved_layer(&self) -> bool {
        self.resolved_layer
    }

    /// How many texels the last [`Self::render_into`] redrew as boxes.
    #[cfg(test)]
    pub(crate) fn patched_texels(&self) -> u32 {
        self.patched_texels
    }

    /// How many [`Self::render_into`] calls left their layer as it was.
    #[cfg(test)]
    pub(crate) fn kept_layers(&self) -> usize {
        self.kept_layers
    }

    /// How many sets of targets [`Self::render`] has made, and how many are kept aside.
    #[cfg(test)]
    pub(crate) fn targets_kept(&self) -> (usize, usize) {
        (self.targets_made, self.spare.len())
    }

    /// How many texels the last composite's draws could reach.
    #[cfg(test)]
    pub(crate) fn drawn_texels(&self) -> u32 {
        self.drawn.map_or(0, |rect| rect.width * rect.height)
    }

    /// How many texels the last composite's decode pass covered in a `size` target
    /// cleared `transparent` or not, in browser-style blending.
    #[cfg(test)]
    pub(crate) fn decoded_texels(&self, transparent: bool, size: (u32, u32)) -> u32 {
        self.decoded(transparent, size)
            .map_or(0, |rect| rect.width * rect.height)
    }

    /// Composites `scene` into a new [`Image`] that a later scene on this compositor can
    /// place, as a nested scene is placed in its parent.
    ///
    /// The image is the composite pass alone: premultiplied linear light in
    /// `Rgba16Float`, the same format as an upload, with no resolve to sRGB and no
    /// readback. Placing it filters exactly at partly transparent edges, and nothing is
    /// quantised to 8 bits between the levels. Each call allocates its own texture, so
    /// an image stays valid across later renders; it is freed when dropped. The
    /// submit is ordered before the next one on this queue, so a later `render` that
    /// places the image samples the finished composite. A caller that draws the same
    /// scene every frame keeps a [`Self::layer`] and calls [`Self::render_into`]
    /// instead, which allocates nothing.
    ///
    /// # Errors
    /// As for [`Self::render`], apart from [`RenderError::Readback`].
    pub fn render_image(&mut self, scene: &Scene<'_>) -> Result<Image, RenderError> {
        let image = self.layer(scene.canvas.width(), scene.canvas.height())?;
        self.render_into(scene, &image)?;
        Ok(image)
    }

    /// A new layer of `width` by `height`: an [`Image`] that [`Self::render_into`]
    /// composites into and a later scene places. Its contents are undefined until then.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] for a zero dimension, [`RenderError::TooLarge`] past the
    /// adapter limit.
    pub fn layer(&self, width: u32, height: u32) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::layer(&self.maker(), width, height))
    }

    /// A new layer `n` (0 to 2) of a scene's or a model's surface buffer
    /// of `width` by `height`, in that layer's own format: what
    /// [`Self::draw_model_surface`], [`Self::clear_surface`] and the shared pass
    /// take as `targets`. A colour [`Self::layer`] in its place is refused.
    ///
    /// # Errors
    /// As for [`Self::layer`], and for an `n` past 2.
    pub fn surface_layer(&self, width: u32, height: u32, n: usize) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::surface_layer(&self.maker(), width, height, n))
    }

    /// A new packed layer of `width` by `height`: three small floats a texel
    /// and no alpha, half a [`Self::layer`]'s memory, where the device can draw one, else
    /// a [`Self::layer`]. Only a picture opaque everywhere goes in one: [`Self::draw_sky`]
    /// draws a fully opaque sky into it, and refuses any other.
    ///
    /// # Errors
    /// As for [`Self::layer`].
    pub fn packed_layer(&self, width: u32, height: u32) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::packed_layer(&self.maker(), width, height))
    }

    /// The format [`Self::packed_layer`] makes on this device.
    pub(crate) fn packed_layer_format(&self) -> wgpu::TextureFormat {
        if image::packs_layers(&self.gpu) {
            image::PACKED_LAYER_FORMAT
        } else {
            image::LAYER_FORMAT
        }
    }

    /// The formats of a surface buffer's three layers on this device.
    pub(crate) fn surface_formats(&self) -> [wgpu::TextureFormat; 3] {
        image::surface_formats(&self.gpu)
    }

    /// A new depth layer of `width` by `height`: an [`Image`] of one channel
    /// that [`Self::render_view_depth`] and [`Self::draw_model_depth`] draw `1 / w` into,
    /// for a scene's view depth, a model's own depth and a light's shadow map. It is
    /// read as any image is, red holding the value, and takes a quarter of a
    /// [`Self::layer`]'s memory. Nothing else draws into one: a colour draw given a depth
    /// layer, or a depth draw given a colour layer, is [`RenderError::Invalid`]. Its
    /// contents are undefined until the first draw.
    ///
    /// # Errors
    /// As for [`Self::layer`].
    pub fn depth_layer(&self, width: u32, height: u32) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::depth_layer(&self.maker(), width, height))
    }

    /// Composites `scene` into `target`, a [`Self::layer`] of the canvas size, replacing
    /// what it held. Like [`Self::render_image`], but the texture is reused, so a frame
    /// that redraws a nested scene allocates no texture. Earlier submits that placed
    /// `target` are ordered before this one on the queue, so they keep the old contents.
    ///
    /// # Errors
    /// As for [`Self::render_image`]; also [`RenderError::Invalid`] when `target` is not
    /// a layer this compositor made, is not the canvas size, or is placed by `scene`
    /// itself (a layer cannot be sampled while it is drawn into).
    pub fn render_into(&mut self, scene: &Scene<'_>, target: &Image) -> Result<(), RenderError> {
        let errors = self.errors();
        let drawn = self.draw_into(scene, target);
        errors.close(drawn)
    }

    /// [`Self::render_into`], its errors not yet collected.
    fn draw_into(&mut self, scene: &Scene<'_>, target: &Image) -> Result<(), RenderError> {
        let view = self.scene_target(scene, target, false)?;
        self.ready(scene)?;
        // A layer that still holds this very draw is left as it is: the
        // same vertices over the same images, none of them changed since.
        #[cfg(test)]
        {
            self.patched_texels = 0;
        }
        if self.holds(scene, target) {
            #[cfg(test)]
            {
                self.kept_layers += 1;
            }
            return Ok(());
        }
        // Where only some items changed, only their boxes are drawn again.
        let mut patches = std::mem::take(&mut self.patches);
        self.changed(scene, target, &mut patches);
        self.patches = patches;
        self.load_ready(scene)?;
        // The submit lock is held from staging through the submit, as in `render`.
        let lock = self.gpu.submit.clone();
        let submitting = lock.lock();
        self.stage_sources(scene)?;
        let mut encoder = self.gpu.work_encoder("jstream-render-layer");
        self.record_mips(&mut encoder, scene);
        // Over a transparent background, a layer whose content is known need only be
        // made transparent where that is, not cleared whole.
        let prior = (scene.background.a == 0.0)
            .then(|| target.content())
            .flatten();
        if self.patches.is_empty() {
            self.record_composite(&mut encoder, (view, target.texture()), scene, prior, true);
        } else {
            self.record_patches(&mut encoder, (view, target.texture()), scene);
            #[cfg(test)]
            {
                self.patched_texels = self.patches.iter().map(|at| at.width * at.height).sum();
            }
        }
        self.record_release(&mut encoder);
        self.gpu.submit_work(encoder);
        target.mark_changed();
        self.note_drawn(scene, target);
        // Outside what the items reached the layer holds its clear colour, which is
        // nothing when that is transparent: a scene placing it draws only over the rest.
        let content = (scene.background.a == 0.0).then(|| {
            self.drawn.map_or(
                Region {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                |rect| Region {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                },
            )
        });
        target.set_content(content);
        drop(submitting);
        // The platform reuses a frame's texture once nothing holds it.
        self.staged.clear();
        Ok(())
    }

    /// Draws `scene`'s view depth into `target`, a [`Self::depth_layer`] of the canvas size,
    /// replacing what it held: red holds `1 / w`, which is `f / D`
    /// for the nearest thing at `D` along its camera's viewing axis, and every channel is
    /// 0 where nothing is (infinitely far). Each card seen through a camera writes where
    /// its alpha, with its opacity and its sharp edge, is at least one half; the larger
    /// value wins, so draw order doesn't matter. A [`Placement::Layer`] (a model's
    /// layer) that carries the model's depth ([`crate::Item::depth`]) writes that depth where
    /// the model covers, as a scene's pass tests against it, so the model isn't drawn
    /// again; one without writes nothing here, and [`Self::draw_model_depth`] adds its
    /// model's depth.
    /// A scene with no camera has no depth, and leaves `target` all 0.
    ///
    /// It prepares the scene again (placement, vertices, mips) rather than reusing the
    /// colour pass's work; recording both in one encoder is left for when the engine
    /// draws it every frame.
    ///
    /// # Errors
    /// As for [`Self::render_into`].
    pub fn render_view_depth(
        &mut self,
        scene: &Scene<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let drawn = self.draw_view_depth(scene, target);
        errors.close(drawn)
    }

    /// [`Self::render_view_depth`], its errors not yet collected.
    fn draw_view_depth(&mut self, scene: &Scene<'_>, target: &Image) -> Result<(), RenderError> {
        let view = self.scene_target(scene, target, true)?;
        // Its pass has no depth target and reads no backdrop, so it makes neither: a
        // light's shadow map is 2048 texels square, and making them at its size would
        // grow the backdrop for good and replace the canvas-sized scene depth with one
        // the next scene pass replaces again.
        self.ready(scene)?;
        self.load_targets(scene, false)?;
        let lock = self.gpu.submit.clone();
        let submitting = lock.lock();
        self.stage_sources(scene)?;
        let mut encoder = self.gpu.work_encoder("jstream-render-view-depth");
        self.record_mips(&mut encoder, scene);
        // A layer whose content is known need only be emptied where that is, as a
        // colour layer is.
        let prior = target.content();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-view-depth"),
                color_attachments: &[Some(color_attachment(
                    view,
                    match prior {
                        Some(_) => wgpu::LoadOp::Load,
                        None => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    },
                ))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(region) = prior {
                let size = (scene.canvas.width(), scene.canvas.height());
                self.wipe.record(&mut pass, region, size, true);
            }
            pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            for draw in &self.draws {
                let item = &scene.items[draw.index];
                if item.camera.is_none() {
                    continue;
                }
                let bind_group = match (item.placement, item.depth) {
                    // A model's layer with its depth: the depth it was drawn with, over
                    // the layer's own triangles, as a scene's pass writes it.
                    // Only at half opacity or more, as a card and a model drawn here
                    // count: a model its group has faded further
                    // adds no depth.
                    (Placement::Layer(_), Some(depth))
                        if depth.owner().is(&self.owner) && item.opacity >= 0.5 =>
                    {
                        pass.set_pipeline(&self.depth_copier);
                        depth.bind_group()
                    }
                    (Placement::Layer(_), _) => continue,
                    _ => {
                        pass.set_pipeline(self.blends.depth());
                        match &draw.mips {
                            Some(mips) => &mips.bind_group,
                            None => item.image.bind_group(),
                        }
                    }
                };
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw(
                    draw.first_vertex..draw.first_vertex + draw.vertex_count,
                    0..1,
                );
            }
        }
        self.record_release(&mut encoder);
        self.gpu.submit_work(encoder);
        target.mark_changed();
        // Outside what the scene's items reach the layer holds nothing, as a colour
        // layer drawn over a transparent background does.
        target.set_content(Some(self.drawn.map_or(crate::wipe::EMPTY, |rect| Region {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        })));
        drop(submitting);
        self.staged.clear();
        Ok(())
    }

    /// Adds a model's own depth to a view depth that [`Self::render_view_depth`] drew
    /// into `target`: `1 / w` per fragment of the model where its
    /// material's alpha is at least one half, the larger value winning. Only a model seen
    /// through a camera has depth there; without one this draws nothing. It doesn't know
    /// its item's visibility or opacity: the caller skips a hidden item, and one whose
    /// opacity is under one half, as the cards' pass does. `target` is a
    /// [`Self::depth_layer`].
    ///
    /// # Errors
    /// As for [`Self::draw_model`].
    pub fn draw_model_depth(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        errors.close(
            self.models
                .draw_depth(&self.gpu, &self.owner, draw, target, DepthOf::ALL),
        )
    }

    /// [`Self::draw_model_depth`] of only the model's blended primitives, for a model
    /// [`Self::draw_shared_models_over`] drew with its item fully drawn: its opaque and
    /// masked primitives wrote the scene depth, which [`Self::blend_scene_depth`] folds
    /// into `target`, so drawing them here again would add nothing.
    /// The one difference from drawing them: a back face of a surface drawn
    /// one-sided, which shows nothing in the scene, is not in the scene depth either.
    ///
    /// # Errors
    /// As for [`Self::draw_model_depth`].
    pub fn draw_model_blended_depth(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        errors.close(
            self.models
                .draw_depth(&self.gpu, &self.owner, draw, target, DepthOf::BLENDED),
        )
    }

    /// [`Self::draw_model_depth`] and [`Self::draw_model_blended_depth`] of many models
    /// into one `target`, drawn together: one render pass and one submit for all of
    /// them, not one a model. Each [`ModelDepth`] says whether only its blended
    /// primitives are drawn. A shadow map and a view depth draw their models this way.
    ///
    /// # Errors
    /// As for [`Self::draw_model_depth`]; the models before the one that fails are drawn.
    pub fn draw_models_depth(
        &mut self,
        models: &[ModelDepth<'_>],
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let draws: Vec<_> = models
            .iter()
            .map(|m| {
                let of = DepthOf {
                    blended_only: m.blended_only,
                    alpha: m.alpha,
                };
                (&m.draw, of)
            })
            .collect();
        errors.close(
            self.models
                .draw_depths(&self.gpu, &self.owner, &draws, target),
        )
    }

    /// Clears `targets`, a scene's surface buffer for its screen-space reflections,
    /// three layers of the canvas size, before
    /// [`Self::draw_model_surface`] draws its models into them. Cleared, they reflect
    /// nothing on screen anywhere.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when a target isn't a layer this compositor made, or the
    /// three aren't one size.
    pub fn clear_surface(&mut self, targets: [&Image; 3]) -> Result<(), RenderError> {
        let errors = self.errors();
        self.models.flush_batch(&self.gpu);
        errors.close(self.models.clear_surface(&self.gpu, &self.owner, targets))
    }

    /// Opens a batch of surface draws: the [`Self::draw_model_surface`] calls
    /// until [`Self::end_model_surfaces`] are recorded into one command buffer and
    /// submitted together, in their order. Clearing, seeding or merging a surface
    /// submits what the batch holds first, so it still runs in its place.
    pub fn begin_model_surfaces(&mut self) {
        self.models.begin_batch(&self.gpu);
    }

    /// Submits the surface draws since [`Self::begin_model_surfaces`] and closes the
    /// batch.
    pub fn end_model_surfaces(&mut self) {
        self.models.end_batch(&self.gpu);
    }

    /// Draws what a screen-space reflection reads of `draw`'s model
    /// into `targets` where it is nearer than what they hold since
    /// [`Self::clear_surface`], shaded as [`Self::draw_model`] shades it: its shading
    /// normal in its camera's viewing frame with `1 / w`, the split-sum BRDF its
    /// environment's reflection was weighed by with its roughness, and that reflection
    /// as it was added with 1 where a scene-lit, not blended surface may have it replaced.
    /// Its live texture and its materials' drives are read as the layer reads them.
    /// Where the material's alpha is under one half nothing is drawn, as for its view
    /// depth. Without a camera nothing is drawn.
    ///
    /// # Errors
    /// As for [`Self::draw_model`], and [`Self::clear_surface`]'s.
    pub fn draw_model_surface(
        &mut self,
        draw: &ModelDraw<'_>,
        targets: [&Image; 3],
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let chains: Vec<Option<Arc<Mips>>> = draw
            .textures
            .iter()
            .map(|texture| {
                texture
                    .image
                    .filter(|image| image.owner().is(&self.owner))
                    .map(|image| {
                        self.built_chain(image, self.mip_format, "jstream-render-model-texture")
                    })
            })
            .collect();
        let live: Vec<crate::model::LiveView<'_>> = chains
            .iter()
            .map(|chain| chain.as_ref().map(|chain| (&chain.whole.0, &chain.whole.1)))
            .collect();
        let live = live.as_slice();
        let lit = draw.lighting != jstream_media::model::Lighting::Unlit;
        let sky = draw
            .reflection
            .or(draw.environment.and_then(|environment| environment.image))
            .filter(|_| lit);
        let probe = draw
            .probe
            .map(|probe| probe.image)
            .filter(|_| draw.lighting == jstream_media::model::Lighting::Scene);
        let (sky, probe) = (self.panorama_chain(sky), self.panorama_chain(probe));
        let panoramas = Panoramas {
            sky: sky.as_ref().map(|(image, mips)| (*image, &**mips)),
            probe: probe.as_ref().map(|(image, mips)| (*image, &**mips)),
        };
        let drawn =
            self.models
                .draw_surface_of(&self.gpu, &self.owner, draw, (targets, (live, panoramas)));
        errors.close(drawn)
    }

    /// The view of `target` when it is a layer of this compositor, of `scene`'s canvas
    /// size, that `scene` doesn't place: a depth layer with `depth`, a colour layer
    /// without.
    fn scene_target<'t>(
        &self,
        scene: &Scene<'_>,
        target: &'t Image,
        depth: bool,
    ) -> Result<&'t wgpu::TextureView, RenderError> {
        let view = if depth {
            target.depth_target()
        } else {
            target.target()
        };
        let view = match view {
            Some(view) if target.owner().is(&self.owner) => view,
            _ => {
                return Err(RenderError::Invalid {
                    what: "layer",
                    detail: if depth {
                        "the target is not a depth layer this compositor made".into()
                    } else {
                        "the target is not a layer this compositor made".into()
                    },
                });
            }
        };
        if target.width() != scene.canvas.width() || target.height() != scene.canvas.height() {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: format!(
                    "the target is {}x{} but the canvas is {}x{}",
                    target.width(),
                    target.height(),
                    scene.canvas.width(),
                    scene.canvas.height()
                ),
            });
        }
        if let Some(index) = scene
            .items
            .iter()
            .position(|item| item.image.texture() == target.texture())
        {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: format!("item {index} places the layer being drawn into"),
            });
        }
        Ok(view)
    }

    /// Uploads a 3D model: its meshes, its textures with the mips the model
    /// already holds, and its materials. Do it once per [`jstream_media::model::Model::version`]
    /// and keep the result; drawing it allocates nothing.
    ///
    /// # Errors
    /// [`RenderError::TooLarge`] for a texture past the adapter's limit, and
    /// [`RenderError::Invalid`] for a primitive too large for one draw or for one of the
    /// adapter's buffers.
    pub fn upload_model(
        &self,
        model: &jstream_media::model::Model,
    ) -> Result<GpuModel, RenderError> {
        let errors = self.errors();
        errors.close(self.models.upload_kit(&self.gpu, &self.owner).upload(model))
    }

    /// This compositor's model uploads, for another thread to make: a model
    /// it uploads is this compositor's to draw, as one from [`Self::upload_model`] is.
    /// It keeps the device alive, not the compositor.
    pub fn model_uploader(&self) -> ModelUploader {
        ModelUploader {
            kit: Arc::new(self.models.upload_kit(&self.gpu, &self.owner)),
            own_errors: self.own_errors,
        }
    }

    /// Poses a rigged model for its next draws: `palette` is its
    /// rig's palette now ([`jstream_media::model::rig::Rig::pose`]), one matrix a slot.
    /// A model without a rig, or a palette of another length, is left as it is. Every
    /// draw of the model that follows, in any layer, view depth or shadow map, takes
    /// this pose, until the next.
    pub fn pose_model(&self, model: &GpuModel, palette: &[jstream_media::model::rig::Mat4]) {
        crate::model::ModelRuntime::pose(&self.gpu, model, palette);
    }

    /// Draws a model placed by an item into `target`, a [`Self::layer`] of the canvas
    /// size, replacing what it held: transparent where the model
    /// isn't, the model with its own depth test where it is. A scene then places the
    /// layer with [`crate::Placement::Layer`], after any filters run over it.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when the model or the layer came from another compositor
    /// or the target is not a layer, or when the placement or camera can't be drawn.
    ///
    /// Each live texture is sampled, on the parts it is
    /// on, through a mip chain of its whole picture, kept on its image and rebuilt here only when the image changed
    /// since, as a 3D item's is; a `reflection` is read as a scene's sky picture is.
    /// The sky picture and the probe's capture it reflects are read through mip chains
    /// of their own, made the same way, so a rough surface blurs them smoothly.
    pub fn draw_model(&mut self, draw: &ModelDraw<'_>, target: &Image) -> Result<(), RenderError> {
        self.draw_model_beside(draw, target, (None, None), &[])
    }

    /// Draws every model in `models` into `target` with one depth. Opaque
    /// materials of a fully opaque `normal` item are drawn first, depth tested and
    /// written, across all of them. Transparent fragments — blended materials, and every
    /// primitive of an item under full opacity or with the `additive` blend — follow,
    /// far to near by each primitive's centre, depth tested at that fragment and not
    /// written. The scene depth is left for a later pass to test cards against; it is
    /// not cleared there.
    ///
    /// # Errors
    /// What [`Self::draw_model`] reports for a model, or a target this compositor did
    /// not make.
    pub fn draw_shared_models(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
    ) -> Result<(), RenderError> {
        self.paint_shared(target, models, false, None)
    }

    /// [`Self::draw_shared_models`] over what `target` already holds. The depth is
    /// cleared; the colour is not, so a sky drawn into `target` stays behind the models.
    ///
    /// # Errors
    /// As for [`Self::draw_shared_models`].
    pub fn draw_shared_models_over(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
    ) -> Result<(), RenderError> {
        self.paint_shared(target, models, true, None)
    }

    /// [`Self::draw_shared_models_over`], writing what a screen-space reflection reads
    /// into `surface` too, three layers of `target`'s
    /// size, cleared first. The opaque shading writes it, as
    /// [`Self::draw_model_with_surface`] does a layer's: a model that
    /// [`SharedModel::reflects`] writes its surface where it is the nearest of them,
    /// and one that doesn't writes none there. A transparent fragment writes nothing, so
    /// a faded or additive item is not in the buffer: [`Self::seed_surface`] then lets a
    /// caller draw such a model into it with [`Self::draw_model_surface`].
    ///
    /// # Errors
    /// As for [`Self::draw_shared_models`], and when a `surface` layer isn't a layer this
    /// compositor made of `target`'s size.
    pub fn draw_shared_models_over_with_surface(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        surface: [&Image; 3],
    ) -> Result<(), RenderError> {
        self.paint_shared(target, models, true, Some(surface))
    }

    /// Sets the depth [`Self::merge_model_surface`] and [`Self::draw_model_surface`]
    /// keep the nearest by from `targets`, a surface buffer that
    /// [`Self::draw_shared_models_over_with_surface`] wrote, in place of
    /// [`Self::clear_surface`]: what the shared pass wrote stays where it is nearer
    /// than what is merged or drawn after it.
    ///
    /// # Errors
    /// As for [`Self::clear_surface`].
    pub fn seed_surface(&mut self, targets: [&Image; 3]) -> Result<(), RenderError> {
        let errors = self.errors();
        self.models.flush_batch(&self.gpu);
        errors.close(self.models.seed_surface(&self.gpu, &self.owner, targets))
    }

    /// Folds the scene depth into `target`, a depth layer of the same size, keeping
    /// whichever is nearer at each texel. Nothing happens when this
    /// compositor has no scene depth, or it is a different size.
    ///
    /// # Errors
    /// When `target` is not a depth layer this compositor made.
    pub fn blend_scene_depth(&mut self, target: &Image) -> Result<(), RenderError> {
        let Some(depth) = &self.scene_depth else {
            return Ok(());
        };
        if depth.size != (target.width(), target.height()) {
            return Ok(());
        }
        let view = target
            .depth_target()
            .filter(|_| target.owner().is(&self.owner))
            .ok_or_else(|| RenderError::Invalid {
                what: "layer",
                detail: "the view depth is not a depth layer this compositor made".into(),
            })?;
        let depth = depth.view.clone();
        self.models.blend_scene_depth(&self.gpu, &depth, view);
        target.mark_changed();
        Ok(())
    }

    /// Draws `models` as [`Self::draw_shared_models_over`] does (or with `surface`, as
    /// [`Self::draw_shared_models_over_with_surface`]), blurred by the depth of field of
    /// `camera`. They are drawn into a transparent layer the compositor
    /// keeps, with the scene depth the cards test as before. A view depth of that
    /// layer is made from the scene depth and the models' blended and faded parts, as a
    /// scene's view depth is, and the depth-of-field passes blur the layer by it.
    /// Returns that blurred layer, of `target`'s size, for the caller to place over
    /// `target` before it draws the cards over the models; `target` itself is not
    /// written. `None` when the camera has no depth of field on `target`'s canvas: the
    /// models are then drawn over `target` as [`Self::draw_shared_models_over`] draws
    /// them.
    ///
    /// # Errors
    /// As for [`Self::draw_shared_models_over`], and what the passes report.
    pub fn draw_shared_models_focused(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        surface: Option<[&Image; 3]>,
        camera: jstream_protocol::SceneCamera,
    ) -> Result<Option<Image>, RenderError> {
        let canvas = crate::model::canvas_of(target);
        let view = camera
            .view(canvas)
            .ok()
            .filter(|view| view.focus().is_some());
        let Some(view) = view else {
            self.paint_shared(target, models, true, surface)?;
            return Ok(None);
        };
        let errors = self.errors();
        let drawn = self.paint_shared_focused(target, models, surface, view);
        errors.close(drawn).map(Some)
    }

    /// [`Self::draw_shared_models_focused`] once its camera has a focus, its errors not
    /// yet collected.
    fn paint_shared_focused(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        surface: Option<[&Image; 3]>,
        view: jstream_protocol::CameraView,
    ) -> Result<Image, RenderError> {
        let (width, height) = (target.width(), target.height());
        self.model_focus.used = Some(self.ticks);
        let (mut colour, mut depth) = self.model_focus_layers(width, height)?;
        let mut out = match &self.model_focus.shared {
            Some(out) if (out.width(), out.height()) == (width, height) => out.clone(),
            _ => {
                let out = self.layer(width, height)?;
                self.model_focus.shared = Some(out.clone());
                out
            }
        };
        let extent = target.extent();
        if let Ok(extent) = jstream_media::FrameSize::new(extent.0, extent.1) {
            for layer in [&mut colour, &mut depth, &mut out] {
                layer.set_extent(extent);
            }
        }
        // The models alone, over transparent texels the passes read as infinitely far.
        if models.is_empty() {
            if let Some(targets) = surface {
                self.models.clear_surface(&self.gpu, &self.owner, targets)?;
            }
        } else {
            self.paint_shared_models(&colour, models, false, (surface, &[]), None)?;
        }
        // Their view depth, as a scene's is drawn: cleared, the scene depth folded in,
        // then what that depth doesn't hold.
        let empty = Scene {
            canvas: jstream_media::FrameSize::new(width, height).map_err(|_| {
                RenderError::Invalid {
                    what: "layer",
                    detail: "an empty target".into(),
                }
            })?,
            background: crate::Color::TRANSPARENT,
            items: &[],
        };
        self.draw_view_depth(&empty, &depth)?;
        self.blend_scene_depth(&depth)?;
        // What it doesn't, all in one pass.
        let more: Vec<_> = models
            .iter()
            .filter_map(|model| {
                let in_scene_depth = model.opacity >= 1.0 && model.blend == BlendMode::Normal;
                if in_scene_depth {
                    model
                        .draw
                        .model
                        .has_blended()
                        .then_some((&model.draw, DepthOf::BLENDED))
                } else {
                    (model.opacity >= 0.5).then_some((&model.draw, DepthOf::ALL))
                }
            })
            .collect();
        self.models
            .draw_depths(&self.gpu, &self.owner, &more, &depth)?;
        let slot = self
            .model_focus
            .filter
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut focus = slot.take().unwrap_or_else(|| {
            filter::VideoFilter::of(
                crate::model::focus::KIND,
                Box::new(crate::model::focus::ModelFocus::default()),
            )
        });
        focus.set_depth(Some(filter::ViewDepth {
            view: Some(view),
            ..filter::ViewDepth::new(Arc::new(depth), view.focal_px())
        }));
        let drawn = self.filter_into(&mut focus, &colour, &out, FilterClock::default());
        focus.set_depth(None);
        *self
            .model_focus
            .filter
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(focus);
        drawn.map(|()| out)
    }

    /// Composites `scene` over `target` without clearing it or its depth.
    /// Cards test the depth [`Self::draw_shared_models`] left. Items with no camera are
    /// not tested, as in [`Self::render_into`].
    ///
    /// # Errors
    /// As for [`Self::render_into`].
    pub fn render_over(&mut self, scene: &Scene<'_>, target: &Image) -> Result<(), RenderError> {
        self.resume = true;
        let drawn = self.render_into(scene, target);
        self.resume = false;
        drawn
    }

    fn paint_shared(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        keep_color: bool,
        surface: Option<[&Image; 3]>,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        if models.is_empty() {
            // The buffer still holds no surface this frame.
            return match surface {
                Some(targets) => {
                    errors.close(self.models.clear_surface(&self.gpu, &self.owner, targets))
                }
                None => Ok(()),
            };
        }
        let drawn = self.paint_shared_models(target, models, keep_color, (surface, &[]), None);
        errors.close(drawn)
    }

    /// [`Self::draw_shared_models_over`] onto its scene's sky backdrop, `sky`'s layers,
    /// bottom first, each `target`'s size, which `target` doesn't hold yet: the
    /// pass draws them itself, after its opaque models' depth and before its transparent
    /// primitives, wherever no opaque model covers a sample. Neither is composited
    /// into `target`, nor copied into a multisampled pass's samples, first. With
    /// `surface`, as [`Self::draw_shared_models_over_with_surface`]. A pass drawn for a
    /// temporal anti-aliasing pass, which runs over its sky, places the sky
    /// in `target` first and draws over it, as before.
    ///
    /// # Errors
    /// As for [`Self::draw_shared_models_over_with_surface`], and when a `sky` layer
    /// isn't a layer this compositor made of `target`'s size.
    pub fn draw_shared_models_under_sky(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        surface: Option<[&Image; 3]>,
        sky: &[&Image],
    ) -> Result<(), RenderError> {
        self.shared_under_sky(target, models, (surface, sky), None)
    }

    /// The shared pass of a 3D scene and the cards after it, `cards`, which
    /// [`Self::render_over`] would composite over it: [`Self::draw_shared_models_under_sky`]
    /// with a `sky`, else [`Self::draw_shared_models_over`] (or
    /// [`Self::draw_shared_models_over_with_surface`] with a `surface`), then the cards.
    /// The cards of `cards`' first run seen through a camera that sorts are drawn
    /// between the pass's transparent primitives and faded items, by how far in front
    /// of the camera each is, so a card behind glass is under it and one in front of it
    /// is over it.
    /// Those transparent steps are then drawn after the pass is resolved, at
    /// one sample, testing the resolved scene depth as the cards do. A pass drawn for a
    /// temporal pass, or with no card or no transparent step to sort, draws as before and
    /// composites the cards after it.
    ///
    /// # Errors
    /// As for [`Self::draw_shared_models_under_sky`] and [`Self::render_over`].
    pub fn draw_shared_models_with_cards(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        (surface, sky): (Option<[&Image; 3]>, &[&Image]),
        cards: &Scene<'_>,
    ) -> Result<(), RenderError> {
        if !sky.is_empty() {
            return self.shared_under_sky(target, models, (surface, sky), Some(cards));
        }
        if models.is_empty() {
            self.paint_shared(target, models, true, surface)?;
            return self.render_over(cards, target);
        }
        let errors = self.errors();
        let drawn = self.paint_shared_models(target, models, true, (surface, &[]), Some(cards));
        errors.close(drawn)
    }

    /// [`Self::draw_shared_models_under_sky`], then `cards` as
    /// [`Self::draw_shared_models_with_cards`] draws them.
    fn shared_under_sky(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        (surface, sky): (Option<[&Image; 3]>, &[&Image]),
        cards: Option<&Scene<'_>>,
    ) -> Result<(), RenderError> {
        if sky.iter().any(|layer| {
            !layer.owner().is(&self.owner)
                || (layer.width(), layer.height()) != (target.width(), target.height())
        }) {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "a sky layer is not a layer this compositor made of the target's size"
                    .into(),
            });
        }
        if models.is_empty() || self.models.post_antialiasing().is_temporal() {
            let items: Vec<crate::Item<'_>> = sky
                .iter()
                .map(|layer| crate::Item {
                    image: layer,
                    placement: Placement::Legacy(crate::LegacyTransform::IDENTITY),
                    crop: crate::Crop::NONE,
                    opacity: 1.0,
                    blend: BlendMode::Normal,
                    visible: true,
                    camera: None,
                    depth_run: 0,
                    depth: None,
                    occludes: false,
                })
                .collect();
            let canvas =
                jstream_media::FrameSize::new(target.width(), target.height()).map_err(|_| {
                    RenderError::Invalid {
                        what: "layer",
                        detail: "an empty target".into(),
                    }
                })?;
            self.render_into(
                &Scene {
                    canvas,
                    background: crate::Color::TRANSPARENT,
                    items: &items,
                },
                target,
            )?;
            self.paint_shared(target, models, true, surface)?;
            return match cards {
                Some(cards) => self.render_over(cards, target),
                None => Ok(()),
            };
        }
        let errors = self.errors();
        let drawn = self.paint_shared_models(target, models, false, (surface, sky), cards);
        errors.close(drawn)
    }

    /// [`Self::draw_shared_models`], its errors not yet collected.
    fn paint_shared_models(
        &mut self,
        target: &Image,
        models: &[SharedModel<'_>],
        keep_color: bool,
        (surface, sky): (Option<[&Image; 3]>, &[&Image]),
        cards: Option<&Scene<'_>>,
    ) -> Result<(), RenderError> {
        let sky_views: Vec<wgpu::TextureView> = sky
            .iter()
            .filter_map(|layer| layer.target().cloned())
            .collect();
        let surface_views = match surface {
            Some(layers) => {
                let views =
                    layers.map(|layer| layer.target().filter(|_| layer.owner().is(&self.owner)));
                let [Some(a), Some(b), Some(c)] = views else {
                    return Err(RenderError::Invalid {
                        what: "layer",
                        detail: "a surface target is not a layer this compositor made".into(),
                    });
                };
                if layers.iter().any(|layer| {
                    (layer.width(), layer.height()) != (target.width(), target.height())
                }) {
                    return Err(RenderError::Invalid {
                        what: "layer",
                        detail: "the surface buffer is not the shared pass's size".into(),
                    });
                }
                Some([a.clone(), b.clone(), c.clone()])
            }
            None => None,
        };
        self.ensure_scene_depth(target.width(), target.height());
        self.depth_on = true;
        let scene_depth = self
            .scene_depth
            .as_ref()
            .expect("ensure_scene_depth just set it")
            .view
            .clone();
        let target_view = target
            .target()
            .filter(|_| target.owner().is(&self.owner))
            .ok_or_else(|| RenderError::Invalid {
                what: "layer",
                detail: "the target is not a layer this compositor made".into(),
            })?
            .clone();
        // Multisampled at the models' samples: the steps draw into one
        // colour, depth and surface buffer of those samples, resolved once after the
        // last. What the pass draws over is copied into the samples first.
        // The temporal pass runs over a scene pass drawn over its sky, with one
        // sample, jittered, beside a motion buffer its prepass writes.
        let history_key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            Arc::as_ptr(target.identity()).addr().hash(&mut hasher);
            hasher.finish()
        };
        let temporal = (keep_color && self.models.post_antialiasing().is_temporal()).then(|| {
            self.models
                .begin_temporal(&self.gpu, (target.width(), target.height()), history_key)
        });
        let multi = if temporal.is_some() {
            None
        } else {
            self.models.begin_shared_multi(
                &self.gpu,
                (target.width(), target.height()),
                surface.is_some(),
                keep_color.then_some(&target_view),
            )
        };
        if let (Some(_), Some(layers)) = (&temporal, surface) {
            // Its prepass steps draw only depth and motion, so none clears the buffer.
            self.models.clear_surface(&self.gpu, &self.owner, layers)?;
        }
        let depth = match &multi {
            Some(multi) => multi.depth().clone(),
            None => scene_depth.clone(),
        };
        let pass_surface = match (&multi, &surface_views) {
            (Some(multi), Some(_)) => multi.surface().map(|views| views.map(Clone::clone)),
            (_, views) => views.clone(),
        };
        let pass_colour = multi
            .as_ref()
            .map(|multi| (multi.colour().clone(), multi.samples()));
        // A model whose box lies wholly off the target, or behind its viewer, shows
        // nothing of itself here: it is left out of every step.
        let seen: Vec<&SharedModel<'_>> = models
            .iter()
            .filter(|model| !crate::model::off_target(&model.draw, target))
            .collect();
        let pass = crate::model::SharedPass {
            target,
            depth: &depth,
            clear_color: !keep_color,
            clear_depth: true,
            surface: pass_surface
                .as_ref()
                .map(|views| [&views[0], &views[1], &views[2]]),
            multi: pass_colour
                .as_ref()
                .map(|(colour, samples)| (colour, *samples)),
            temporal: temporal
                .as_ref()
                .map(|(velocity, jitter, tick)| (*jitter, velocity, *tick)),
            sky: &sky_views,
        };
        // Each model is made ready once for all its steps.
        let mut prepared = Vec::with_capacity(seen.len());
        for model in &seen {
            let chains: Vec<Option<Arc<Mips>>> = model
                .draw
                .textures
                .iter()
                .map(|texture| {
                    texture
                        .image
                        .filter(|image| image.owner().is(&self.owner))
                        .map(|image| {
                            self.built_chain(image, self.mip_format, "jstream-render-model-texture")
                        })
                })
                .collect();
            let live: Vec<crate::model::LiveView<'_>> = chains
                .iter()
                .map(|chain| chain.as_ref().map(|chain| (&chain.whole.0, &chain.whole.1)))
                .collect();
            let lit = model.draw.lighting != jstream_media::model::Lighting::Unlit;
            let sky = model
                .draw
                .reflection
                .or(model
                    .draw
                    .environment
                    .and_then(|environment| environment.image))
                .filter(|_| lit);
            let probe = model
                .draw
                .probe
                .map(|probe| probe.image)
                .filter(|_| model.draw.lighting == jstream_media::model::Lighting::Scene);
            let (sky, probe) = (self.panorama_chain(sky), self.panorama_chain(probe));
            let panoramas = Panoramas {
                sky: sky.as_ref().map(|(image, mips)| (*image, &**mips)),
                probe: probe.as_ref().map(|(image, mips)| (*image, &**mips)),
            };
            // Which model of the pass this is for a temporal pass's motion: its place in
            // `models` and what it draws, kept from frame to frame.
            let key = {
                use std::hash::{Hash, Hasher};
                let at = (std::ptr::from_ref(*model).addr() - models.as_ptr().addr())
                    / std::mem::size_of::<SharedModel<'_>>().max(1);
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                (history_key, at, model.draw.model.identity()).hash(&mut hasher);
                hasher.finish()
            };
            prepared.push(self.models.prepare_shared(
                &self.gpu,
                &self.owner,
                &pass,
                model,
                (live.as_slice(), panoramas),
                key,
            )?);
        }
        // A faded or additive item writes no depth, even where its materials are opaque:
        // a model behind it must still be shaded there. Every model's prepass,
        // then every model's shading.
        let occluders: Vec<usize> = seen
            .iter()
            .enumerate()
            .filter(|(_, model)| !model.is_transparent() && model.draw.model.has_opaque())
            .map(|(index, _)| index)
            .collect();
        let mut steps: Vec<crate::model::SharedStep<'_>> = occluders
            .iter()
            .map(|&index| crate::model::SharedStep::Prepass(index))
            .chain(
                occluders
                    .iter()
                    .map(|&index| crate::model::SharedStep::Shade(index)),
            )
            .collect();
        // The sky the pass draws itself, where no opaque model covers a sample.
        if !sky_views.is_empty() {
            steps.push(crate::model::SharedStep::Sky);
        }
        // Then every transparent primitive, across models, far to near, in runs of one
        // model's. A faded item drawn as one picture is one step there, sorted by its
        // centre, with its own blended primitives. `usize::MAX`
        // marks it in place of a primitive. Each is keyed by how far in front of the
        // camera it is, farthest first.
        let mut order: Vec<(f64, usize, usize)> = prepared
            .iter()
            .enumerate()
            .flat_map(|(index, model)| {
                let own = model.faded.map(|centre| (centre, index, usize::MAX));
                let sorted = model
                    .transparent
                    .iter()
                    .filter(move |_| model.faded.is_none())
                    .map(move |&(depth, prim)| (depth, index, prim));
                own.into_iter().chain(sorted)
            })
            .collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let prims: Vec<usize> = order.iter().map(|bit| bit.2).collect();
        let faded_prims: Vec<Vec<usize>> = prepared
            .iter()
            .map(|model| model.transparent.iter().map(|&(_, prim)| prim).collect())
            .collect();
        // The cards after the pass are drawn between its transparent steps, by how far
        // in front of the camera each is, when the pass isn't
        // drawn for a temporal pass (whose jitter its steps carry) and has a card to
        // sort among them.
        let between = match cards {
            Some(cards) if temporal.is_none() && !order.is_empty() => card_order(cards)?
                .filter(|(keys, _)| !keys.is_empty())
                .map(|keys| (cards, keys)),
            _ => None,
        };
        if between.is_none() {
            steps.extend(transparent_steps(&order, &prims, &faded_prims));
        }
        // The steps go to the GPU in one submit (one more for a pass of many models), not
        // one each, after what the pass draws over is seeded and before it is resolved.
        // With every model off the target, the pass still clears what its first step
        // would have, so no earlier frame's models stay there.
        self.models.begin_batch(&self.gpu);
        let drawn = self
            .models
            .draw_shared(&self.gpu, &self.owner, &pass, &prepared, &steps);
        self.models.end_batch(&self.gpu);
        drawn?;
        if let Some(multi) = &multi {
            self.models.end_shared_multi(
                &self.gpu,
                multi,
                (&target_view, &scene_depth),
                surface_views
                    .as_ref()
                    .map(|views| [&views[0], &views[1], &views[2]]),
            );
            target.mark_changed();
        } else if let Some((velocity, _, tick)) = &temporal {
            self.models
                .end_temporal(&self.gpu, target, (velocity, history_key, *tick));
        } else {
            self.models.smooth_shared(&self.gpu, target);
        }
        match between {
            Some((cards, (mut keys, rest))) => {
                // The transparent steps go into the resolved target, one sample a pixel,
                // testing the resolved scene depth as the cards do.
                let after = crate::model::SharedPass {
                    target,
                    depth: &scene_depth,
                    clear_color: false,
                    clear_depth: false,
                    surface: None,
                    multi: None,
                    temporal: None,
                    sky: &[],
                };
                keys.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
                let (mut at, mut card) = (0, 0);
                while at < order.len() || card < keys.len() {
                    // A model's step before a card at the same distance.
                    let next_card = keys.get(card).map(|key| key.0);
                    if at < order.len() && next_card.is_none_or(|key| order[at].0 >= key) {
                        let end = at
                            + order[at..]
                                .iter()
                                .take_while(|bit| next_card.is_none_or(|key| bit.0 >= key))
                                .count();
                        let run = transparent_steps(&order[at..end], &prims[at..end], &faded_prims);
                        self.models
                            .draw_shared(&self.gpu, &self.owner, &after, &prepared, &run)?;
                        at = end;
                    } else {
                        let next_model = order.get(at).map(|bit| bit.0);
                        let end = card
                            + keys[card..]
                                .iter()
                                .take_while(|key| next_model.is_none_or(|model| key.0 > model))
                                .count();
                        let items: Vec<crate::Item<'_>> = keys[card..end]
                            .iter()
                            .map(|&(_, i)| cards.items[i])
                            .collect();
                        self.render_over(
                            &Scene {
                                canvas: cards.canvas,
                                background: cards.background,
                                items: &items,
                            },
                            target,
                        )?;
                        card = end;
                    }
                }
                if rest < cards.items.len() {
                    self.render_over(
                        &Scene {
                            canvas: cards.canvas,
                            background: cards.background,
                            items: &cards.items[rest..],
                        },
                        target,
                    )?;
                }
            }
            None => {
                if let Some(cards) = cards {
                    self.render_over(cards, target)?;
                }
            }
        }
        if let Some(layers) = surface {
            for layer in layers {
                layer.mark_changed();
                layer.set_content(None);
            }
        }
        Ok(())
    }

    /// Draws `draw` into `target` as [`Self::draw_model`] does, with what a
    /// screen-space reflection reads of it into `surface` as
    /// [`Self::draw_model_with_surface`] does when given, and its view depth into
    /// `depth`, a [`Self::depth_layer`] of `target`'s size, replacing what it held: what
    /// [`Self::draw_model_depth`] would add to it once emptied, read from the depth the
    /// layer's own pass tested instead of drawing the model a second time. The
    /// differences: a back face of a surface drawn one-sided, which shows nothing in the
    /// layer, holds no depth either, and multisampled, a texel at the model's edge that
    /// it covers under three quarters of holds none.
    ///
    /// # Errors
    /// As for [`Self::draw_model`] and [`Self::draw_model_with_surface`], and when
    /// `depth` isn't a depth layer this compositor made of `target`'s size.
    pub fn draw_model_and_depth(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
        surface: Option<[&Image; 3]>,
        depth: &Image,
    ) -> Result<(), RenderError> {
        self.draw_model_beside(draw, target, (surface, Some(depth)), &[])
    }

    /// [`Self::draw_model_and_depth`] of a model drawn into a layer of its own in a 3D
    /// scene whose other models are `nearer`: every fragment of it one of their
    /// opaque or masked surfaces hides is left out of `target` and `depth`, per sample,
    /// at `target`'s size and part of the canvas. Their depth is drawn first, in one pass,
    /// at `target`'s size, part and pixels; only their camera, geometry and model are
    /// read. One whose box on the layer misses the model's, or wholly farther than the
    /// model, can't hide it and is left out. Its layer then holds only what is in front of them,
    /// whatever its alpha, so it needs no depth test where it is placed. With no `nearer`
    /// left, this is [`Self::draw_model_and_depth`]. A layer drawn behind models is drawn
    /// again every time, as what hides it moves with them.
    ///
    /// # Errors
    /// As for [`Self::draw_model_and_depth`] and [`Self::draw_model_depth`].
    pub fn draw_model_and_depth_behind(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
        (surface, depth): (Option<[&Image; 3]>, &Image),
        nearer: &[ModelDraw<'_>],
    ) -> Result<(), RenderError> {
        self.draw_model_beside(draw, target, (surface, Some(depth)), nearer)
    }

    /// The depth layer of `target`'s size, extent and part of the canvas that `draw`'s
    /// layer goes behind: the opaque depth of those of `nearer` that can hide
    /// some of it, in one pass. `None` when none can: each one's box misses `draw`'s on
    /// the layer, or it is wholly farther than `draw` is, and the layer is then drawn as any
    /// other, and kept while its draw holds.
    fn behind_depth(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
        nearer: &[ModelDraw<'_>],
    ) -> Result<Option<Image>, RenderError> {
        let (width, height) = (target.width(), target.height());
        let (w, h) = target.extent();
        let extent = jstream_media::FrameSize::new(w, h).ok();
        let now = self.ticks;
        let kept = self
            .model_behind
            .as_ref()
            .filter(|(image, _)| (image.width(), image.height()) == (width, height))
            .map(|(image, _)| image.clone());
        let mut behind = match kept {
            Some(image) => image,
            None => self.depth_layer(width, height)?,
        };
        self.model_behind = Some((behind.clone(), now));
        if let Some(extent) = extent {
            behind.set_extent(extent);
        }
        behind.set_window(target.window());
        let reach = crate::model::view_reach(draw, &behind);
        let seen = crate::model::seen_region(draw, &behind);
        if seen.is_some_and(|seen| seen.width == 0 || seen.height == 0) {
            return Ok(None);
        }
        let hiding: Vec<ModelDraw<'_>> = nearer
            .iter()
            .filter(|other| {
                // One whose box doesn't meet the model's on the layer hides none of it.
                match (seen, crate::model::seen_region(other, &behind)) {
                    (Some(a), Some(b)) => {
                        a.x < b.x + b.width
                            && b.x < a.x + a.width
                            && a.y < b.y + b.height
                            && b.y < a.y + a.height
                    }
                    _ => !crate::model::off_target(other, &behind),
                }
            })
            .filter(|other| {
                // One whose nearest point is farther than `draw`'s farthest hides none
                // of it.
                match (reach, crate::model::view_reach(other, &behind)) {
                    (Some((_, farthest)), Some((nearest, _))) => nearest <= farthest,
                    _ => true,
                }
            })
            .copied()
            .collect();
        if hiding.is_empty() {
            return Ok(None);
        }
        // An open batch's steps may still read the frame uniform's slots this writes.
        self.models.flush_batch(&self.gpu);
        self.models
            .draw_behind(&self.gpu, &self.owner, &hiding, &behind)?;
        Ok(Some(behind))
    }

    /// Draws `draw` into `target` as [`Self::draw_model`] does, and what a screen-space
    /// reflection reads of it into `surface`, three layers of
    /// `target`'s size, cleared first, from the same shading, laid out as
    /// [`crate::DepthSurface`] says: its shading normal in its camera's viewing
    /// frame folded onto the octahedron, with `1 / w` and 1 where a scene-lit, not
    /// blended surface may have its reflection replaced; the split-sum BRDF its
    /// environment's reflection was weighed by with its roughness; and that reflection as
    /// it was added. Zero where its opaque surfaces aren't or their alpha is under one
    /// half.
    /// [`Self::merge_model_surface`] then puts it in its scene's surface buffer, so the
    /// model isn't drawn a second time for it.
    ///
    /// # Errors
    /// As for [`Self::draw_model`], and when a `surface` layer isn't a layer this
    /// compositor made of `target`'s size.
    pub fn draw_model_with_surface(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
        surface: [&Image; 3],
    ) -> Result<(), RenderError> {
        self.draw_model_beside(draw, target, (Some(surface), None), &[])
    }

    /// Merges a model's surface that [`Self::draw_model_with_surface`] drew into
    /// `layers` into `targets`, its scene's surface buffer, where it is nearer than what
    /// they hold since [`Self::clear_surface`]: one full-screen pass, cut to the box the
    /// model drew in when it said which.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when a layer or target isn't a layer this compositor made,
    /// or the three of either aren't one size. The layers may be smaller than the
    /// targets, for a model drawn with fewer pixels than its canvas: each of
    /// the buffer's texels takes the layers' texel it falls in.
    pub fn merge_model_surface(
        &mut self,
        layers: [&Image; 3],
        targets: [&Image; 3],
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        self.models.flush_batch(&self.gpu);
        errors.close(
            self.models
                .merge_surface(&self.gpu, &self.owner, layers, targets),
        )
    }

    fn draw_model_beside(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
        beside: (Option<[&Image; 3]>, Option<&Image>),
        nearer: &[ModelDraw<'_>],
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let behind = if nearer.is_empty() || draw.camera.is_none() {
            None
        } else {
            match self.behind_depth(draw, target, nearer) {
                Ok(behind) => behind,
                Err(err) => return errors.close(Err(err)),
            }
        };
        let chains: Vec<Option<Arc<Mips>>> = draw
            .textures
            .iter()
            .map(|texture| {
                texture
                    .image
                    .filter(|image| image.owner().is(&self.owner))
                    .map(|image| {
                        self.built_chain(image, self.mip_format, "jstream-render-model-texture")
                    })
            })
            .collect();
        let live: Vec<crate::model::LiveView<'_>> = chains
            .iter()
            .map(|chain| chain.as_ref().map(|chain| (&chain.whole.0, &chain.whole.1)))
            .collect();
        let live = live.as_slice();
        // As the model reads them: nothing unlit, and a probe only lit by its scene.
        let lit = draw.lighting != jstream_media::model::Lighting::Unlit;
        let sky = draw
            .reflection
            .or(draw.environment.and_then(|environment| environment.image))
            .filter(|_| lit);
        let probe = draw
            .probe
            .map(|probe| probe.image)
            .filter(|_| draw.lighting == jstream_media::model::Lighting::Scene);
        let (sky, probe) = (self.panorama_chain(sky), self.panorama_chain(probe));
        let panoramas = Panoramas {
            sky: sky.as_ref().map(|(image, mips)| (*image, &**mips)),
            probe: probe.as_ref().map(|(image, mips)| (*image, &**mips)),
        };
        let drawn =
            self.draw_model_focused(draw, target, (live, panoramas), beside, behind.as_ref());
        errors.close(drawn)
    }

    /// `image`'s mip chain of its whole picture, held as `format`, rebuilt first when
    /// the image changed since its last build.
    fn built_chain(&self, image: &Image, format: MipFormat, label: &'static str) -> Arc<Mips> {
        let whole = Region::whole(image.width(), image.height());
        let chain = self.chain_of(image, (whole, 0), format);
        if chain.claim(image) {
            let lock = self.gpu.submit.clone();
            let submitting = lock.lock();
            let mut encoder = self.gpu.work_encoder(label);
            chain.record(&self.gpu.device, &mut encoder, &self.mip_pipelines, image);
            self.gpu.submit_work(encoder);
            drop(submitting);
        }
        chain
    }

    /// The mip chain a blurred reflection reads of `image`, a sky picture or a probe's
    /// capture this compositor made, with the image, its blurred levels made from it
    /// (`panorama_blur.rs`) since its last build.
    pub(crate) fn panorama_chain<'a>(
        &self,
        image: Option<&'a Image>,
    ) -> Option<(&'a Image, Arc<Mips>)> {
        let image = image.filter(|image| image.owner().is(&self.owner))?;
        // Full precision: a surface reflects a panorama's light past 1, such as a sun's.
        let chain = self.built_chain(image, MipFormat::Full, "jstream-render-panorama-mips");
        let pipeline = self
            .panorama_blur
            .get_or_init(|| BlurPipeline::new(&self.gpu));
        let blurred = chain
            .blurred
            .get_or_init(|| Blurred::new(&self.gpu.device, &self.gpu.queue, pipeline, &chain));
        if blurred.claim(&chain) {
            let lock = self.gpu.submit.clone();
            let submitting = lock.lock();
            let mut encoder = self.gpu.work_encoder("jstream-render-panorama-blur");
            blurred.record(&mut encoder, pipeline);
            self.gpu.submit_work(encoder);
            drop(submitting);
        }
        Some((image, chain))
    }

    /// [`Self::draw_model`], its errors not yet collected. When the model's camera has
    /// depth of field, the model and its view depth are drawn into layers of
    /// their own first, and the model's focus passes blur them into `target`. `live` is
    /// the live textures' mip chains and the panoramas' chains, as [`Self::draw_model`]
    /// made them.
    fn draw_model_focused(
        &mut self,
        draw: &ModelDraw<'_>,
        target: &Image,
        live: (&[crate::model::LiveView<'_>], Panoramas<'_>),
        (surface, view_depth): (Option<[&Image; 3]>, Option<&Image>),
        behind: Option<&Image>,
    ) -> Result<(), RenderError> {
        // The canvas the model is placed on, which the target may hold with fewer
        // pixels: the layers the passes read are the target's size, and stand
        // for the same canvas.
        let canvas = crate::model::canvas_of(target);
        let view = draw
            .camera
            .and_then(|camera| camera.view(canvas).ok())
            .filter(|view| view.focus().is_some());
        let Some(view) = view else {
            return self.models.draw(
                &self.gpu,
                &self.owner,
                draw,
                target,
                live,
                (surface, view_depth, behind),
            );
        };
        let (width, height) = (target.width(), target.height());
        self.model_focus.used = Some(self.ticks);
        let (mut colour, mut depth) = self.model_focus_layers(width, height)?;
        if let Ok(extent) = jstream_media::FrameSize::new(canvas.width, canvas.height) {
            colour.set_extent(extent);
            depth.set_extent(extent);
        }
        // The depth the focus reads is the caller's view depth when it asked for one,
        // so neither is drawn apart from the layer.
        let depth = view_depth.cloned().unwrap_or(depth);
        self.models.draw(
            &self.gpu,
            &self.owner,
            draw,
            &colour,
            live,
            (surface, Some(&depth), behind),
        )?;
        self.focus_into(&colour, depth, view, target)
    }

    /// Blurs `colour` by its view depth `depth` through `view`'s depth of field into
    /// `target` with the depth-of-field passes, as a model with depth of field is drawn.
    fn focus_into(
        &mut self,
        colour: &Image,
        depth: Image,
        view: jstream_protocol::CameraView,
        target: &Image,
    ) -> Result<(), RenderError> {
        let slot = self
            .model_focus
            .filter
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut focus = slot.take().unwrap_or_else(|| {
            filter::VideoFilter::of(
                crate::model::focus::KIND,
                Box::new(crate::model::focus::ModelFocus::default()),
            )
        });
        focus.set_depth(Some(filter::ViewDepth {
            view: Some(view),
            ..filter::ViewDepth::new(Arc::new(depth), view.focal_px())
        }));
        let drawn = self.filter_into(&mut focus, colour, target, FilterClock::default());
        focus.set_depth(None);
        *self
            .model_focus
            .filter
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(focus);
        drawn
    }

    /// The colour and depth layers a model with depth of field is drawn into first, of
    /// `width` by `height`, kept while the size holds.
    fn model_focus_layers(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(Image, Image), RenderError> {
        if let Some((colour, depth)) = &self.model_focus.layers
            && (colour.width(), colour.height()) == (width, height)
        {
            return Ok((colour.clone(), depth.clone()));
        }
        let layers = (self.layer(width, height)?, self.depth_layer(width, height)?);
        self.model_focus.layers = Some(layers.clone());
        Ok(layers)
    }

    /// Draws a 3D scene's sky backdrop into `target`, a [`Self::layer`] of the canvas
    /// size, replacing every texel: the sky of `sky.environment` along each
    /// pixel's ray from `sky.camera`, infinitely far away, with its stars, at
    /// `sky.opacity`. A scene then places the layer under its items.
    ///
    /// A layer that still holds the same sky from an earlier call (the same values
    /// through a camera looking the same way, and a picture that hasn't changed) is not
    /// drawn again, so a still camera pays for its sky once.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when `target` is not a layer this compositor made, or the
    /// camera can't be seen on it.
    pub fn draw_sky(
        &mut self,
        sky: &crate::SkyDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let runtime = self
            .sky
            .get_or_insert_with(|| crate::sky::SkyRuntime::new(&self.gpu));
        let compact = self.mip_format == MipFormat::Compact;
        errors.close(runtime.draw(&self.gpu, &self.owner, sky, target, compact))
    }

    /// Draws a 3D scene's ground into `target`, a [`Self::layer`] of the canvas size,
    /// replacing every texel: the level plane `y = ground.height_px` seen
    /// through `ground.camera`, covered with `ground.surface`, lit by the scene's lights
    /// and sky, and transparent where the plane isn't (above the horizon, or everywhere
    /// with the camera below it). A scene then places the layer over its sky and under
    /// its items.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when `target` is not a layer this compositor made, or the
    /// camera can't be seen on it.
    pub fn draw_ground(
        &mut self,
        ground: &crate::GroundDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let drawn = self.draw_ground_focused(ground, target);
        errors.close(drawn)
    }

    /// [`Self::draw_ground`], its errors not yet collected. Through a camera with depth
    /// of field, the ground and its view depth are drawn into the layers a
    /// model with depth of field is drawn into first, and the depth-of-field passes blur them
    /// into `target` by the ground's own distance, as a model's are.
    fn draw_ground_focused(
        &mut self,
        ground: &crate::GroundDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let canvas = crate::model::canvas_of(target);
        let view = ground
            .camera
            .view(canvas)
            .ok()
            .filter(|view| view.focus().is_some());
        let gpu = &self.gpu;
        let runtime = self
            .ground
            .get_or_insert_with(|| crate::ground::GroundRuntime::new(gpu));
        let Some(view) = view else {
            return runtime.draw(&self.gpu, &self.owner, ground, target);
        };
        self.model_focus.used = Some(self.ticks);
        let (colour, depth) = self.model_focus_layers(target.width(), target.height())?;
        let runtime = self
            .ground
            .as_mut()
            .expect("the ground's runtime was just made");
        runtime.draw(&self.gpu, &self.owner, ground, &colour)?;
        runtime.draw_depth(&self.gpu, &self.owner, ground, &depth, true)?;
        self.focus_into(&colour, depth, view, target)
    }

    /// Max-blends `ground`'s view depth into `target`, a [`Self::depth_layer`]:
    /// its `1 / w` wherever it is at least half opaque, so the depth-aware
    /// filters (fog, ambient occlusion, depth of field, `floor_reflection`) see the ground
    /// as they see a card or a model. Its lights, shadows, sky and mirror are ignored.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when `target` is not a depth layer this compositor made
    /// or the camera can't be seen on it.
    pub fn draw_ground_depth(
        &mut self,
        ground: &crate::GroundDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let runtime = self
            .ground
            .get_or_insert_with(|| crate::ground::GroundRuntime::new(&self.gpu));
        errors.close(runtime.draw_depth(&self.gpu, &self.owner, ground, target, false))
    }

    /// How many grounds [`Self::draw_ground`] drew.
    #[cfg(test)]
    pub(crate) fn ground_draws(&self) -> u64 {
        self.ground.as_ref().map_or(0, |ground| ground.draws)
    }

    /// Resamples a reflection probe's six `faces` into `target`, the panorama a surface
    /// inside its box reads, replacing every texel: an
    /// equirectangular panorama in the scene's axes, its centre along -z and up at its
    /// top, premultiplied linear light with alpha where a face saw something. `target`
    /// is a [`Self::layer`] four faces wide and two high.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when a face or `target` is not a layer this compositor
    /// made, the faces aren't squares of one size, or `target` isn't four by two of them.
    pub fn resample_probe(
        &mut self,
        faces: &[crate::ProbeFace<'_>; 6],
        target: &Image,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let runtime = self
            .probe
            .get_or_insert_with(|| crate::probe::ProbeRuntime::new(&self.gpu));
        errors.close(runtime.resample(&self.gpu, &self.owner, faces, target))
    }

    /// How many skies [`Self::draw_sky`] drew, not counting the calls a layer already
    /// held the sky of.
    #[cfg(test)]
    pub(crate) fn sky_draws(&self) -> u64 {
        self.sky.as_ref().map_or(0, |sky| sky.draws)
    }

    /// How many deep skies [`Self::draw_sky`] has baked.
    #[cfg(test)]
    pub(crate) fn sky_bakes(&self) -> u64 {
        self.sky.as_ref().map_or(0, |sky| sky.baked)
    }

    /// How many seeds' deep skies are kept now.
    #[cfg(test)]
    pub(crate) fn sky_bakes_kept(&self) -> usize {
        self.sky.as_ref().map_or(0, |sky| sky.kept_bakes())
    }

    /// Lights a card's picture by its 3D scene: `card.image`, the
    /// picture flat in its box layer, shaded texel by texel where that layer sits in the
    /// scene (its lights, their shadows and its environment, seen from its camera's side)
    /// into `target`, a layer of the same size, replacing what it held.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when the picture or `target` is not a layer this
    /// compositor made, when the two differ in size, or when the geometry or camera
    /// can't be placed.
    pub fn light_card(&mut self, card: &CardDraw<'_>, target: &Image) -> Result<(), RenderError> {
        let errors = self.errors();
        if (card.image.width(), card.image.height()) != (target.width(), target.height()) {
            return errors.close(Err(RenderError::Invalid {
                what: "layer",
                detail: "a lit card's picture and its target differ in size".into(),
            }));
        }
        let sky = card.environment.and_then(|environment| environment.image);
        let probe = card.probe.map(|probe| probe.image);
        let (sky, probe) = (self.panorama_chain(sky), self.panorama_chain(probe));
        let panoramas = Panoramas {
            sky: sky.as_ref().map(|(image, mips)| (*image, &**mips)),
            probe: probe.as_ref().map(|(image, mips)| (*image, &**mips)),
        };
        errors.close(
            self.models
                .light_card(&self.gpu, &self.owner, card, target, panoramas),
        )
    }

    /// Refills `image`, an upload this compositor made, with new tightly packed
    /// straight-alpha sRGB RGBA8 of the same size, without allocating a texture. Frames
    /// already submitted keep sampling the old contents.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when `image` is not an upload this compositor made, and
    /// [`RenderError::ImageBytes`] when `rgba` is not its `width * height * 4` bytes.
    pub fn rewrite_rgba8(&self, image: &Image, rgba: &[u8]) -> Result<(), RenderError> {
        let errors = self.errors();
        errors.close(image::rewrite(&self.maker(), image, rgba))
    }

    /// Uploads a CPU video frame read as opaque: packed RGBA8 or BGRA8, or NV12 with its
    /// matrix and range, converted to premultiplied linear on the GPU. A
    /// capture's alpha means nothing, so every texel is opaque.
    ///
    /// # Errors
    /// [`RenderError::UnsupportedTexture`] for another layout, [`RenderError::Invalid`]
    /// for planes too short for the frame or an odd-sized NV12 frame's missing chroma,
    /// and [`RenderError::TooLarge`] when a side exceeds the adapter limit.
    pub fn upload_frame(&self, frame: &jstream_media::VideoFrame) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::upload_frame(&self.maker(), frame))
    }

    /// [`Self::upload_frame`] into a texture of `to` texels, smaller than the frame each
    /// way or its size, placed at the frame's size: each texel is the mean of the
    /// frame's texels under it, in premultiplied linear light.
    pub(crate) fn upload_frame_into(
        &self,
        frame: &jstream_media::VideoFrame,
        to: (u32, u32),
    ) -> Result<Image, RenderError> {
        let errors = self.errors();
        errors.close(image::upload_frame_into(&self.maker(), frame, to))
    }

    /// Refills `image`, an upload this compositor made of a frame of `frame`'s size
    /// (whole, or held smaller), with `frame` as [`Self::upload_frame`] reads it, without
    /// allocating a texture.
    ///
    /// # Errors
    /// As for [`Self::upload_frame`], and [`RenderError::Invalid`] when `image` is not
    /// an upload this compositor made of a frame of that size.
    pub fn rewrite_frame(
        &self,
        image: &Image,
        frame: &jstream_media::VideoFrame,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        errors.close(image::rewrite_frame(&self.maker(), image, frame))
    }

    /// Draws `filter` over `input` into a new layer of the filter's
    /// [`VideoFilter::output_size`], at the media-clock time `clock`. The filter keeps
    /// its state, so a stateful kind (a video delay) must see every frame in order.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] when `input` came from another compositor,
    /// [`RenderError::TooLarge`] for an output past the adapter limit, and
    /// [`RenderError::Sync`] when staging an imported input or reference image fails.
    pub fn apply_filter(
        &mut self,
        filter: &mut VideoFilter,
        input: &Image,
        clock: FilterClock,
    ) -> Result<Image, RenderError> {
        self.check_filter_input(input)?;
        let (width, height) = filter.output_size(input.width(), input.height());
        let output = self.layer(width, height)?;
        self.apply_filter_into(filter, input, &output, clock)?;
        Ok(output)
    }

    /// [`Self::apply_filter`] into `output`, a [`Self::layer`] of the filter's
    /// [`VideoFilter::output_size`] for `input`, replacing what it held. The layer is
    /// reused, so a chain that runs every frame allocates no output texture, and a
    /// multi-pass kind keeps its scratch layers between calls at a steady size. Earlier
    /// submits that read
    /// `output` are ordered before this one, so they keep its old contents.
    ///
    /// # Errors
    /// As for [`Self::apply_filter`]; also [`RenderError::Invalid`] when `output` is not
    /// a layer this compositor made, is not the filter's output size, or is `input`.
    pub fn apply_filter_into(
        &mut self,
        filter: &mut VideoFilter,
        input: &Image,
        output: &Image,
        clock: FilterClock,
    ) -> Result<(), RenderError> {
        let errors = self.errors();
        let drawn = self.filter_into(filter, input, output, clock);
        errors.close(drawn)
    }

    /// [`Self::apply_filter_into`], its errors not yet collected.
    fn filter_into(
        &mut self,
        filter: &mut VideoFilter,
        input: &Image,
        output: &Image,
        clock: FilterClock,
    ) -> Result<(), RenderError> {
        self.check_filter_input(input)?;
        let invalid = |detail: String| RenderError::Invalid {
            what: "filter output",
            detail,
        };
        if !output.owner().is(&self.owner) || output.target().is_none() {
            return Err(invalid(
                "the output is not a layer this compositor made".into(),
            ));
        }
        if output.texture() == input.texture() {
            return Err(invalid("a filter cannot draw into its own input".into()));
        }
        let size = filter.output_size(input.width(), input.height());
        if (output.width(), output.height()) != size {
            return Err(invalid(format!(
                "the output is {}x{}, but the filter draws {}x{}",
                output.width(),
                output.height(),
                size.0,
                size.1
            )));
        }
        let mut encoder = self.gpu.work_encoder("jstream-render-filter");
        // Its pixel-unit settings count in the input's extent: scaled to its texels
        // before the pass says its reach or draws.
        filter.fit(input);
        let padding = filter.pad();
        let (pass, scratch) = filter.parts();
        let timing = match (&mut self.timer, pass.timed()) {
            (Some(timer), Some(kind)) => timer.begin(&mut encoder, kind),
            _ => None,
        };
        let bound = bound_of(input, padding, size, pass.reach());
        scratch.begin();
        let mut ctx = filter::Ctx {
            gpu: &self.gpu,
            maker: Maker {
                gpu: &self.gpu,
                layout: &self.image_layout,
                sampler: &self.sampler,
                owner: &self.owner,
                ingest: &self.ingest,
                compact: self.mip_format == MipFormat::Compact,
            },
            runtime: &mut self.filters,
            encoder: &mut encoder,
            clock,
            holds: &mut self.staged,
            scratch,
            bound,
            wipe: &self.wipe,
            written: Vec::new(),
        };
        ctx.holds.clear();
        let encoded = if padding == 0 {
            pass.encode(&mut ctx, input, output)
        } else {
            let grow = |side: u32| side.saturating_add(padding.saturating_mul(2));
            ctx.scratch(grow(input.width()), grow(input.height()))
                .and_then(|padded| {
                    filter::pad(&mut ctx, input, padding, &padded)?;
                    pass.encode(&mut ctx, &padded, output)
                })
        };
        ctx.hold(input);
        ctx.scratch.end();
        let written = std::mem::take(&mut ctx.written);
        if let Err(err) = encoded {
            self.staged.clear();
            if let (Some(timer), Some(timing)) = (&mut self.timer, timing) {
                timer.abandon(timing);
            }
            return Err(err);
        }
        if let (Some(timer), Some(timing)) = (&self.timer, &timing) {
            timer.end(&mut encoder, timing);
        }
        // Staged only once recording succeeded, right before the submit it arms, and
        // handed back to the platform at the end of that submit, as `render` does: the
        // input's hold and those of the images the filter reads besides it, each once.
        // The submit lock is held from staging through the submit, as in `render`.
        let submitting = self.gpu.submit.lock();
        for (sync, _) in &self.staged {
            if let Err(err) = sync.stage(&self.gpu.queue) {
                self.staged.clear();
                if let (Some(timer), Some(timing)) = (&mut self.timer, timing) {
                    timer.abandon(timing);
                }
                return Err(RenderError::Sync(err));
            }
        }
        self.record_release(&mut encoder);
        self.gpu.submit_work(encoder);
        // What each image drawn into can hold now: a filter can draw
        // anywhere in its output, unless what it reads is bounded and its kind says how
        // far past that it draws, and every draw is then cut to that.
        // Each is marked changed first, as every write of an image's texels is: what
        // remembers an image by its change count (a mip chain, [`Image::seen`]) must
        // see a filter's output move on.
        let marked = written
            .iter()
            .any(|(image, _)| image.texture() == output.texture());
        for (image, content) in written {
            image.mark_changed();
            image.set_content(content);
        }
        if !marked {
            output.mark_changed();
        }
        drop(submitting);
        if let (Some(timer), Some(timing)) = (&self.timer, timing) {
            timer.submitted(timing);
        }
        // The platform reuses a frame's texture once nothing holds it.
        self.staged.clear();
        Ok(())
    }

    fn check_filter_input(&self, input: &Image) -> Result<(), RenderError> {
        if input.owner().is(&self.owner) {
            Ok(())
        } else {
            Err(RenderError::Invalid {
                what: "image",
                detail: "the filter input was made by another compositor".into(),
            })
        }
    }

    /// Starts timing each effect-pack filter or shader source this compositor applies
    /// on the GPU, for [`Self::gpu_times`] to collect, and says whether it does:
    /// `false` on a device without timestamp queries. A compositor times nothing until
    /// asked, so one whose times nobody collects (a preview's) spends nothing on them.
    pub fn time_passes(&mut self) -> bool {
        if self.timer.is_none() {
            self.timer = crate::timer::PassTimer::new(&self.gpu.device, &self.gpu.queue);
        }
        self.timer.is_some()
    }

    /// Hands `measured` the GPU time of each effect-pack filter or shader source applied
    /// since the last call whose time has come back, with its kind ID, and of each
    /// built-in 3D extra (ambient occlusion, volumetric fog, screen-space reflections),
    /// with its kind. A time
    /// comes back a frame or two after its draw, read without waiting, and allocates
    /// nothing. Nothing before [`Self::time_passes`], or on a device without timestamp
    /// queries.
    pub fn gpu_times(&mut self, measured: impl FnMut(&str, std::time::Duration)) {
        if let Some(timer) = &mut self.timer {
            timer.collect(&self.gpu.device, measured);
        }
    }

    /// Opens a frame whose units' GPU time is measured, tagged `tag` for
    /// [`Self::gpu_units`] (`spans.rs`): whether it is timed. It isn't on a
    /// device without `TIMESTAMP_QUERY`, or while every frame set is still on its way.
    pub fn begin_gpu_frame(&mut self, tag: u64) -> bool {
        self.gpu.spans.begin(tag)
    }

    /// Names the unit the compositor's work belongs to from now on, while a frame is
    /// timed; `None` times what follows as no unit's.
    pub fn gpu_unit(&mut self, unit: Option<u32>) {
        self.gpu.spans.unit(unit);
    }

    /// Names the part of the current unit the compositor's work is from now on, while
    /// a frame is timed: its spans come back under the unit's id with `part` in its top
    /// bits ([`crate::gpu_unit_part`]). `0` names none; [`Self::gpu_unit`] clears it.
    pub fn gpu_part(&mut self, part: u8) {
        self.gpu.spans.part(part);
    }

    /// Closes the frame [`Self::begin_gpu_frame`] opened, sending its timestamps to be
    /// read without waiting.
    pub fn end_gpu_frame(&mut self) {
        let _submitting = self.gpu.submit.lock();
        self.gpu.spans.end(&self.gpu.device, &self.gpu.queue);
    }

    /// Hands each unit's GPU time in every timed frame read since the last call to
    /// `measured`, with the frame's tag: `(tag, unit, time)`. Polls the device without
    /// waiting, and allocates nothing.
    pub fn gpu_units(&mut self, measured: impl FnMut(u64, u32, std::time::Duration)) {
        self.gpu.spans.collect(&self.gpu.device, measured);
    }

    /// Whether the device can measure GPU time ([`Self::begin_gpu_frame`]).
    pub fn times_gpu(&self) -> bool {
        self.gpu.spans.supported()
    }

    /// The device images and targets are created on.
    pub fn device(&self) -> &wgpu::Device {
        &self.gpu.device
    }

    /// The queue [`Self::render`] submits to.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.gpu.queue
    }

    /// The lock held from staging a platform frame through the submit it arms on
    /// [`Self::queue`]: the context's on a platform context, else the compositor's own.
    pub(crate) fn submit_lock(&self) -> &jstream_platform::SubmitLock {
        &self.gpu.submit
    }

    /// Submits `work` on [`Self::queue`], timed with the unit the drawer is timing, if
    /// any (`Gpu::submit_work`). The caller holds [`Self::submit_lock`].
    pub(crate) fn submit_work(&self, work: crate::gpu::WorkEncoder) -> wgpu::SubmissionIndex {
        self.gpu.submit_work(work)
    }

    /// An encoder for work [`Self::submit_work`] submits (`Gpu::work_encoder`).
    pub(crate) fn work_encoder(&self, label: &str) -> crate::gpu::WorkEncoder {
        self.gpu.work_encoder(label)
    }

    /// The adapter the device was opened on.
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.gpu.adapter
    }

    /// The platform context this compositor was opened on ([`Self::on_context`]), or
    /// `None` when it opened a device of its own. A texture made on that context can be
    /// imported here; one from another context or device can't.
    pub fn context(&self) -> Option<&jstream_platform::ContextKey> {
        self.gpu.context.as_ref()
    }

    /// Why the device was lost, from wgpu's device-lost callback: `destroyed`, or `lost by
    /// the driver` (a reset after a hang, Windows' TDR, a removed GPU) with the driver's
    /// message. `None` while the device is usable. wgpu reports a loss when the device
    /// is polled, so this polls it once, without waiting.
    ///
    /// Once it is lost, calls on this compositor fail or draw nothing. Nothing comes
    /// back: open a new compositor ([`Self::open`]) and upload the images again.
    pub fn lost(&self) -> Option<String> {
        if self.gpu.faults.lost.get().is_none() {
            let _ = self.gpu.device.poll(wgpu::PollType::Poll);
        }
        self.gpu.faults.lost.get().cloned()
    }

    /// Why the device was lost, when wgpu has already said so ([`Self::lost`]), without
    /// polling: cheap enough to ask before every frame. The callback runs on a poll, and
    /// the compositor polls its device as it reads frames back.
    pub fn lost_already(&self) -> Option<&str> {
        self.gpu.faults.lost.get().map(String::as_str)
    }

    /// Destroys the device, as a driver reset would lose it: tests that stand in for a
    /// loss, and a host that gives a device up on purpose, call this and never
    /// `wgpu::Device::destroy` itself. The loss is recorded first ([`Self::lost`] says
    /// `destroyed`), once no thread is reading one of the device's mapped buffers, such
    /// as a readback's copier: the next poll of a destroyed device frees its buffers, so
    /// a read still under way would read freed memory.
    pub fn destroy_device(&self) {
        self.gpu.faults.mark_lost("destroyed".to_owned());
        self.gpu.device.destroy();
    }

    /// How this compositor's device has failed, shared with every compositor on it.
    pub(crate) fn faults(&self) -> &Arc<Faults> {
        &self.gpu.faults
    }

    /// The first uncaptured wgpu error on this compositor's device since the last call:
    /// one no call returned, such as a validation error in a submitted command. wgpu's
    /// default would panic on it. The compositor installs its own handler instead, so a
    /// lost device's invalid resources fail the frame rather than the thread; an error
    /// before a loss is also logged, as `uncaptured wgpu error`, once until it is taken:
    /// `render` takes it each frame, so one that recurs is logged once per frame.
    pub fn take_error(&self) -> Option<String> {
        self.gpu
            .faults
            .error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// A one-line description of the adapter, for logs and test output.
    pub fn adapter_description(&self) -> String {
        self.gpu.description()
    }

    /// How many render pipelines were made on this compositor's device, by any
    /// compositor on it, not counting the ones a compositor found made already
    /// (`pipelines.rs`). Each one made compiled its shaders; a draw that leaves the
    /// count as it was waited for none.
    pub fn pipelines_made(&self) -> u64 {
        self.gpu
            .built
            .makes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A second compositor on this one's device and queue, as two `on_context` calls on
    /// one `GpuContext` would make. Tests use it to check that images do not cross over.
    #[cfg(test)]
    pub(crate) fn sibling(&self) -> Self {
        let mut sibling = Self::new(Gpu {
            device: self.gpu.device.clone(),
            queue: self.gpu.queue.clone(),
            adapter: self.gpu.adapter.clone(),
            max_texture_dimension_2d: self.gpu.max_texture_dimension_2d,
            max_buffer_size: self.gpu.max_buffer_size,
            max_storage_binding: self.gpu.max_storage_binding,
            software: self.gpu.software,
            context: self.gpu.context.clone(),
            faults: Arc::clone(&self.gpu.faults),
            submit: self.gpu.submit.clone(),
            spans: Arc::clone(&self.gpu.spans),
            built: Arc::clone(&self.gpu.built),
        });
        sibling.blending = self.blending;
        sibling.mip_format = self.mip_format;
        sibling
    }

    pub(crate) fn maker(&self) -> Maker<'_> {
        Maker {
            gpu: &self.gpu,
            layout: &self.image_layout,
            sampler: &self.sampler,
            owner: &self.owner,
            ingest: &self.ingest,
            compact: self.mip_format == MipFormat::Compact,
        }
    }

    fn new(gpu: Gpu) -> Self {
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let image_layout = image_layout(&gpu.device);
        let composite_shader = shader(&gpu.device, "jstream-render-composite", COMPOSITE_SOURCE);
        let resolve_layout = resolve_layout(&gpu.device);
        // The backdrop is bound as the resolve's input is: one unfiltered FP16 texture.
        let blends_for = |encoded| {
            BlendPipelines::new(
                &gpu.device,
                &Layouts {
                    image: &image_layout,
                    backdrop: &resolve_layout,
                    shader: &composite_shader,
                    encoded,
                    built: &gpu.built,
                },
                None,
            )
        };
        let blends = blends_for(false);
        let encoded_blends = blends_for(true);
        let depth_copier = blend::depth_copier(
            &gpu.device,
            &Layouts {
                image: &image_layout,
                backdrop: &resolve_layout,
                shader: &composite_shader,
                encoded: false,
                built: &gpu.built,
            },
        );
        let composite_shader_kept = composite_shader.clone();
        let resolve_shader = shader(
            &gpu.device,
            "jstream-render-resolve",
            include_str!("resolve.wgsl"),
        );
        let resolve_input = resolve_input_layout(&gpu.device);
        let resolve = resolve_pipeline(
            &gpu.device,
            &resolve_input,
            &resolve_shader,
            ("fs", wgpu::TextureFormat::Rgba8UnormSrgb),
        );
        let resolve_encoded = resolve_pipeline(
            &gpu.device,
            &resolve_input,
            &resolve_shader,
            ("fs_encoded", wgpu::TextureFormat::Rgba8UnormSrgb),
        );
        // The decode reads the backdrop with a load, so it binds the texture alone.
        let decode = resolve_pipeline(
            &gpu.device,
            &resolve_layout,
            &resolve_shader,
            ("fs_decode", wgpu::TextureFormat::Rgba16Float),
        );
        let over_layout = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("jstream-render-resolve-over"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(OVER_BYTES),
                    },
                    count: None,
                }],
            });
        let resolve_layer = resolve_pipeline_of(
            &gpu.device,
            &[&image_layout, &over_layout],
            &resolve_shader,
            ("fs_layer", wgpu::TextureFormat::Rgba8UnormSrgb),
        );
        let over = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-resolve-over"),
            size: OVER_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let over_bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-resolve-over"),
            layout: &over_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: over.as_entire_binding(),
            }],
        });
        // Nearest and clamped: the resolve samples each texel's centre.
        let resolve_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-resolve"),
            ..Default::default()
        });
        let filters = filter::Runtime::new(&gpu.device);
        let wipe = Wipe::new(&gpu.device);
        let mip_pipelines = MipPipelines::new(&gpu.device, &image_layout);
        let models = ModelRuntime::new(&gpu);
        let vertex_buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-vertices"),
            size: VERTEX_STRIDE * u64::from(MAX_VERTICES_PER_ITEM),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            gpu,
            owner: Owner::default(),
            sampler,
            image_layout,
            blends,
            depth_copier,
            encoded_blends,
            composite_shader: composite_shader_kept,
            depth_pipelines: None,
            scene_depth: None,
            spare_scene_depth: None,
            depth_on: false,
            resume: false,
            blending: Blending::Linear,
            backdrop: None,
            ticks: 0,
            logged_reserve: 0,
            cache_bytes: 0,
            resolve_layout,
            resolve_input,
            resolve_sampler,
            resolve,
            resolve_encoded,
            decode,
            resolve_layer,
            over,
            over_bind,
            #[cfg(test)]
            resolved_layer: false,
            targets: None,
            spare: Vec::new(),
            renders: 0,
            #[cfg(test)]
            targets_made: 0,
            #[cfg(test)]
            kept_layers: 0,
            patches: Vec::new(),
            #[cfg(test)]
            patched_texels: 0,
            vertices: Vec::new(),
            vertex_buffer,
            draws: Vec::new(),
            drawn: None,
            order: Vec::new(),
            staged: Vec::new(),
            filters,
            wipe,
            mip_pipelines,
            mip_format: MipFormat::Full,
            panorama_blur: std::sync::OnceLock::new(),
            models,
            model_focus: ModelFocusRun::default(),
            model_behind: None,
            sky: None,
            ground: None,
            probe: None,
            readback_wait: std::time::Duration::ZERO,
            timer: None,
            ingest: Mutex::new(None),
            own_errors: false,
        }
    }

    /// The scopes for one call, when this compositor keeps its own errors.
    fn errors(&self) -> Errors {
        Errors::open(&self.gpu.device, self.own_errors)
    }

    /// Runs `call` inside [`Self::errors`]'s scopes, for a call made outside this file
    /// that creates resources on the device, such as `lut_image`'s texture.
    pub(crate) fn scoped<T>(
        &self,
        call: impl FnOnce() -> Result<T, RenderError>,
    ) -> Result<T, RenderError> {
        let errors = self.errors();
        errors.close(call())
    }

    fn prepare(&mut self, scene: &Scene<'_>) -> Result<(), RenderError> {
        self.vertices.clear();
        self.draws.clear();
        self.drawn = None;
        let canvas_w = scene.canvas.width() as f32;
        let canvas_h = scene.canvas.height() as f32;
        // Stacking order, or far to near within each run of items seen through one camera
        // that sorts, in one `depth_run`; equal depths keep
        // stacking order.
        self.order.clear();
        self.order.extend(
            scene
                .items
                .iter()
                .enumerate()
                .map(|(index, _)| (0.0, index)),
        );
        let mut start = 0;
        while start < scene.items.len() {
            let (camera, run) = (scene.items[start].camera, scene.items[start].depth_run);
            let end = scene.items[start..]
                .iter()
                .position(|item| item.camera != camera || item.depth_run != run)
                .map_or(scene.items.len(), |run| start + run);
            if let Some(camera) = camera.filter(|camera| camera.depth_sort) {
                let view = view_of(camera, scene)?;
                for slot in &mut self.order[start..end] {
                    slot.0 = place::depth(&view, scene.items[slot.1].placement);
                }
                // Unstable, so it allocates nothing; the index breaks ties, which keeps
                // stacking order among items at one depth.
                self.order[start..end]
                    .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            }
            start = end;
        }
        let mut view: Option<(jstream_protocol::SceneCamera, jstream_protocol::CameraView)> = None;
        for at in 0..self.order.len() {
            let index = self.order[at].1;
            let item = &scene.items[index];
            // Checked for hidden items too, so a scene is valid or not regardless of
            // visibility. Another compositor's bind group would reach a wgpu panic.
            if !item.image.owner().is(&self.owner) {
                return Err(RenderError::Invalid {
                    what: "image",
                    detail: format!("item {index} was made by another compositor"),
                });
            }
            if !item.opacity.is_finite()
                || !(0.0..=jstream_protocol::MAX_OPACITY).contains(&item.opacity)
            {
                return Err(RenderError::Invalid {
                    what: "opacity",
                    detail: format!("{} is not a finite value in 0..=4", item.opacity),
                });
            }
            self.blends.steps(item.blend)?;
            let (width, height) = item.image.extent();
            if let Some(camera) = item.camera
                && view.as_ref().is_none_or(|(seen, _)| *seen != camera)
            {
                view = Some((camera, view_of(camera, scene)?));
            }
            let seen = item.camera.and(view.as_ref()).map(|(_, view)| view);
            let mut shape = place::shape_seen(width, height, item.placement, item.crop, seen)?;
            // A model's layer that holds a part of the canvas is placed over that part.
            if let (Placement::Layer(_), Some(window), Some(shape)) =
                (item.placement, item.image.window(), shape.as_mut())
            {
                shape.shift([window.x as f32, window.y as f32]);
            }
            if !item.visible || item.opacity == 0.0 {
                continue;
            }
            let Some(shape) = shape.as_mut() else {
                continue;
            };
            let rect = if blend::reads_backdrop(item.blend) {
                match covered(shape, scene.canvas.width(), scene.canvas.height()) {
                    Some(rect) => Some(rect),
                    // Wholly off the target: nothing to draw.
                    None => continue,
                }
            } else {
                None
            };
            let too_many = || RenderError::TooManyItems {
                count: scene.items.len(),
            };
            let first_vertex = u32::try_from(self.vertices.len() as u64 / VERTEX_STRIDE)
                .ok()
                .filter(|first| first.checked_add(MAX_VERTICES_PER_ITEM).is_some())
                .ok_or_else(too_many)?;
            // A 3D item, and a 2D one drawn small, samples a chain of its crop,
            // so its texture coordinates are mapped from the source's into the chain's.
            let texels = (item.image.width(), item.image.height());
            let (least, most) = if shape.is_3d() {
                (0.0, f32::INFINITY)
            } else {
                shape.minification(texels)
            };
            // How much of its frame's resolution the image needed, for an upload drawn
            // at the size it is shown (`ResourceCache::upload_drawn`). A layer
            // seen in 3D needs what its polygon shows of it where it is largest, so a
            // nested scene on a small card is drawn small too; an upload
            // seen in 3D still needs all of its frame.
            item.image
                .record_draw(match (shape.is_3d(), item.image.target()) {
                    (false, _) => least,
                    (true, Some(_)) => shape.projected_minification(texels),
                    (true, None) => 0.0,
                });
            // A layer that is transparent outside what its scene drew is drawn only over
            // that: the rest adds nothing in the modes that leave what is below
            // a transparent texel as it was. Not with a chain, whose levels spread the
            // drawn texels past the margin, nor in a mode that reads the backdrop.
            // Asked before the trim, which only leaves out texels that are transparent
            // in the image.
            let covers = covers_whole(shape, canvas_w, canvas_h);
            if most <= MINIFIED
                && matches!(
                    item.blend,
                    BlendMode::Normal | BlendMode::Additive | BlendMode::Screen
                )
                && let Some(content) = item.image.content()
            {
                let (w, h) = (texels.0 as f32, texels.1 as f32);
                let keep = [
                    content.x as f32 / w,
                    content.y as f32 / h,
                    (content.x + content.width) as f32 / w,
                    (content.y + content.height) as f32 / h,
                ];
                if !shape.trim_to(keep) {
                    continue;
                }
            }
            // A 2D item minified `2^k` times or more along both axes never samples
            // the levels finer than `k`.
            let skip = if least >= 2.0 {
                // `as` saturates, so even an infinite ratio (a degenerate quad) is in range.
                (least.log2().floor() as u32).min(MAX_SKIP)
            } else {
                0
            };
            let mips = (most > MINIFIED).then(|| {
                let image = item.image;
                // The crop counts in the extent; the chain is built from texels.
                let region = shape.crop.map_or_else(
                    || Region::whole(texels.0, texels.1),
                    |crop| crop.in_texels(image.extent(), texels),
                );
                let chain = self.chain_of(image, (region, skip), self.mip_format);
                let (w, h) = (image.width() as f32, image.height() as f32);
                shape.remap_uv([
                    region.x as f32 / w,
                    region.y as f32 / h,
                    region.width as f32 / w,
                    region.height as f32 / h,
                ]);
                chain
            });
            // A chain holds premultiplied linear whatever the source held.
            let alpha = if mips.is_some() {
                Alpha::Premultiplied
            } else {
                item.image.alpha()
            };
            let reach = covered(shape, scene.canvas.width(), scene.canvas.height());
            if let Some(reach) = reach {
                self.drawn = Some(self.drawn.map_or(reach, |drawn| drawn.union(reach)));
            }
            let whole = mips.is_none()
                && alpha == Alpha::Premultiplied
                && item.opacity == 1.0
                && item.blend == BlendMode::Normal
                && item.depth.is_none()
                && item.image.sync().is_none()
                && texels == (scene.canvas.width(), scene.canvas.height())
                && covers;
            let vertex_count = push_shape(
                &mut self.vertices,
                shape,
                canvas_w,
                canvas_h,
                item.opacity,
                alpha,
            );
            self.draws.push(Draw {
                index,
                first_vertex,
                vertex_count,
                mips,
                blend: item.blend,
                rect,
                whole,
                reach,
            });
        }
        // Opaque models first, so the cards of their run are tested against every
        // occluder's depth, whichever centre sorts nearer.
        self.pull_occluders_forward(scene);
        let limit = self.gpu.max_texture_dimension_2d;
        let width = scene.canvas.width();
        let height = scene.canvas.height();
        if width > limit || height > limit {
            return Err(RenderError::TooLarge {
                what: "canvas",
                width,
                height,
                limit,
            });
        }
        Ok(())
    }

    /// Draws occluding models before the other items of their depth run.
    /// Far-to-near order is kept within each group, so two solids still meet nearest-wins
    /// and a card keeps its place among the items that do not occlude.
    fn pull_occluders_forward(&mut self, scene: &Scene<'_>) {
        let occluder = |draw: &Draw| {
            let item = &scene.items[draw.index];
            item.depth.is_some()
                && item.camera.is_some()
                && item.occludes
                && item.blend == BlendMode::Normal
                && item.opacity >= 1.0
        };
        let mut start = 0;
        while start < self.draws.len() {
            let item = &scene.items[self.draws[start].index];
            let run = (item.camera, item.depth_run);
            let mut end = start + 1;
            while end < self.draws.len() {
                let other = &scene.items[self.draws[end].index];
                if (other.camera, other.depth_run) != run {
                    break;
                }
                end += 1;
            }
            if self.draws[start..end].iter().any(occluder) {
                let mut ranked = self.draws[start..end].to_vec();
                // Stable, so equal keys keep the far-to-near order already in the run.
                ranked.sort_by_key(|draw| usize::from(!occluder(draw)));
                self.draws[start..end].clone_from_slice(&ranked);
            }
            start = end;
        }
    }

    fn stage_sources(&mut self, scene: &Scene<'_>) -> Result<(), RenderError> {
        self.staged.clear();
        for draw in &self.draws {
            let image = scene.items[draw.index].image;
            let Some(sync) = image.sync() else {
                continue;
            };
            if self.staged.iter().any(|(held, _)| Arc::ptr_eq(held, sync)) {
                continue;
            }
            sync.stage(self.queue()).map_err(RenderError::Sync)?;
            self.staged
                .push((Arc::clone(sync), image.texture().clone()));
        }
        Ok(())
    }

    /// Ends the submit by moving every staged texture to `PRESENT`, which on D3D12 is
    /// the `COMMON` state the platform's other APIs read a shared texture in
    /// ([`FrameSync::stage`]). Nothing to do for a scene without frame holds.
    fn record_release(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.staged.is_empty() {
            return;
        }
        encoder.transition_resources(
            std::iter::empty(),
            self.staged
                .iter()
                .map(|(_, texture)| wgpu::TextureTransition {
                    texture,
                    selector: None,
                    state: wgpu::TextureUses::PRESENT,
                }),
        );
    }

    fn ensure_vertex_buffer(&mut self) -> Result<(), RenderError> {
        let needed = (self.vertices.len() as u64).max(4);
        if self.vertex_buffer.size() >= needed {
            return Ok(());
        }
        let size = needed
            .next_power_of_two()
            .max(VERTEX_STRIDE * u64::from(MAX_VERTICES_PER_ITEM));
        if size > self.gpu.max_buffer_size {
            return Err(RenderError::TooManyItems {
                count: self.draws.len(),
            });
        }
        self.vertex_buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-vertices"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(())
    }

    /// Readies the targets of `width` by `height`: the ones last rendered into, ones
    /// kept aside from an earlier render at that size, or new ones. The ones another
    /// size was rendered into are kept aside for it, a few and not for long, so
    /// renders that alternate between sizes reuse theirs.
    fn ensure_targets(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        self.renders += 1;
        let renders = self.renders;
        self.spare.retain(|set| renders - set.used <= SPARE_RENDERS);
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.width == width && t.height == height)
        {
            return Ok(());
        }
        // Taken out before the last set is set aside, so that never pushes it out.
        let kept = self
            .spare
            .iter()
            .position(|set| set.width == width && set.height == height)
            .map(|kept| self.spare.remove(kept));
        if let Some(mut last) = self.targets.take() {
            // Rendered into by the render before this one.
            last.used = renders - 1;
            if self.spare.len() == SPARE_TARGETS {
                // Oldest first: sets are pushed as they are set aside.
                self.spare.remove(0);
            }
            self.spare.push(last);
        }
        if kept.is_some() {
            self.targets = kept;
            return Ok(());
        }
        #[cfg(test)]
        {
            self.targets_made += 1;
        }
        let working = texture(
            &self.gpu.device,
            "jstream-render-working",
            width,
            height,
            wgpu::TextureFormat::Rgba16Float,
            // `COPY_SRC` for the backdrop.
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let working_view = working.create_view(&wgpu::TextureViewDescriptor::default());
        let output = texture(
            &self.gpu.device,
            "jstream-render-output",
            width,
            height,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
        let resolve_bind = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("jstream-render-resolve"),
                layout: &self.resolve_input,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&working_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.resolve_sampler),
                    },
                ],
            });
        self.targets = Some(Targets {
            width,
            height,
            used: renders,
            working,
            working_view,
            output,
            output_view,
            resolve_bind,
        });
        Ok(())
    }

    /// Validates `scene`, builds its vertices and writes the vertex buffer. The caller
    /// stages the frame holds after this and every other step that can fail, so an
    /// error never leaves a hold staged without the submit it arms.
    fn load(&mut self, scene: &Scene<'_>) -> Result<(), RenderError> {
        self.ready(scene)?;
        self.load_ready(scene)
    }

    /// The second half of [`Self::load`]: what the readied scene needs on the GPU.
    fn load_ready(&mut self, scene: &Scene<'_>) -> Result<(), RenderError> {
        self.load_targets(scene, true)
    }

    /// The first half of [`Self::load`]: validates `scene` and builds its vertices and
    /// draws, writing nothing to the GPU.
    fn ready(&mut self, scene: &Scene<'_>) -> Result<(), RenderError> {
        color::validate(scene.background)?;
        self.prepare(scene)
    }

    /// Whether `target` still holds exactly what drawing `scene`, readied
    /// ([`Self::ready`]), would leave in it: its last
    /// [`Self::render_into`] drew the same vertices, of the same images in the same
    /// modes over the same background in the same space, nothing has written to it
    /// since, and none of those images has changed. A scene with a model's depth is
    /// always drawn: its pass also writes the depth target.
    fn holds(&self, scene: &Scene<'_>, target: &Image) -> bool {
        let drawn = target.drawn_as();
        let Some(drawn) = drawn.as_ref() else {
            return false;
        };
        drawn.at == target.generation()
            && drawn.blending == self.blending
            && drawn.background == background_bits(scene.background)
            && drawn.vertices == self.vertices
            && drawn.draws.len() == self.draws.len()
            && drawn.draws.iter().zip(&self.draws).all(|(was, draw)| {
                let item = &scene.items[draw.index];
                item.depth.is_none() && *was == DrawnDraw::of(draw, item)
            })
    }

    /// Records on `target` what was just drawn into it and marked, for [`Self::holds`].
    /// The lists it kept before are refilled, so a steady frame allocates nothing.
    fn note_drawn(&self, scene: &Scene<'_>, target: &Image) {
        let mut kept = target.drawn_as();
        let mut drawn = kept.take().unwrap_or_default();
        drawn.at = target.generation();
        drawn.blending = self.blending;
        drawn.background = background_bits(scene.background);
        drawn.vertices.clear();
        drawn.vertices.extend_from_slice(&self.vertices);
        drawn.draws.clear();
        drawn.draws.extend(
            self.draws
                .iter()
                .map(|draw| DrawnDraw::of(draw, &scene.items[draw.index])),
        );
        *kept = Some(drawn);
    }

    /// Fills `patches` with the boxes of `target` that drawing `scene`, readied, would
    /// change, or leaves it empty when the whole layer is to be
    /// drawn. They are the boxes, before and now, of each draw that is not what the
    /// layer's last [`Self::render_into`] drew in its place: other vertices, another
    /// image or mode, or an image whose texels changed. Boxes that meet are joined, so
    /// no texel is in two.
    ///
    /// The whole layer is drawn instead when the layer does not hold that last draw any
    /// more, the background is not transparent or the space changed, a draw was added
    /// or removed, a draw reads its backdrop or the scene has a model's depth, there are
    /// more than [`MAX_PATCHES`] boxes, or they cover more than half the layer.
    fn changed(&self, scene: &Scene<'_>, target: &Image, patches: &mut Vec<Rect>) {
        patches.clear();
        let drawn = target.drawn_as();
        let Some(drawn) = drawn.as_ref() else {
            return;
        };
        let background = background_bits(scene.background);
        if drawn.at != target.generation()
            || drawn.blending != self.blending
            || drawn.background != background
            || scene.background.a != 0.0
            || drawn.draws.len() != self.draws.len()
        {
            return;
        }
        for (was, draw) in drawn.draws.iter().zip(&self.draws) {
            let item = &scene.items[draw.index];
            let now = DrawnDraw::of(draw, item);
            if item.depth.is_some() || was.rect.is_some() || now.rect.is_some() {
                patches.clear();
                return;
            }
            if was.shows(&now) && was.bytes(&drawn.vertices) == now.bytes(&self.vertices) {
                continue;
            }
            for reach in [was.reach, now.reach].into_iter().flatten() {
                join(patches, reach);
            }
            if patches.len() > MAX_PATCHES {
                patches.clear();
                return;
            }
        }
        let texels: u64 = patches
            .iter()
            .map(|at| u64::from(at.width) * u64::from(at.height))
            .sum();
        let whole = u64::from(target.width()) * u64::from(target.height());
        if texels * 2 > whole {
            patches.clear();
        }
    }

    /// The composite of `scene` over [`Self::patches`] alone, into a `target` that holds
    /// the scene's last draw everywhere else: each box is made transparent, the draws
    /// that reach it are drawn clipped to it, and in the encoded space it is decoded.
    /// The boxes share no texel, so none is blended or decoded twice.
    fn record_patches(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        (view, texture): (&wgpu::TextureView, &wgpu::Texture),
        scene: &Scene<'_>,
    ) {
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-composite-patches"),
                color_attachments: &[Some(color_attachment(view, wgpu::LoadOp::Load))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let size = (scene.canvas.width(), scene.canvas.height());
            for patch in &self.patches {
                let region = Region {
                    x: patch.x,
                    y: patch.y,
                    width: patch.width,
                    height: patch.height,
                };
                self.wipe.record(&mut pass, region, size, false);
                pass.set_scissor_rect(patch.x, patch.y, patch.width, patch.height);
                pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
                let encoded = self.blending == Blending::Srgb;
                let blends = if encoded {
                    &self.encoded_blends
                } else {
                    &self.blends
                };
                for draw in &self.draws {
                    if !draw.reach.is_some_and(|reach| reach.meets(*patch)) {
                        continue;
                    }
                    // `changed` let no draw through that reads its backdrop.
                    let Ok(Steps::Fixed(pipelines)) = blends.steps(draw.blend) else {
                        continue;
                    };
                    let bind_group = match &draw.mips {
                        Some(mips) => &mips.bind_group,
                        None => scene.items[draw.index].image.bind_group(),
                    };
                    for pipeline in pipelines {
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, bind_group, &[]);
                        pass.draw(
                            draw.first_vertex..draw.first_vertex + draw.vertex_count,
                            0..1,
                        );
                    }
                }
            }
        }
        if self.blending == Blending::Srgb {
            for patch in &self.patches {
                self.record_decode(encoder, (view, texture), *patch);
            }
        }
    }

    /// [`Self::load_ready`]; with `composite` false, for a pass that composites
    /// nothing ([`Self::render_view_depth`]), only the vertices: no backdrop and no
    /// scene depth.
    fn load_targets(&mut self, scene: &Scene<'_>, composite: bool) -> Result<(), RenderError> {
        self.ensure_vertex_buffer()?;
        if composite
            && (self.blending == Blending::Srgb
                || self.draws.iter().any(|draw| draw.rect.is_some()))
        {
            self.ensure_backdrop(scene.canvas.width(), scene.canvas.height());
        }
        // A model's depth gives the pass a depth target.
        self.depth_on = composite
            && (self.resume
                || self
                    .draws
                    .iter()
                    .any(|draw| scene.items[draw.index].depth.is_some()));
        if self.depth_on {
            self.ensure_scene_depth(scene.canvas.width(), scene.canvas.height());
        }
        if !self.vertices.is_empty() {
            self.gpu
                .queue
                .write_buffer(&self.vertex_buffer, 0, &self.vertices);
        }
        Ok(())
    }

    /// `image`'s mip chain of `region` starting `skip` levels down, held as `format`,
    /// made the first time it is placed in 3D or drawn small with it.
    fn chain_of(&self, image: &Image, at: (Region, u32), format: MipFormat) -> Arc<Mips> {
        image.chain(at, format, || {
            Mips::new(
                &self.gpu.device,
                &self.gpu.queue,
                &self.image_layout,
                &self.mip_pipelines,
                at,
                format,
            )
        })
    }

    /// Rebuilds each mip chain a 3D item draws whose image changed since its last
    /// build (an upload rewritten, a layer drawn into, an import handed a new frame),
    /// once however many items and calls draw it.
    fn record_mips(&self, encoder: &mut wgpu::CommandEncoder, scene: &Scene<'_>) {
        for draw in &self.draws {
            let Some(mips) = &draw.mips else { continue };
            let image = scene.items[draw.index].image;
            if mips.claim(image) {
                mips.record(&self.gpu.device, encoder, &self.mip_pipelines, image);
            }
        }
    }

    /// Makes what a 3D scene draws with and a 2D one never needs, which is otherwise made
    /// at the first draw that needs it: the sky's pipeline, its bake's, and the scene
    /// passes' depth pipelines, the pipelines that blur a reflected panorama and resample
    /// a probe's faces, and a model layer's pipelines at the samples
    /// [`Self::set_model_antialiasing`] set and at one. The models' others are made with the compositor. Each is found if a
    /// compositor on the device made it already (`pipelines.rs`), so a caller on a
    /// thread of its own makes them for every compositor on its device ahead of the
    /// first 3D frame, which would otherwise wait for their shaders to compile.
    pub fn warm_3d(&mut self) {
        self.sky
            .get_or_insert_with(|| crate::sky::SkyRuntime::new(&self.gpu))
            .warm(&self.gpu, self.mip_format == MipFormat::Compact);
        self.ensure_depth_pipelines();
        self.panorama_blur
            .get_or_init(|| BlurPipeline::new(&self.gpu));
        self.probe
            .get_or_insert_with(|| crate::probe::ProbeRuntime::new(&self.gpu));
        self.models.warm(&self.gpu);
    }

    /// Makes the depth pipelines once, and a depth target of `width` by `height`.
    fn ensure_scene_depth(&mut self, width: u32, height: u32) {
        self.ensure_depth_pipelines();
        let now = self.ticks;
        if let Some(depth) = &mut self.scene_depth
            && depth.size == (width, height)
        {
            depth.used = now;
            return;
        }
        std::mem::swap(&mut self.scene_depth, &mut self.spare_scene_depth);
        if let Some(depth) = &mut self.scene_depth
            && depth.size == (width, height)
        {
            depth.used = now;
            return;
        }
        self.make_scene_depth(width, height);
    }

    fn ensure_depth_pipelines(&mut self) {
        if self.depth_pipelines.is_none() {
            let device = &self.gpu.device;
            let layouts = |encoded| Layouts {
                image: &self.image_layout,
                backdrop: &self.resolve_layout,
                shader: &self.composite_shader,
                encoded,
                built: &self.gpu.built,
            };
            let set = |compare| {
                [false, true]
                    .map(|encoded| BlendPipelines::new(device, &layouts(encoded), Some(compare)))
            };
            self.depth_pipelines = Some(DepthPipelines {
                tested: set(wgpu::CompareFunction::GreaterEqual),
                untested: set(wgpu::CompareFunction::Always),
                writer: blend::depth_writer(device, &layouts(false)),
            });
        }
    }

    fn make_scene_depth(&mut self, width: u32, height: u32) {
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-scene-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: blend::SCENE_DEPTH_FORMAT,
            // A faded model of a shared pass draws over a copy of it.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.scene_depth = Some(SceneDepth {
            size: (width, height),
            used: self.ticks,
            view,
        });
    }

    /// Grows the backdrop to hold `width` by `height` texels at least.
    fn ensure_backdrop(&mut self, width: u32, height: u32) {
        let (have_w, have_h, asked) = match &mut self.backdrop {
            Some(backdrop) => {
                backdrop.asked = (backdrop.asked.0.max(width), backdrop.asked.1.max(height));
                let (w, h) = (backdrop.texture.width(), backdrop.texture.height());
                (w, h, backdrop.asked)
            }
            None => (0, 0, (width, height)),
        };
        if have_w >= width && have_h >= height {
            return;
        }
        let texture = texture(
            &self.gpu.device,
            "jstream-render-backdrop",
            have_w.max(width),
            have_h.max(height),
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("jstream-render-backdrop"),
                layout: &self.resolve_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
        self.backdrop = Some(Backdrop {
            asked,
            texture,
            bind,
        });
    }

    /// The composite pass: clear `target` (`Rgba16Float`) to the background and draw
    /// the items, premultiplied linear. In the encoded space the target is decoded
    /// back to linear light after the last item when `decode` says so; without, it is
    /// left holding premultiplied sRGB-encoded colour for a reader that expects that
    /// ([`Self::record_resolve`]). An item whose mode reads the backdrop ends the
    /// pass: the texels it covers are copied into the backdrop, and a new pass draws it
    /// and the items after it.
    fn record_composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        (view, texture): (&wgpu::TextureView, &wgpu::Texture),
        scene: &Scene<'_>,
        prior: Option<Region>,
        decode: bool,
    ) {
        let encoded = self.blending == Blending::Srgb;
        let clear = if encoded {
            premultiplied_srgb(scene.background)
        } else {
            premultiplied_linear(scene.background)
        };
        let clear = wgpu::Color {
            r: f64::from(clear[0]),
            g: f64::from(clear[1]),
            b: f64::from(clear[2]),
            a: f64::from(clear[3]),
        };
        // A target known transparent outside `prior` is loaded and made transparent over
        // that alone; any other is cleared whole.
        // A pass with a depth target clears it, and its colour too: the wipe's pipeline
        // has no depth state.
        let start = if self.resume {
            Start::Load
        } else {
            match prior {
                Some(region) if !self.depth_on => Start::Wipe(region),
                _ => Start::Clear(clear),
            }
        };
        let reads = |draw: &Draw| draw.rect.is_some();
        let count = self.draws.len();
        let mut cleared = false;
        let mut first = 0;
        loop {
            if let Some(rect) = self.draws.get(first).and_then(|draw| draw.rect) {
                if !cleared {
                    self.record_draws(encoder, view, Some(start), &[], scene);
                    cleared = true;
                }
                self.record_backdrop_copy(encoder, texture, rect);
            }
            let end = (first + 1..count)
                .find(|&index| reads(&self.draws[index]))
                .unwrap_or(count.max(first));
            let load = (!cleared).then_some(start);
            self.record_draws(encoder, view, load, &self.draws[first..end], scene);
            cleared = true;
            if end >= count {
                break;
            }
            first = end;
        }
        if encoded && decode {
            // Over a transparent background only what the items reached holds encoded
            // colour: every other texel is zero, which decodes to itself. So the decode
            // covers that box alone, and a pass that drew nothing has none.
            let transparent = clear.r == 0.0 && clear.g == 0.0 && clear.b == 0.0 && clear.a == 0.0;
            let reached = self.decoded(transparent, (texture.width(), texture.height()));
            if let Some(rect) = reached {
                self.record_decode(encoder, (view, texture), rect);
            }
        }
    }

    /// The texels of a `size` target the decode pass covers after the prepared draws:
    /// all of it over a background, and over a `transparent` one only what the draws
    /// could reach, `None` when that is nothing.
    fn decoded(&self, transparent: bool, (width, height): (u32, u32)) -> Option<Rect> {
        let reached = if transparent {
            self.drawn
        } else {
            Some(Rect {
                x: 0,
                y: 0,
                width,
                height,
            })
        };
        reached.filter(|rect| rect.width > 0 && rect.height > 0)
    }

    /// The decode pass of browser-style blending: `rect` of the target is
    /// copied into the backdrop, and drawn back as premultiplied linear light.
    fn record_decode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        (view, texture): (&wgpu::TextureView, &wgpu::Texture),
        rect: Rect,
    ) {
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        self.record_backdrop_copy(encoder, texture, rect);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-decode"),
            color_attachments: &[Some(color_attachment(view, wgpu::LoadOp::Load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(rect.x, rect.y, rect.width, rect.height);
        pass.set_pipeline(&self.decode);
        pass.set_bind_group(0, &backdrop.bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// One render pass over `target` drawing `draws`, after making it ready as `start`
    /// says when that is set.
    fn record_draws(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: Option<Start>,
        draws: &[Draw],
        scene: &Scene<'_>,
    ) {
        let load = match start {
            Some(Start::Clear(clear)) => wgpu::LoadOp::Clear(clear),
            Some(Start::Wipe(_) | Start::Load) | None => wgpu::LoadOp::Load,
        };
        // The scene's depth target: cleared to far by the pass that starts the target.
        let depth = self
            .scene_depth
            .as_ref()
            .filter(|_| self.depth_on)
            .map(|depth| wgpu::RenderPassDepthStencilAttachment {
                view: &depth.view,
                depth_ops: Some(wgpu::Operations {
                    load: if matches!(start, Some(Start::Clear(_))) {
                        wgpu::LoadOp::Clear(0.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-composite"),
            color_attachments: &[Some(color_attachment(target, load))],
            depth_stencil_attachment: depth,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(Start::Wipe(region)) = start {
            let size = (scene.canvas.width(), scene.canvas.height());
            self.wipe.record(&mut pass, region, size, false);
        }
        if draws.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        for draw in draws {
            let image = scene.items[draw.index].image;
            let bind_group = match &draw.mips {
                Some(mips) => &mips.bind_group,
                None => image.bind_group(),
            };
            let vertices = draw.first_vertex..draw.first_vertex + draw.vertex_count;
            // `prepare` checked every item's mode.
            let encoded = self.blending == Blending::Srgb;
            let item = &scene.items[draw.index];
            let model_depth = item.depth;
            // A model's own layer holds only what is in front of its scene's other
            // models, drawn behind their depth, so it is placed untested. It
            // then writes its depth where it hides what comes after it: always without
            // a camera, and through one where it is solid, `normal`
            // and at least half opaque, so a card drawn after it is hidden behind it. An
            // item on the screen itself is untested; a card is tested against what the
            // models wrote and does not write.
            let writes = model_depth.is_some()
                && (item.camera.is_none()
                    || (item.occludes && item.blend == BlendMode::Normal && item.opacity >= 0.5));
            let untested = model_depth.is_some() || item.camera.is_none();
            let depths = self.depth_pipelines.as_ref().filter(|_| self.depth_on);
            let blends = match depths {
                Some(depths) if untested => &depths.untested[usize::from(encoded)],
                Some(depths) => &depths.tested[usize::from(encoded)],
                None if encoded => &self.encoded_blends,
                None => &self.blends,
            };
            let Ok(steps) = blends.steps(draw.blend) else {
                continue;
            };
            match steps {
                Steps::Fixed(pipelines) => {
                    for pipeline in pipelines {
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, bind_group, &[]);
                        pass.draw(vertices.clone(), 0..1);
                    }
                }
                Steps::Backdrop(pipeline) => {
                    let Some(backdrop) = &self.backdrop else {
                        continue;
                    };
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.set_bind_group(1, &backdrop.bind, &[]);
                    pass.draw(vertices.clone(), 0..1);
                }
            }
            if writes && let (Some(depths), Some(model_depth)) = (depths, model_depth) {
                pass.set_pipeline(&depths.writer);
                pass.set_bind_group(0, model_depth.bind_group(), &[]);
                pass.draw(vertices, 0..1);
            }
        }
    }

    /// Copies `rect` of `target` into the same texels of the backdrop.
    fn record_backdrop_copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        rect: Rect,
    ) {
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        let origin = wgpu::Origin3d {
            x: rect.x,
            y: rect.y,
            z: 0,
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &backdrop.texture,
                mip_level: 0,
                origin,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: rect.width,
                height: rect.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// The resolve pass: the FP16 working target to the straight sRGB output. In the
    /// encoded space the target holds premultiplied sRGB-encoded colour, left so by
    /// the composite, and the pass decodes it as it resolves (`fs_encoded`): no
    /// backdrop copy and no decode pass of its own.
    ///
    /// Its triangle writes every texel, so what the output held before is never seen. A
    /// GPU starts it cleared, which costs it little and spares a tiled GPU reading the
    /// old texels in. A software rasterizer would write every texel twice for that
    /// clear, so it starts loaded instead.
    fn record_resolve(&self, encoder: &mut wgpu::CommandEncoder, targets: &Targets) {
        let load = if self.gpu.software {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-resolve"),
            color_attachments: &[Some(color_attachment(&targets.output_view, load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(if self.blending == Blending::Srgb {
            &self.resolve_encoded
        } else {
            &self.resolve
        });
        pass.set_bind_group(0, &targets.resolve_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The composite of `scene`, which is `layer` alone over the whole canvas
    /// ([`Draw::whole`]), and its resolve in one pass straight from `layer` into the
    /// sRGB output: `fs_layer` lays it over the background in the scene's blending
    /// space as the composite pass, its decode and the resolve would, without the
    /// working target, the backdrop copy or their passes.
    fn record_layer_resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        scene: &Scene<'_>,
        layer: &Image,
    ) {
        let encoded = self.blending == Blending::Srgb;
        let background = if encoded {
            premultiplied_srgb(scene.background)
        } else {
            premultiplied_linear(scene.background)
        };
        let flag = if encoded { 1.0f32 } else { 0.0 };
        let mut over = [0u8; OVER_BYTES as usize];
        for (bytes, value) in over
            .chunks_exact_mut(4)
            .zip(background.into_iter().chain([flag, 0.0, 0.0, 0.0]))
        {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
        // Ordered before the submit that reads it, as the vertex buffer's write is.
        self.gpu.queue.write_buffer(&self.over, 0, &over);
        let load = if self.gpu.software {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-resolve-layer"),
            color_attachments: &[Some(color_attachment(&targets.output_view, load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.resolve_layer);
        pass.set_bind_group(0, layer.bind_group(), &[]);
        pass.set_bind_group(1, &self.over_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Records the copy of `output`, this compositor's, into `buffer`, a
    /// [`Self::readback_buffer`] of its size, rows padded as the readback's are.
    pub(crate) fn record_copy_out(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &Output,
        buffer: &wgpu::Buffer,
    ) {
        let (width, height) = (output.width(), output.height());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: output.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row_bytes(width)),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    pub(crate) fn readback_buffer(
        &self,
        width: u32,
        height: u32,
    ) -> Result<wgpu::Buffer, RenderError> {
        let stride = u64::from(padded_row_bytes(width));
        self.map_read_buffer(stride.checked_mul(u64::from(height)), width, height)
    }

    /// A map-read buffer of `size` bytes for a `width` x `height` readback, `None`
    /// being a size past `u64`.
    pub(crate) fn map_read_buffer(
        &self,
        size: Option<u64>,
        width: u32,
        height: u32,
    ) -> Result<wgpu::Buffer, RenderError> {
        let size = size
            .filter(|size| *size <= self.gpu.max_buffer_size)
            .ok_or_else(|| RenderError::Readback {
                detail: format!("the {width}x{height} readback does not fit in a buffer"),
            })?;
        Ok(self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        }))
    }
}

#[cfg(test)]
impl Compositor {
    /// Lowers the buffer limit, as a smaller adapter's would be.
    pub(crate) fn cap_buffer_size(&mut self, bytes: u64) {
        self.gpu.max_buffer_size = bytes;
    }

    /// Lowers the storage-binding limit, as a smaller adapter's would be.
    pub(crate) fn cap_storage_binding(&mut self, bytes: u64) {
        self.gpu.max_storage_binding = bytes;
    }
}

impl std::fmt::Debug for Compositor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Compositor")
            .field("adapter", &self.adapter_description())
            .finish_non_exhaustive()
    }
}

/// The shared pass's steps for `order`, transparent primitives and faded items far to
/// near (`usize::MAX` in `prims` marks a faded item, drawn with `faded_prims` of its
/// model), in runs of one model's primitives.
fn transparent_steps<'a>(
    order: &[(f64, usize, usize)],
    prims: &'a [usize],
    faded_prims: &'a [Vec<usize>],
) -> Vec<crate::model::SharedStep<'a>> {
    let mut steps = Vec::new();
    let mut run_at = 0;
    while run_at < order.len() {
        let model_index = order[run_at].1;
        if prims[run_at] == usize::MAX {
            steps.push(crate::model::SharedStep::Faded(
                model_index,
                &faded_prims[model_index],
            ));
            run_at += 1;
            continue;
        }
        let mut run_end = run_at + 1;
        while run_end < order.len()
            && order[run_end].1 == model_index
            && prims[run_end] != usize::MAX
        {
            run_end += 1;
        }
        steps.push(crate::model::SharedStep::Transparent(
            model_index,
            &prims[run_at..run_end],
        ));
        run_at = run_end;
    }
    steps
}

/// Each card of a run with its distance in front of the camera, and where the items after
/// the run start ([`card_order`]).
type CardOrder = (Vec<(f64, usize)>, usize);

/// The cards of `scene`'s first run of items seen through a camera that sorts, keyed by
/// how far in front of it each is, and where the items after that
/// run start. A model's own layer that hides what is behind it
/// keys farthest, so it is drawn first, as its run draws it. `None` when the first item
/// isn't seen through a camera that sorts.
fn card_order(scene: &Scene<'_>) -> Result<Option<CardOrder>, RenderError> {
    let Some(first) = scene.items.first() else {
        return Ok(None);
    };
    let Some(camera) = first.camera.filter(|camera| camera.depth_sort) else {
        return Ok(None);
    };
    let run = first.depth_run;
    let end = scene
        .items
        .iter()
        .position(|item| item.camera != Some(camera) || item.depth_run != run)
        .unwrap_or(scene.items.len());
    let view = view_of(camera, scene)?;
    let keys = scene.items[..end]
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let occludes = item.depth.is_some()
                && item.occludes
                && item.blend == BlendMode::Normal
                && item.opacity >= 1.0;
            let key = if occludes {
                f64::INFINITY
            } else {
                place::depth(&view, item.placement)
            };
            (key, index)
        })
        .collect();
    Ok(Some((keys, end)))
}

/// `camera` seen on `scene`'s canvas, or [`RenderError::Invalid`] for a camera the
/// collection would refuse.
fn view_of(
    camera: jstream_protocol::SceneCamera,
    scene: &Scene<'_>,
) -> Result<jstream_protocol::CameraView, RenderError> {
    camera
        .view(jstream_protocol::Canvas {
            width: scene.canvas.width(),
            height: scene.canvas.height(),
        })
        .map_err(|error| RenderError::Invalid {
            what: "camera",
            detail: error.to_string(),
        })
}

/// The texels of a `width` by `height` target that `shape` can touch, a texel of margin
/// around its drawn polygon, or `None` when it is wholly off the target.
fn covered(shape: &Shape, width: u32, height: u32) -> Option<Rect> {
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for vertex in shape.vertices() {
        for axis in 0..2 {
            min[axis] = min[axis].min(vertex.canvas[axis]);
            max[axis] = max[axis].max(vertex.canvas[axis]);
        }
    }
    let clamp = |value: f32, limit: u32| -> u32 {
        // Not finite only for a degenerate polygon, which then covers nothing.
        if value.is_nan() {
            0
        } else {
            value.clamp(0.0, limit as f32) as u32
        }
    };
    let x0 = clamp((min[0] - 1.0).floor(), width);
    let y0 = clamp((min[1] - 1.0).floor(), height);
    let x1 = clamp((max[0] + 1.0).ceil(), width);
    let y1 = clamp((max[1] + 1.0).ceil(), height);
    (x1 > x0 && y1 > y0).then(|| Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

/// Where a filter that reaches `reach` input pixels past what it reads can draw, in its
/// output of `size`: `input`'s content moved in by the `padding` and grown by the reach
/// and a pixel, clipped. `None` when the input's content isn't known, the kind
/// gives no reach, or it doesn't keep its padded input's size. An input with nothing in it
/// gives an empty bound.
fn bound_of(
    input: &Image,
    padding: u32,
    size: (u32, u32),
    reach: Option<f32>,
) -> Option<filter::Bound> {
    let content = input.content()?;
    let reach = reach.filter(|reach| reach.is_finite() && *reach >= 0.0)?;
    let grow = |side: u32| side.saturating_add(padding.saturating_mul(2));
    if size != (grow(input.width()), grow(input.height())) {
        return None;
    }
    if content.width == 0 || content.height == 0 {
        return Some(filter::Bound {
            rect: [0; 4],
            frame: size,
        });
    }
    let reach = (reach.ceil() as u32).saturating_add(1);
    let low = |start: u32| start.saturating_add(padding).saturating_sub(reach);
    let high = |end: u32, side: u32| end.saturating_add(padding).saturating_add(reach).min(side);
    Some(filter::Bound {
        rect: [
            low(content.x),
            low(content.y),
            high(content.x + content.width, size.0),
            high(content.y + content.height, size.1),
        ],
        frame: size,
    })
}

/// Whether `shape` is a flat quad that lays its image over the whole canvas texel for
/// texel: the four corners of the canvas, each with its own corner of the image, with
/// no perspective, edge or blur.
fn covers_whole(shape: &Shape, width: f32, height: f32) -> bool {
    let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let vertices = shape.vertices();
    !shape.is_3d()
        && shape.dof == [0.0; 3]
        && vertices.len() == corners.len()
        && vertices.iter().zip(corners).all(|(vertex, [u, v])| {
            vertex.w == 1.0 && vertex.uv == [u, v] && vertex.canvas == [u * width, v * height]
        })
}

/// Appends one item's triangles, a fan from its first vertex, and returns how many
/// vertices that is.
fn push_shape(
    buf: &mut Vec<u8>,
    shape: &Shape,
    canvas_w: f32,
    canvas_h: f32,
    opacity: f32,
    alpha: Alpha,
) -> u32 {
    // The shader's `mode`: how it turns a filtered sample into premultiplied linear.
    let mode = alpha.shader_mode();
    let vertices = shape.vertices();
    let mut count = 0;
    for second in 1..vertices.len().saturating_sub(1) {
        for vertex in [vertices[0], vertices[second], vertices[second + 1]] {
            let [x, y] = vertex.canvas;
            push_f32(buf, x / canvas_w * 2.0 - 1.0);
            push_f32(buf, 1.0 - y / canvas_h * 2.0);
            push_f32(buf, vertex.uv[0]);
            push_f32(buf, vertex.uv[1]);
            push_f32(buf, opacity);
            push_f32(buf, mode);
            push_f32(buf, vertex.w);
            for value in shape.edges.as_flattened() {
                push_f32(buf, *value);
            }
            for value in shape.uv_bounds {
                push_f32(buf, value);
            }
            for value in shape.dof {
                push_f32(buf, value);
            }
            count += 1;
        }
    }
    count
}

fn push_f32(buf: &mut Vec<u8>, value: f32) {
    buf.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn padded_row_bytes(width: u32) -> u32 {
    let row = width.saturating_mul(4);
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    row.div_ceil(align) * align
}

fn map_snapshot(
    gpu: &Gpu,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
) -> Result<Snapshot, RenderError> {
    let (send, recv) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| RenderError::Readback {
            detail: e.to_string(),
        })?;
    recv.recv_timeout(Duration::from_secs(30))
        .map_err(|_| RenderError::Readback {
            detail: "the readback map did not finish within 30s".into(),
        })?
        .map_err(|e| RenderError::Readback {
            detail: e.to_string(),
        })?;
    let stride = padded_row_bytes(width) as usize;
    let snapshot = gpu
        .faults
        .read_mapped(&buffer, |view| {
            Snapshot::from_padded(width, height, view, stride)
        })
        .ok_or_else(|| RenderError::Readback {
            detail: "the readback buffer can't be read: the device was lost".into(),
        });
    buffer.unmap();
    snapshot
}

/// The composite shader's source, which the blend pipelines are made from.
pub(crate) const COMPOSITE_SOURCE: &str = include_str!("composite.wgsl");

fn shader(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

fn image_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("jstream-render-image"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn resolve_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("jstream-render-resolve"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    })
}

/// [`resolve_layout`]'s texture and a non-filtering sampler for it.
fn resolve_input_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("jstream-render-resolve-input"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                count: None,
            },
        ],
    })
}

/// The bytes of `resolve.wgsl`'s `Over`: two `vec4<f32>`.
const OVER_BYTES: u64 = 32;

/// A full-target pass over one unfiltered FP16 texture: the resolve (`fs`, into the
/// sRGB output) or the decode (`fs_decode`, back into an FP16 target).
fn resolve_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    entry: (&str, wgpu::TextureFormat),
) -> wgpu::RenderPipeline {
    resolve_pipeline_of(device, &[layout], shader, entry)
}

/// [`resolve_pipeline`] with each of `layouts` as a bind group, in order.
fn resolve_pipeline_of(
    device: &wgpu::Device,
    layouts: &[&wgpu::BindGroupLayout],
    shader: &wgpu::ShaderModule,
    (entry, format): (&str, wgpu::TextureFormat),
) -> wgpu::RenderPipeline {
    let layouts: Vec<_> = layouts.iter().copied().map(Some).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("jstream-render-resolve"),
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("jstream-render-resolve"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// How a composite readies its target before the first draw.
#[derive(Clone, Copy)]
enum Start {
    /// Cleared whole to the background.
    Clear(wgpu::Color),
    /// Loaded, transparent outside the region, and made transparent over it.
    Wipe(Region),
    /// Colour and depth loaded: a pass continuing one that already drew.
    Load,
}

fn color_attachment(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
    }
}

/// The compositor's state for depth of field on models.
#[derive(Default)]
struct ModelFocusRun {
    /// The passes, as a filter so they draw through the filter runtime. A filter is
    /// `Send` but not `Sync`, and the compositor must be both; only `&mut self` reaches
    /// it, through `Mutex::get_mut`, so it never locks.
    filter: std::sync::Mutex<Option<filter::VideoFilter>>,
    /// The model's colour and its view depth, drawn before the passes blur them.
    layers: Option<(Image, Image)>,
    /// What the passes leave of a scene's shared models, placed over the
    /// scene layer after them.
    shared: Option<Image>,
    /// [`Compositor::ticks`] when a model last drew with depth of field, `None` before
    /// one has: both above are let go [`IDLE_TICKS`] after.
    used: Option<u64>,
}

/// How many labels the `gpu memory by allocation label` line names.
const BY_LABEL_TOP: usize = 16;

/// The device's live allocations summed by their label, the largest `top` first as
/// `label=MiB×count`, and the rest summed as `other`. Labels are what the code gave each
/// texture and buffer, so this says which of them hold memory outside the stage's cache.
pub(crate) fn by_label(allocations: &[wgpu::wgt::AllocationReport], top: usize) -> String {
    let mut sums: std::collections::HashMap<&str, (u64, u32)> = std::collections::HashMap::new();
    for a in allocations {
        let entry = sums.entry(a.name.as_str()).or_default();
        entry.0 += a.size;
        entry.1 += 1;
    }
    let mut sums: Vec<_> = sums.into_iter().collect();
    sums.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    let mut out: Vec<String> = sums
        .iter()
        .take(top)
        .map(|(name, (bytes, count))| format!("{name}={}×{count}", bytes >> 20))
        .collect();
    let rest: u64 = sums.iter().skip(top).map(|(_, (bytes, _))| bytes).sum();
    if rest > 0 {
        out.push(format!("other={}", rest >> 20));
    }
    out.join(", ")
}
