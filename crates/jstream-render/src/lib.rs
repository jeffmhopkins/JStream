//! One-scene GPU compositor. It owns a wgpu device (or borrows the platform's), draws a
//! stack of images in linear light, and can read the result back as straight sRGB RGBA8
//! or convert it to NV12 for the encoders.
//! Layer 2: no `unsafe`. The scene graph is the same layer, so the engine builds the
//! [`Scene`] snapshot and calls in.
//!
//! **Real-time contract.** This crate has no render thread: calling
//! [`Compositor::render`] is the caller's tick, on `jstream-core`'s render thread. It
//! does not wait on the control plane and does no file or network I/O, and it does not
//! allocate per item on the steady path (GPU calls may allocate inside the driver). The
//! one thread it starts is a [`Copier`]'s `jstream-readback`, which only copies mapped
//! readback buffers out. What it frees comes back as [`Reclaimed`], so the caller's thread
//! hands it to a collector. The images it drops itself are a filter's scratch layers, a
//! video delay's held frames and a program's feedback layers, and only when a filter's
//! size or settings change.
//!
//! **Working space.** Linear light, premultiplied, in `Rgba16Float` (or `Rgba8UnormSrgb`
//! for uploads once compact textures are on). The output a caller samples or reads back
//! is `Rgba8UnormSrgb`: straight alpha, sRGB transfer, BT.709 primaries.
//!
//! **Interop.** The engine builds every compositor on the platform's `GpuContext`
//! ([`Compositor::on_context`]) so capture, composite and encode share one device and its
//! pipelines; [`Compositor::open`] opens a device of its own for fakes, CI and headless
//! machines. A `GpuFrame` keeps its `FrameSync`, which `render` stages before the submit
//! that samples it. Staging is the platform's safe method; this crate never calls
//! wgpu-hal. An [`Image`] draws only in the compositor that made it: `render` refuses an
//! item whose image came from another one before any GPU work.
//!
//! **Not here.** The render thread, its snapshots and the choice of encode target are
//! `jstream-core`'s, and so is the video filter chain runtime (the built-in filters'
//! passes are here). Loading effect packs and shader sources is `jstream-effects`'s; this
//! crate only draws them. No P010, BT.601 or BT.2020 conversion.

#![forbid(unsafe_code)]

mod blend;
mod cache;
mod color;
mod compositor;
mod convert;
mod downscale;
mod error;
mod filter;
mod gpu;
mod ground;
mod image;
mod ingest;
mod mips;
mod model;
mod panorama_blur;
mod pipelines;
mod place;
mod probe;
mod readback;
mod scene;
mod sky;
mod spans;
mod timer;
pub mod transition;
mod turn;
mod wipe;

pub use cache::{Reclaimed, ResourceCache};
pub use compositor::{Compositor, ModelUploader};
pub use convert::{Nv12Converter, Nv12Pass, Nv12Planes, Nv12Target};
pub use downscale::{Downscaled, Downscaler};
pub use error::{NO_ADAPTER_HINT, RenderError};
pub use filter::{
    DepthReflection, DepthShadow, DepthSurface, ExternalFilter, ExternalProgram,
    FIRST_INPUT_BINDING, FilterClock, Lut, LutError, MAX_PROGRAM_BYTES, PRELUDE as FILTER_PRELUDE,
    PROGRAM_AUDIO_BANDS, PROGRAM_DAW_MODS, PROGRAM_DAW_WIDTH, PROGRAM_MAX_INPUTS,
    PROGRAM_MAX_PASSES, PROGRAM_PARAMS_BINDING, PROGRAM_PRELUDE, ProgramAudio, ProgramDaw,
    ProgramImage, ProgramInput, ProgramPass, SCREEN_REFLECTIONS_KIND, SONG_WRAP_BEATS, VideoFilter,
    ViewDepth, depth_descriptors as depth_filter_descriptors,
    descriptors as video_filter_descriptors, lut_image, outset as video_filter_outset,
    reads_depth as video_filter_reads_depth, reads_shadows as video_filter_reads_shadows,
    reads_surface as video_filter_reads_surface,
    reflection_divisor as video_filter_reflection_divisor,
    reflection_floor as video_filter_reflection_floor,
    reflection_reach as video_filter_reflection_reach, screen_reflections_descriptor,
};
pub use gpu::{OpenOptions, adapter_available, context_lost, submits_on_this_thread};
pub use ground::{GroundDraw, GroundSurface};
pub use image::{Image, Outline, Seen, Window};
pub use jstream_protocol::BlendMode;
pub use model::{
    CardDraw, DepthAlpha, Environment, GpuModel, LightKind, Lighting, LiveTexture,
    MAX_EMISSIVE_STRENGTH, MAX_SCENE_LIGHTS, MAX_SHADOW_MAPS, MaterialDrive, ModelDepth, ModelDraw,
    PostAntialiasing, ProbeLookup, SHADOW_MAP_PX, SceneLight, SeenModel, ShadowMap, SharedModel,
    TextureMap,
};
pub use pipelines::{
    PipelineStall, PipelineWaits,
    take_stalls_on_this_thread as take_pipeline_stalls_on_this_thread,
    waits_on_this_thread as pipeline_waits_on_this_thread,
};
pub use probe::ProbeFace;
pub use readback::{Copier, READBACK_DEPTH, ReadbackFormat, ReadbackRing};
pub use scene::{Color, Crop, Item, LegacyTransform, Output, Placement, Scene, Snapshot};
pub use sky::{DeepSky, MAX_SKY_PICTURES, MAX_STAR_BRIGHTNESS, SkyDraw, SkyPicture};
pub use spans::gpu_unit_part;

#[cfg(test)]
mod tests;
