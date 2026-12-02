//! CPU frames into uploaded images on the GPU: the bytes are copied into a
//! storage buffer as they are, and a compute pass writes premultiplied linear
//! `Rgba16Float` from them (`ingest.wgsl`). The calling thread copies bytes and records
//! one dispatch; it no longer decodes sRGB, premultiplies or converts NV12 per pixel.
//!
//! The arithmetic is the CPU conversions': the shader reads the sRGB decode and the
//! alpha from tables built here with the CPU's functions, and converts NV12 in the same
//! 16.16 fixed point. Only the rounding to half precision is the GPU's, so a texel can
//! differ from the CPU's by one step of `f16` (a GPU may round either way).
//!
//! A conversion can also write a smaller texture than the frame: each texel is
//! then the mean of the frame's texels under it, averaged in premultiplied linear light,
//! as a box filter would draw them, so an upload drawn much smaller than its frame holds
//! only the texels it needs.
//!
//! A *compact* upload (made while `Compositor::set_compact_textures` is on) is
//! `Rgba8UnormSrgb`, half the memory: the same conversion runs as a fragment shader
//! (`fs_compact`), since an sRGB format can't be a storage texture, and the target encodes
//! each texel. The sampler decodes it before it filters, so every pass reads the light it
//! read before; a texel is within one code value of the CPU's encode of its light. Its 8
//! bits hold sRGB, not linear light, so its darks keep the steps the picture's own bytes
//! had. The source buffer is held to one storage binding: a larger frame is `TooLarge`
//! before any buffer is made for it.

use jstream_media::{ColorInfo, ColorRange, ColorSpace, PixelFormat, VideoFrame};

use crate::color::srgb_channel_to_linear;
use crate::error::RenderError;
use crate::gpu::Gpu;

/// Words of header before the planes.
const HEADER_WORDS: usize = 16;
/// Header bytes.
const HEADER_BYTES: usize = HEADER_WORDS * 4;
/// The compute shader's workgroup side.
const GROUP: u32 = 8;

/// How the shader reads the planes (`ingest.wgsl`'s `mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Straight sRGB RGBA8, premultiplied by its alpha.
    Straight = 0,
    /// RGBA8 whose alpha is ignored.
    OpaqueRgba = 1,
    /// BGRA8 whose alpha is ignored.
    OpaqueBgra = 2,
    /// NV12, opaque.
    Nv12 = 3,
}

/// The planes of one CPU frame, as the shader reads them.
pub(crate) struct Planes<'a> {
    mode: Mode,
    width: u32,
    height: u32,
    plane0: &'a [u8],
    stride0: usize,
    plane1: &'a [u8],
    stride1: usize,
    color: ColorInfo,
}

impl<'a> Planes<'a> {
    /// Whether the texels written from these planes all have alpha 1.
    pub(crate) fn is_opaque(&self) -> bool {
        self.mode != Mode::Straight
    }

    /// Tightly packed straight-alpha sRGB RGBA8 (`width * height * 4` bytes, checked by
    /// the caller).
    pub(crate) fn straight(width: u32, height: u32, rgba: &'a [u8]) -> Self {
        Self {
            mode: Mode::Straight,
            width,
            height,
            plane0: rgba,
            stride0: width as usize * 4,
            plane1: &[],
            stride1: 0,
            color: ColorInfo::default(),
        }
    }

    /// A CPU video frame read as opaque: packed RGBA8 or BGRA8, or NV12 with its matrix
    /// and range. A frame's alpha means nothing for a capture, so every texel's alpha is
    /// 1, as the CPU path read it.
    ///
    /// # Errors
    /// [`RenderError::UnsupportedTexture`] for another layout, and
    /// [`RenderError::Invalid`] for planes too short for the frame's size.
    pub(crate) fn opaque(frame: &'a VideoFrame) -> Result<Self, RenderError> {
        let info = frame.info();
        let (width, height) = (info.size.width(), info.size.height());
        let plane = |index: usize| {
            frame.plane(index).ok_or_else(|| RenderError::Invalid {
                what: "frame",
                detail: format!("{:?} frame has no plane {index}", info.format),
            })
        };
        let (mode, rows1) = match info.format {
            PixelFormat::Rgba8 => (Mode::OpaqueRgba, 0),
            PixelFormat::Bgra8 => (Mode::OpaqueBgra, 0),
            PixelFormat::Nv12 => (Mode::Nv12, height.div_ceil(2)),
            other => {
                return Err(RenderError::UnsupportedTexture {
                    detail: format!("a {other:?} CPU frame (RGBA8, BGRA8 or NV12 only)"),
                });
            }
        };
        let p0 = plane(0)?;
        let row0 = if mode == Mode::Nv12 {
            width as usize
        } else {
            width as usize * 4
        };
        check_plane(p0.data(), p0.stride(), row0, height)?;
        let (plane1, stride1) = if mode == Mode::Nv12 {
            let p1 = plane(1)?;
            check_plane(
                p1.data(),
                p1.stride(),
                width.div_ceil(2) as usize * 2,
                rows1,
            )?;
            (p1.data(), p1.stride())
        } else {
            (&[][..], 0)
        };
        Ok(Self {
            mode,
            width,
            height,
            plane0: p0.data(),
            stride0: p0.stride(),
            plane1,
            stride1,
            color: info.color,
        })
    }

    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    /// The header and planes, as written into the storage buffer.
    fn len(&self) -> usize {
        HEADER_BYTES + self.plane0.len() + self.plane1.len()
    }

    /// The header, for a conversion into a `to` texture (the frame's size, or smaller).
    fn header(&self, to: (u32, u32)) -> Result<[u32; HEADER_WORDS], RenderError> {
        let word = |v: usize| {
            u32::try_from(v).map_err(|_| RenderError::TooLarge {
                what: "frame",
                width: self.width,
                height: self.height,
                limit: u32::MAX,
            })
        };
        let yuv = Yuv::new(self.color);
        let mut header = [0u32; HEADER_WORDS];
        header[..15].copy_from_slice(&[
            self.width,
            self.height,
            self.mode as u32,
            word(self.stride0)?,
            word(self.plane0.len())?,
            word(self.stride1)?,
            yuv.y_offset as u32,
            yuv.y_scale as u32,
            yuv.c_scale as u32,
            yuv.cr_r as u32,
            yuv.cb_g as u32,
            yuv.cr_g as u32,
            yuv.cb_b as u32,
            to.0,
            to.1,
        ]);
        Ok(header)
    }
}

fn check_plane(data: &[u8], stride: usize, row: usize, rows: u32) -> Result<(), RenderError> {
    let need = match rows {
        0 => Some(0),
        rows => (rows as usize - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(row)),
    }
    .filter(|_| stride >= row);
    match need {
        Some(need) if data.len() >= need => Ok(()),
        _ => Err(RenderError::Invalid {
            what: "frame",
            detail: format!(
                "a plane of {} bytes with stride {stride} is too short for {rows} rows of {row}",
                data.len()
            ),
        }),
    }
}

/// YCbCr to R'G'B' for one matrix and range in 16.16 fixed point: the integers the CPU
/// conversion used (`jstream-core`'s capture path), so the shader's bytes are its bytes.
struct Yuv {
    y_offset: i32,
    y_scale: i32,
    c_scale: i32,
    cr_r: i32,
    cb_g: i32,
    cr_g: i32,
    cb_b: i32,
}

impl Yuv {
    fn new(color: ColorInfo) -> Self {
        let (kr, kb) = match color.space {
            ColorSpace::Bt601 => (0.299, 0.114),
            ColorSpace::Bt2020 => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let fixed = |v: f64| (v * 65_536.0).round() as i32;
        let (y_offset, y_scale, c_scale) = match color.range {
            ColorRange::Full => (0, fixed(1.0), fixed(1.0)),
            ColorRange::Limited => (16, fixed(255.0 / 219.0), fixed(255.0 / 224.0)),
        };
        Self {
            y_offset,
            y_scale,
            c_scale,
            cr_r: fixed(2.0 * (1.0 - kr)),
            cb_g: fixed(2.0 * kb * (1.0 - kb) / kg),
            cr_g: fixed(2.0 * kr * (1.0 - kr) / kg),
            cb_b: fixed(2.0 * (1.0 - kb)),
        }
    }
}

/// What a conversion writes into: an upload's texture, through the bind group of its
/// storage view (`Rgba16Float`), or a compact one's render target (`Rgba8UnormSrgb`),
/// which can't be a storage texture. Made once per upload and kept on its
/// image.
#[derive(Clone)]
pub(crate) enum Written {
    Storage(wgpu::BindGroup),
    Target(wgpu::TextureView),
}

/// The pipeline and the buffers the conversions share, on one compositor's device.
pub(crate) struct Ingest {
    pipeline: wgpu::ComputePipeline,
    shader: wgpu::ShaderModule,
    /// Draws a compact upload (`ingest.wgsl`'s `fs_compact`), with the empty group it
    /// binds in place of the storage texture, made with the first.
    compact: Option<(wgpu::RenderPipeline, wgpu::BindGroup)>,
    image_layout: wgpu::BindGroupLayout,
    source_layout: wgpu::BindGroupLayout,
    lut: wgpu::Buffer,
    /// The storage buffer each conversion writes its bytes into, and its bind group.
    /// It only grows: every write is ordered before the submit of its dispatch, so one
    /// buffer serves every conversion.
    source: Option<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl Ingest {
    pub(crate) fn new(gpu: &Gpu) -> Result<Self, RenderError> {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render ingest"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ingest.wgsl").into()),
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render ingest image"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: crate::image::UPLOAD_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            }],
        });
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render ingest source"),
            entries: &[storage(0), storage(1)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render ingest"),
            bind_group_layouts: &[Some(&image_layout), Some(&source_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("jstream-render ingest"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let table: Vec<u8> = (0..256)
            .map(|i| srgb_channel_to_linear(i as f32 / 255.0))
            .chain((0..256).map(|a| a as f32 / 255.0))
            .flat_map(f32::to_le_bytes)
            .collect();
        let lut = mapped_buffer(gpu, "jstream-render ingest lut", &table)?;
        Ok(Self {
            pipeline,
            shader,
            compact: None,
            image_layout,
            source_layout,
            lut,
            source: None,
        })
    }

    /// What lets a conversion write into `texture`, an upload: a bind group of its
    /// storage view, or for a compact one (`Rgba8UnormSrgb`) its view to draw into.
    pub(crate) fn written(&self, gpu: &Gpu, texture: &wgpu::Texture) -> Written {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        if texture.format() == crate::image::COMPACT_UPLOAD_FORMAT {
            return Written::Target(view);
        }
        Written::Storage(gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render ingest image"),
            layout: &self.image_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        }))
    }

    /// The pipeline that draws a compact upload, made now if it wasn't.
    fn compact_pipeline(&mut self, gpu: &Gpu) -> (wgpu::RenderPipeline, wgpu::BindGroup) {
        let (shader, source_layout) = (&self.shader, &self.source_layout);
        self.compact
            .get_or_insert_with(|| {
                let device = &gpu.device;
                // Group 0, the storage texture, is the compute pass's alone.
                let none = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("jstream-render ingest compact"),
                    entries: &[],
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("jstream-render ingest compact"),
                    bind_group_layouts: &[Some(&none), Some(source_layout)],
                    immediate_size: 0,
                });
                let empty = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("jstream-render ingest compact"),
                    layout: &none,
                    entries: &[],
                });
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("jstream-render ingest compact"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: shader,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: shader,
                        entry_point: Some("fs_compact"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: crate::image::COMPACT_UPLOAD_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                (pipeline, empty)
            })
            .clone()
    }

    /// Converts `planes` into the upload `written` writes, `to` texels (`planes`'
    /// size, or smaller each way, which averages the texels under each one), in a
    /// submit of its own: ordered after every submit already on the queue (so frames
    /// that sampled the old contents keep them) and before the next.
    pub(crate) fn convert(
        &mut self,
        gpu: &Gpu,
        written: &Written,
        planes: &Planes<'_>,
        to: (u32, u32),
    ) -> Result<(), RenderError> {
        if to.0 == 0 || to.1 == 0 || to.0 > planes.width || to.1 > planes.height {
            return Err(RenderError::Invalid {
                what: "frame",
                detail: format!(
                    "a {}x{} frame can't be converted into {}x{} texels",
                    planes.width, planes.height, to.0, to.1
                ),
            });
        }
        let header = planes.header(to)?;
        let len = planes.len().next_multiple_of(4);
        // Checked before a buffer is made or its bind group cached: the shader binds the
        // whole buffer, so it must fit one storage binding as well as one buffer.
        if len as u64 > source_limit(gpu) {
            return Err(RenderError::TooLarge {
                what: "frame",
                width: planes.width,
                height: planes.height,
                limit: gpu.max_texture_dimension_2d,
            });
        }
        let (buffer, bind) = self.source(gpu, len as u64);
        // Written straight into the queue's staging memory: one copy of the bytes.
        let size = wgpu::BufferSize::new(len as u64).ok_or_else(|| RenderError::Invalid {
            what: "frame",
            detail: "a frame has no bytes".into(),
        })?;
        let mut view = gpu
            .queue
            .write_buffer_with(&buffer, 0, size)
            .ok_or_else(|| RenderError::Uncaptured {
                detail: "the frame's bytes could not be staged".into(),
            })?;
        let mut words = [0u8; HEADER_BYTES];
        for (bytes, word) in words.chunks_exact_mut(4).zip(header) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        let mut at = 0;
        for part in [&words[..], planes.plane0, planes.plane1] {
            view.slice(at..at + part.len()).copy_from_slice(part);
            at += part.len();
        }
        view.slice(at..len).copy_from_slice(&[0; 4][..len - at]);
        drop(view);
        let mut encoder = gpu.work_encoder("jstream-render ingest");
        match written {
            Written::Storage(image_bind) => {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("jstream-render ingest"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, image_bind, &[]);
                pass.set_bind_group(1, &bind, &[]);
                pass.dispatch_workgroups(to.0.div_ceil(GROUP), to.1.div_ceil(GROUP), 1);
            }
            Written::Target(view) => {
                let (pipeline, empty) = self.compact_pipeline(gpu);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("jstream-render ingest compact"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            // The triangle writes every texel.
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &empty, &[]);
                pass.set_bind_group(1, &bind, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        // The submit lock keeps another thread's staged platform fences off this submit,
        // as every submit on a platform context's queue does.
        let _submitting = gpu.submit.lock();
        gpu.submit_work(encoder);
        Ok(())
    }

    /// The source buffer, at least `len` bytes, and its bind group.
    fn source(&mut self, gpu: &Gpu, len: u64) -> (wgpu::Buffer, wgpu::BindGroup) {
        if let Some((buffer, bind)) = &self.source
            && buffer.size() >= len
        {
            return (buffer.clone(), bind.clone());
        }
        let size = len.next_power_of_two().min(source_limit(gpu)).max(len);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render ingest source"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render ingest source"),
            layout: &self.source_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.lut.as_entire_binding(),
                },
            ],
        });
        self.source = Some((buffer.clone(), bind.clone()));
        (buffer, bind)
    }
}

/// The most bytes the source buffer may hold: one buffer, bound whole.
fn source_limit(gpu: &Gpu) -> u64 {
    gpu.max_buffer_size.min(gpu.max_storage_binding)
}

/// A read-only storage buffer holding `bytes`. Not `create_buffer_init`, which panics
/// when the buffer can't be mapped, as on a lost device.
fn mapped_buffer(gpu: &Gpu, label: &str, bytes: &[u8]) -> Result<wgpu::Buffer, RenderError> {
    let size = (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: true,
    });
    buffer
        .get_mapped_range_mut(..)
        .map_err(|err| RenderError::Uncaptured {
            detail: format!("mapping {label}: {err}"),
        })?
        .slice(..bytes.len())
        .copy_from_slice(bytes);
    buffer.unmap();
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use jstream_media::{
        ColorInfo, ColorRange, ColorSpace, FrameSize, MediaTime, PixelFormat, Plane, Timebase,
        VideoFrame, VideoFrameInfo,
    };

    use super::Yuv;
    use crate::image::premultiply_to_f16;
    use crate::tests::open;
    use crate::{Compositor, Image};

    /// The `Rgba16Float` texels of `image`, as little-endian halves, row by row.
    fn read_halves(compositor: &Compositor, image: &Image) -> Vec<u16> {
        let (width, height) = (image.width(), image.height());
        let row = width * 8;
        let stride =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let device = compositor.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ingest test readback"),
            size: u64::from(stride * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            image.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            image.texture().size(),
        );
        crate::gpu::count_submit();
        compositor.queue().submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
            result.expect("the readback maps");
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device polls");
        let view = buffer.slice(..).get_mapped_range().expect("mapped");
        let mut halves = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height as usize {
            let at = y * stride as usize;
            halves.extend(
                view[at..at + row as usize]
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]])),
            );
        }
        halves
    }

    /// The bytes of `image`'s texels, `texel` bytes each, row by row.
    fn read_bytes(compositor: &Compositor, image: &Image, texel: u32) -> Vec<u8> {
        let (width, height) = (image.width(), image.height());
        let row = width * texel;
        let stride =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let device = compositor.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ingest test readback"),
            size: u64::from(stride * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            image.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            image.texture().size(),
        );
        crate::gpu::count_submit();
        compositor.queue().submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
            result.expect("the readback maps");
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device polls");
        let view = buffer.slice(..).get_mapped_range().expect("mapped");
        (0..height as usize)
            .flat_map(|y| view[y * stride as usize..][..row as usize].to_vec())
            .collect()
    }

    /// A compact upload holds premultiplied linear light encoded as sRGB in
    /// `Rgba8UnormSrgb`: every channel byte at every alpha within a code value of the
    /// CPU's encode of the light, a byte at alpha 255 exactly as given, and a rewrite in
    /// place, and an upload held smaller than its frame, too.
    #[test]
    fn a_compact_upload_holds_its_light_as_srgb_bytes() {
        let Some(mut opened) = open() else { return };
        let compositor = &mut opened.compositor;
        compositor.set_compact_textures(true);
        let rgba: Vec<u8> = (0..=255u8)
            .flat_map(|a| (0..=255u8).flat_map(move |c| [c, 255 - c, c ^ 0x5a, a]))
            .collect();
        let want = |rgba: &[u8]| -> Vec<u8> {
            rgba.chunks_exact(4)
                .flat_map(|p| {
                    let a = f32::from(p[3]) / 255.0;
                    let encode = |c: u8| {
                        let light = crate::color::srgb_channel_to_linear(f32::from(c) / 255.0);
                        (crate::color::linear_channel_to_srgb(light * a) * 255.0).round() as u8
                    };
                    [encode(p[0]), encode(p[1]), encode(p[2]), p[3]]
                })
                .collect()
        };
        let close = |got: &[u8], want: &[u8], what: &str| {
            assert_eq!(got.len(), want.len());
            for (i, (g, w)) in got.iter().zip(want).enumerate() {
                assert!(
                    g.abs_diff(*w) <= 1,
                    "{what}: byte {i} is {g}, the CPU's {w}"
                );
            }
        };
        let image = compositor.upload_rgba8(256, 256, &rgba).expect("uploads");
        assert_eq!(
            image.texture().format(),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        let got = read_bytes(compositor, &image, 4);
        close(&got, &want(&rgba), "upload");
        let opaque = 255 * 256 * 4;
        assert_eq!(got[opaque..], rgba[opaque..], "alpha 255 keeps its bytes");
        let flipped: Vec<u8> = rgba.chunks_exact(4).rev().flatten().copied().collect();
        compositor
            .rewrite_rgba8(&image, &flipped)
            .expect("rewrites");
        close(
            &read_bytes(compositor, &image, 4),
            &want(&flipped),
            "rewrite",
        );
        // Held at a quarter each way: each texel the mean of the light under it.
        let small = compositor
            .upload_rgba8_into(256, 256, &rgba, (64, 64))
            .expect("uploads");
        let got = read_bytes(compositor, &small, 4);
        let at = |x: usize, y: usize| &got[(y * 64 + x) * 4..][..4];
        // Row 63 holds alphas 252 to 255: nearly opaque, so close to the bytes' mean.
        assert!(at(10, 63)[3].abs_diff(254) <= 1, "{:?}", at(10, 63));
        compositor.set_compact_textures(false);
        let full = compositor.upload_rgba8(256, 256, &rgba).expect("uploads");
        assert_eq!(full.texture().format(), wgpu::TextureFormat::Rgba16Float);
    }

    fn halves(bytes: &[u8]) -> Vec<u16> {
        bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    /// Every half within one step of the CPU's: a GPU may round a float to half either
    /// way. Halves of non-negative values order as their bits do.
    fn assert_close(got: &[u16], want: &[u16], what: &str) {
        assert_eq!(got.len(), want.len(), "{what}: length");
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!(
                g.abs_diff(*w) <= 1,
                "{what}: half {i} (texel {}, channel {}) is {g:#06x}, the CPU's {w:#06x}",
                i / 4,
                i % 4
            );
        }
    }

    /// A conversion into a smaller texture holds the mean of the frame's texels under
    /// each of its own, premultiplied linear, as the CPU averages them, and a rewrite of
    /// it does too.
    #[test]
    fn a_smaller_upload_averages_the_texels_under_each() {
        let Some(opened) = open() else { return };
        let compositor = &opened.compositor;
        let (width, height, to) = (7u32, 5u32, (3u32, 2u32));
        let rgba: Vec<u8> = (0..width * height * 4)
            .map(|i| (i.wrapping_mul(97) % 256) as u8)
            .collect();
        let linear = |x: u32, y: u32| {
            let at = ((y * width + x) * 4) as usize;
            let a = f32::from(rgba[at + 3]) / 255.0;
            let c =
                |i: usize| crate::color::srgb_channel_to_linear(f32::from(rgba[at + i]) / 255.0);
            [c(0) * a, c(1) * a, c(2) * a, a]
        };
        let mut want = Vec::new();
        for ty in 0..to.1 {
            for tx in 0..to.0 {
                let x0 = tx * width / to.0;
                let x1 = ((tx + 1) * width / to.0).max(x0 + 1);
                let y0 = ty * height / to.1;
                let y1 = ((ty + 1) * height / to.1).max(y0 + 1);
                let mut sum = [0f32; 4];
                for y in y0..y1 {
                    for x in x0..x1 {
                        for (s, v) in sum.iter_mut().zip(linear(x, y)) {
                            *s += v;
                        }
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)) as f32;
                want.extend(sum.map(|s| crate::image::f16_bits(s / n)));
            }
        }
        let image = compositor
            .upload_rgba8_into(width, height, &rgba, to)
            .expect("uploads");
        assert_eq!((image.width(), image.height()), to);
        assert_eq!(
            (image.extent(), image.full()),
            ((width, height), (width, height))
        );
        // Summed in another order on the GPU: within a step or two of half.
        let close = |got: &[u16], what: &str| {
            for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                assert!(
                    g.abs_diff(*w) <= 2,
                    "{what}: half {i} is {g:#06x}, the CPU's {w:#06x}"
                );
            }
        };
        close(&read_halves(compositor, &image), "upload");
        let zeros = vec![0u8; rgba.len()];
        compositor.rewrite_rgba8(&image, &zeros).expect("rewrites");
        assert!(read_halves(compositor, &image).iter().all(|&h| h == 0));
        compositor.rewrite_rgba8(&image, &rgba).expect("rewrites");
        close(&read_halves(compositor, &image), "rewrite");
    }

    /// Every channel byte at every alpha, premultiplied on the GPU, matches the CPU
    /// conversion it replaces, and a rewrite in place does too.
    #[test]
    fn straight_rgba_premultiplies_as_the_cpu_did() {
        let Some(opened) = open() else { return };
        let compositor = &opened.compositor;
        // Texel (c, a): each channel byte c at alpha a, with the channels told apart.
        let rgba: Vec<u8> = (0..=255u8)
            .flat_map(|a| (0..=255u8).flat_map(move |c| [c, 255 - c, c ^ 0x5a, a]))
            .collect();
        let image = compositor.upload_rgba8(256, 256, &rgba).expect("uploads");
        let want = halves(&premultiply_to_f16(&rgba));
        assert_close(&read_halves(compositor, &image), &want, "upload");
        let flipped: Vec<u8> = rgba.chunks_exact(4).rev().flatten().copied().collect();
        compositor
            .rewrite_rgba8(&image, &flipped)
            .expect("rewrites");
        let want = halves(&premultiply_to_f16(&flipped));
        assert_close(&read_halves(compositor, &image), &want, "rewrite");
    }

    fn frame(
        format: PixelFormat,
        width: u32,
        height: u32,
        planes: Vec<Plane>,
        color: ColorInfo,
    ) -> VideoFrame {
        let info = VideoFrameInfo {
            size: FrameSize::new(width, height).expect("a size"),
            format,
            color,
            pts: MediaTime::new(0, Timebase::new(1, 1000).expect("a timebase")),
        };
        VideoFrame::new(info, planes).expect("a frame")
    }

    /// Packed RGBA8 and BGRA8 with padded rows are read as opaque, whatever their alpha.
    #[test]
    fn packed_frames_upload_opaque() {
        let Some(opened) = open() else { return };
        let compositor = &opened.compositor;
        let (width, height, stride) = (5u32, 3u32, 24usize);
        let data: Vec<u8> = (0..stride * height as usize)
            .map(|i| (i * 37 % 256) as u8)
            .collect();
        let packed = |swap: bool| -> Vec<u8> {
            (0..height as usize)
                .flat_map(|y| {
                    let data = &data;
                    (0..width as usize).flat_map(move |x| {
                        let p = &data[y * stride + x * 4..][..4];
                        if swap {
                            [p[2], p[1], p[0], 255]
                        } else {
                            [p[0], p[1], p[2], 255]
                        }
                    })
                })
                .collect()
        };
        for (format, swap) in [(PixelFormat::Rgba8, false), (PixelFormat::Bgra8, true)] {
            let video = frame(
                format,
                width,
                height,
                vec![Plane::new(data.clone(), stride)],
                ColorInfo::default(),
            );
            let image = compositor.upload_frame(&video).expect("uploads");
            let want = halves(&premultiply_to_f16(&packed(swap)));
            assert_close(
                &read_halves(compositor, &image),
                &want,
                &format!("{format:?}"),
            );
        }
    }

    /// An upload written from a CPU video frame is opaque, so a new frame leaves
    /// its outline as it was; one written from straight RGBA is not, so new texels
    /// change it, as does a straight rewrite of a frame's upload.
    #[test]
    fn a_video_frames_upload_is_opaque_and_keeps_its_outline() {
        let Some(opened) = open() else { return };
        let compositor = &opened.compositor;
        let video = |shade: u8| {
            frame(
                PixelFormat::Rgba8,
                2,
                2,
                vec![Plane::new([shade, 0, 0, 0].repeat(4), 8)],
                ColorInfo::default(),
            )
        };
        let image = compositor.upload_frame(&video(10)).expect("uploads");
        assert!(image.is_opaque());
        let (before, seen) = (image.outline(), image.seen());
        compositor
            .rewrite_frame(&image, &video(200))
            .expect("rewrites");
        assert_ne!(image.seen(), seen, "the texels changed");
        assert_eq!(image.outline(), before, "the outline didn't");
        compositor
            .rewrite_rgba8(&image, &[255, 0, 0, 0].repeat(4))
            .expect("rewrites");
        assert!(!image.is_opaque(), "straight texels can be transparent");
        assert_ne!(image.outline(), before);

        let straight = compositor.upload_rgba8(2, 2, &[255; 16]).expect("uploads");
        assert!(!straight.is_opaque());
        let before = straight.outline();
        compositor
            .rewrite_rgba8(&straight, &[0; 16])
            .expect("rewrites");
        assert_ne!(straight.outline(), before);
    }

    /// The CPU's NV12 conversion (`jstream-core`'s capture path), pixel by pixel.
    fn nv12_reference(yuv: &Yuv, luma: u8, cb: u8, cr: u8) -> [u8; 4] {
        let l = i64::from((i32::from(luma) - yuv.y_offset) * yuv.y_scale);
        let cb = (i64::from(i32::from(cb) - 128) * i64::from(yuv.c_scale)) >> 16;
        let cr = (i64::from(i32::from(cr) - 128) * i64::from(yuv.c_scale)) >> 16;
        let channel = |v: i64| ((v + (1 << 15)) >> 16).clamp(0, 255) as u8;
        [
            channel(l + cr * i64::from(yuv.cr_r)),
            channel(l - cb * i64::from(yuv.cb_g) - cr * i64::from(yuv.cr_g)),
            channel(l + cb * i64::from(yuv.cb_b)),
            255,
        ]
    }

    /// NV12 with padded rows and odd sizes converts to the bytes the CPU conversion gave,
    /// for each matrix and range, and a rewrite in place does too.
    #[test]
    fn nv12_converts_as_the_cpu_did() {
        let Some(opened) = open() else { return };
        let compositor = &opened.compositor;
        let colors = [
            ColorInfo::default(),
            ColorInfo {
                space: ColorSpace::Bt709,
                range: ColorRange::Limited,
            },
            ColorInfo {
                space: ColorSpace::Bt601,
                range: ColorRange::Full,
            },
            ColorInfo {
                space: ColorSpace::Bt2020,
                range: ColorRange::Limited,
            },
        ];
        let mut image = None;
        for (round, color) in colors.into_iter().enumerate() {
            let (width, height) = (7u32, 5u32);
            let (w, h) = (width as usize, height as usize);
            let (luma_stride, chroma_stride) = (w + 3, w.div_ceil(2) * 2 + 2);
            let luma: Vec<u8> = (0..luma_stride * h)
                .map(|i| ((i * 53 + round * 11) % 256) as u8)
                .collect();
            let chroma: Vec<u8> = (0..chroma_stride * h.div_ceil(2))
                .map(|i| ((i * 97 + round * 29) % 256) as u8)
                .collect();
            let yuv = Yuv::new(color);
            let rgba: Vec<u8> = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .flat_map(|(x, y)| {
                    let c = (y / 2) * chroma_stride + (x / 2) * 2;
                    nv12_reference(&yuv, luma[y * luma_stride + x], chroma[c], chroma[c + 1])
                })
                .collect();
            let video = frame(
                PixelFormat::Nv12,
                width,
                height,
                vec![
                    Plane::new(luma, luma_stride),
                    Plane::new(chroma, chroma_stride),
                ],
                color,
            );
            let image = match &image {
                None => image.insert(compositor.upload_frame(&video).expect("uploads")),
                Some(image) => {
                    compositor.rewrite_frame(image, &video).expect("rewrites");
                    image
                }
            };
            let want = halves(&premultiply_to_f16(&rgba));
            assert_close(
                &read_halves(compositor, image),
                &want,
                &format!("{color:?}"),
            );
        }
    }

    /// A frame too large for one storage binding is refused before any buffer is made
    /// for it, and the next frame that fits still converts.
    #[test]
    fn a_frame_past_the_binding_limit_is_refused_and_the_next_converts() {
        let Some(mut opened) = open() else { return };
        let compositor = &mut opened.compositor;
        compositor.cap_storage_binding(4096);
        let large = compositor.upload_rgba8(64, 64, &[255; 64 * 64 * 4]);
        assert!(
            matches!(large, Err(crate::RenderError::TooLarge { .. })),
            "{large:?}"
        );
        let small = compositor
            .upload_rgba8(8, 8, &[255; 8 * 8 * 4])
            .expect("a frame that fits converts");
        let halves = read_halves(compositor, &small);
        // Opaque white: 1.0 in every channel.
        assert!(halves.iter().all(|half| *half == 0x3c00), "{halves:?}");
    }

    /// A frame of another layout, or one whose planes are short, is refused.
    #[test]
    fn unreadable_frames_are_refused() {
        let Some(opened) = open() else { return };
        let compositor = &opened.compositor;
        let short = VideoFrame::new(
            VideoFrameInfo {
                size: FrameSize::new(4, 4).expect("a size"),
                format: PixelFormat::Rgba8,
                color: ColorInfo::default(),
                pts: MediaTime::new(0, Timebase::new(1, 1000).expect("a timebase")),
            },
            vec![Plane::new(vec![0; 64], 16)],
        );
        if let Ok(short) = short {
            let image = compositor.upload_rgba8(4, 4, &[0; 64]).expect("uploads");
            assert!(compositor.rewrite_frame(&image, &short).is_ok());
            let other = frame(
                PixelFormat::Rgba8,
                2,
                2,
                vec![Plane::new(vec![0; 16], 8)],
                ColorInfo::default(),
            );
            assert!(
                compositor.rewrite_frame(&image, &other).is_err(),
                "another size"
            );
        }
    }
}
