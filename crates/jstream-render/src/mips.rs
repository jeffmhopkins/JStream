//! Mips for a source placed in 3D.
//!
//! A source with a 3D placement gets a chain of its own: `Rgba16Float`, premultiplied
//! linear like an upload, with every level down to 1×1. With compact textures on, the
//! chain is `Rgba8UnormSrgb` instead, written by the same passes; it holds light past 1 as
//! 1, so a reflected panorama's chain is always full. The composite pass samples it
//! with trilinear filtering and 16× anisotropy, clamped to what the adapter offers. The
//! chain lives on the [`Image`] and goes with it, so a source never placed in 3D has none.
//!
//! A chain is built from the item's crop, not the whole source ([`Region`]): level 0 is
//! the cropped texels, so no coarser level averages a texel past the crop into the
//! item's edge, and clamping to the chain's edge keeps the anisotropic footprint inside
//! it too. An image keeps one chain per crop it is drawn with.
//!
//! A 2D item drawn small samples a chain too: one whose canvas pixel spans more
//! than `MINIFIED` texels along an axis aliases with one bilinear tap. When it spans
//! `2^k` or more along both, the sampler never reads the levels finer than `k`, so its
//! chain starts `k` levels down ([`Mips::skip`], at most [`MAX_SKIP`]): level 0 is the
//! region at `1 / 2^k` of its size, and the chain holds `1 / 4^k` of the texels.
//!
//! Every level is the exact box average of the texels it covers (`mip.wgsl`), so a level
//! of odd size, whose next level's texels each cover a little over 2×2, and a level 0
//! that starts levels down, whose texels cover about `2^k` on a side, both average every
//! texel they cover.
//!
//! A chain is rebuilt on the GPU only when its image changed since its last build, so
//! once per source and frame however many mixes or nested scenes draw it: an upload
//! when it was rewritten, a layer when `render_into` drew into it, and an import when
//! it was handed a new frame ([`Image::mark_changed`], which `ResourceCache::import`
//! calls for each new frame, not for the same frame shown again).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::image::{Alpha, Image};

/// The most levels a chain starts below its region's size: level 0's texels then
/// average about `2^3` source texels per axis each: a little more (up to 10) where the
/// region's size isn't a multiple of 8, and the whole region for one narrower than 16.
pub(crate) const MAX_SKIP: u32 = 3;

/// Never built.
const NEVER: u64 = u64::MAX;

/// The source texels a chain is built from: an item's crop, in source pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    /// The whole of a `source_width` × `source_height` source.
    pub(crate) fn whole(source_width: u32, source_height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width: source_width.max(1),
            height: source_height.max(1),
        }
    }

    /// The region, given in an image's extent (the size it is placed at), in
    /// its texels: an image drawn with more pixels than its extent has more texels per
    /// source pixel. Widened outwards to whole texels and kept inside the texture, so the
    /// chain holds every texel the crop shows.
    pub(crate) fn in_texels(self, extent: (u32, u32), texels: (u32, u32)) -> Self {
        if extent == texels {
            return self;
        }
        let span = |start: u32, len: u32, from: u32, to: u32| {
            let (from, to) = (u64::from(from.max(1)), u64::from(to.max(1)));
            let first = u64::from(start) * to / from;
            let end = (u64::from(start) + u64::from(len)) * to;
            let end = end.div_ceil(from).min(to);
            let first = first.min(to - 1);
            // Both fit in u32: they are at most `to`, a u32.
            let first = u32::try_from(first).unwrap_or(u32::MAX);
            let end = u32::try_from(end).unwrap_or(u32::MAX);
            (first, end.saturating_sub(first).max(1))
        };
        let (x, width) = span(self.x, self.width, extent.0, texels.0);
        let (y, height) = span(self.y, self.height, extent.1, texels.1);
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Level 0's uniform: the region's `[x, y, width, height]` in source texels, then
    /// the level's `width` and `height` (and two unused).
    fn uniform(self, level: (u32, u32)) -> [f32; 8] {
        [
            self.x as f32,
            self.y as f32,
            self.width as f32,
            self.height as f32,
            level.0 as f32,
            level.1 as f32,
            0.0,
            0.0,
        ]
    }
}

/// What builds every chain: for level 0, one pipeline per way a source sample is read,
/// each reading the chain's region; for the levels below, one that halves the level
/// above; and the samplers. One set of pipelines per chain format, the compact one made
/// the first time a compact chain is built.
pub(crate) struct MipPipelines {
    full: FormatPipelines,
    compact: std::sync::OnceLock<FormatPipelines>,
    shader: wgpu::ShaderModule,
    first_layout: wgpu::PipelineLayout,
    next_layout: wgpu::PipelineLayout,
    /// The layout of a chain's region, level 0's second group.
    region_layout: wgpu::BindGroupLayout,
    /// What a level below the first reads the level above through: its texels only.
    /// `mip.wgsl` reads every texel with `textureLoad`, so no sampler is bound, and a
    /// device that keeps a buffer for each bind group's samplers (D3D12) keeps none for
    /// a chain's levels.
    level_layout: wgpu::BindGroupLayout,
    /// Trilinear with 16× anisotropy: what the composite pass reads a chain with.
    pub(crate) anisotropic: wgpu::Sampler,
}

/// The pipelines that write one chain format.
struct FormatPipelines {
    premultiplied: wgpu::RenderPipeline,
    straight: wgpu::RenderPipeline,
    srgb: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    next: wgpu::RenderPipeline,
}

impl FormatPipelines {
    fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        (first_layout, next_layout): (&wgpu::PipelineLayout, &wgpu::PipelineLayout),
        format: wgpu::TextureFormat,
    ) -> Self {
        let pipeline = |pipeline_layout: &wgpu::PipelineLayout, entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("jstream-render-mip"),
                layout: Some(pipeline_layout),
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
        };
        Self {
            premultiplied: pipeline(first_layout, "fs_premultiplied"),
            straight: pipeline(first_layout, "fs_straight"),
            srgb: pipeline(first_layout, "fs_srgb"),
            opaque: pipeline(first_layout, "fs_opaque"),
            next: pipeline(next_layout, "fs_next"),
        }
    }
}

impl MipPipelines {
    pub(crate) fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-mip"),
            source: wgpu::ShaderSource::Wgsl(include_str!("mip.wgsl").into()),
        });
        let region_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-mip-region"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(REGION_BYTES),
                },
                count: None,
            }],
        });
        let level_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-mip-level"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let first_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-mip-first"),
            bind_group_layouts: &[Some(layout), Some(&region_layout)],
            immediate_size: 0,
        });
        let next_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-mip"),
            bind_group_layouts: &[Some(&level_layout)],
            immediate_size: 0,
        });
        let full = FormatPipelines::new(
            device,
            &shader,
            (&first_layout, &next_layout),
            MipFormat::Full.texture_format(),
        );
        let clamp = wgpu::AddressMode::ClampToEdge;
        Self {
            full,
            compact: std::sync::OnceLock::new(),
            shader,
            first_layout,
            next_layout,
            region_layout,
            level_layout,
            // wgpu clamps the anisotropy to 1 on an adapter without anisotropic
            // filtering, and every filter must be linear for it.
            anisotropic: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("jstream-render-anisotropic"),
                address_mode_u: clamp,
                address_mode_v: clamp,
                address_mode_w: clamp,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 16,
                ..Default::default()
            }),
        }
    }

    /// The pipelines that write `format`, made now if they weren't.
    fn of(&self, device: &wgpu::Device, format: MipFormat) -> &FormatPipelines {
        match format {
            MipFormat::Full => &self.full,
            MipFormat::Compact => self.compact.get_or_init(|| {
                FormatPipelines::new(
                    device,
                    &self.shader,
                    (&self.first_layout, &self.next_layout),
                    format.texture_format(),
                )
            }),
        }
    }
}

/// What a chain's texels are held as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MipFormat {
    /// `Rgba16Float`, premultiplied linear like an upload: eight bytes a texel, and
    /// light past 1 kept, as a panorama a surface reflects needs.
    Full,
    /// `Rgba8UnormSrgb`, premultiplied linear encoded as sRGB, which the sampler
    /// decodes before it filters: four bytes a texel, half of [`Self::Full`]. An sRGB
    /// step is under half a code value of what an 8-bit picture or frame showed, and
    /// light past 1 is held as 1.
    Compact,
}

impl MipFormat {
    /// The texture format a chain of this kind is held in.
    pub(crate) fn texture_format(self) -> wgpu::TextureFormat {
        match self {
            MipFormat::Full => wgpu::TextureFormat::Rgba16Float,
            MipFormat::Compact => wgpu::TextureFormat::Rgba8UnormSrgb,
        }
    }
}

/// Level 0's uniform: two `vec4<f32>`, the region in source texels and the level's size.
const REGION_BYTES: u64 = 32;

/// One source's chain, for one region of it.
pub(crate) struct Mips {
    /// What the composite pass binds: the whole chain and the anisotropic sampler.
    pub(crate) bind_group: wgpu::BindGroup,
    /// The whole chain, for a pass that binds it with a sampler of its own (a model's
    /// live texture), and its texture, which tells chains apart.
    pub(crate) whole: (wgpu::Texture, wgpu::TextureView),
    /// The source texels the chain is built from.
    region: Region,
    /// How many levels below the region's own size level 0 is, at most [`MAX_SKIP`].
    skip: u32,
    /// What its texels are held as.
    format: MipFormat,
    /// Level 0's second group: the region in source texels, and level 0's size.
    region_group: wgpu::BindGroup,
    /// Each level's render-target view, level 0 first.
    targets: Vec<wgpu::TextureView>,
    /// Level `i`'s input for level `i + 1`: its view alone.
    inputs: Vec<wgpu::BindGroup>,
    /// The image's generation at the last build, or [`NEVER`].
    built: AtomicU64,
    /// How many times the chain was recorded, for tests.
    #[cfg(test)]
    builds: AtomicU64,
    /// A panorama's blurred reflections, made from the chain when a model first reflects
    /// it (`panorama_blur.rs`).
    pub(crate) blurred: std::sync::OnceLock<crate::panorama_blur::Blurred>,
}

/// How many levels a `width` × `height` chain has, down to 1×1.
pub(crate) fn level_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

impl Mips {
    /// A chain of `region` of an image, not built yet, whose level 0 is `skip` levels
    /// below the region's size, at most [`MAX_SKIP`], held as `format`.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        pipelines: &MipPipelines,
        (region, skip): (Region, u32),
        format: MipFormat,
    ) -> Self {
        let skip = skip.min(MAX_SKIP);
        let (width, height) = (
            (region.width >> skip).max(1),
            (region.height >> skip).max(1),
        );
        let levels = level_count(width, height);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-mip-region"),
            size: REGION_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let values = region.uniform((width, height));
        // Ordered before the submit that first builds the chain.
        queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&values));
        let region_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-mip-region"),
            layout: &pipelines.region_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-mips"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: format.texture_format(),
            // `COPY_SRC` so a test can read back what the passes wrote.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let level = |i: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("jstream-render-mip-level"),
                base_mip_level: i,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let targets: Vec<wgpu::TextureView> = (0..levels).map(level).collect();
        let inputs = targets[..targets.len() - 1]
            .iter()
            .map(|view| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("jstream-render-mip-level"),
                    layout: &pipelines.level_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    }],
                })
            })
            .collect();
        let whole = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-mips"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&whole),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&pipelines.anisotropic),
                },
            ],
        });
        Self {
            bind_group,
            whole: (texture.clone(), whole),
            region,
            skip,
            format,
            region_group,
            targets,
            inputs,
            built: AtomicU64::new(NEVER),
            #[cfg(test)]
            builds: AtomicU64::new(0),
            blurred: std::sync::OnceLock::new(),
        }
    }

    /// The source texels the chain is built from.
    pub(crate) fn region(&self) -> Region {
        self.region
    }

    /// How many levels below the region's size level 0 is.
    pub(crate) fn skip(&self) -> u32 {
        self.skip
    }

    /// What the chain's texels are held as.
    pub(crate) fn format(&self) -> MipFormat {
        self.format
    }

    /// How many times the chain was recorded.
    #[cfg(test)]
    pub(crate) fn builds(&self) -> u64 {
        self.builds.load(Ordering::Relaxed)
    }

    /// The generation of the image the chain was last built from, or `u64::MAX` before
    /// its first build.
    pub(crate) fn generation_built(&self) -> u64 {
        self.built.load(Ordering::Relaxed)
    }

    /// Whether the chain needs building from `image`, which changed since the last
    /// build or was never built, and if so marks it built.
    pub(crate) fn claim(&self, image: &Image) -> bool {
        let generation = image.generation();
        self.built.swap(generation, Ordering::Relaxed) != generation
    }

    /// Records the passes that rebuild the chain from `image`.
    pub(crate) fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &MipPipelines,
        image: &Image,
    ) {
        #[cfg(test)]
        self.builds.fetch_add(1, Ordering::Relaxed);
        let pipelines = pipelines.of(device, self.format);
        let first = match image.alpha() {
            Alpha::Premultiplied => &pipelines.premultiplied,
            Alpha::Straight => &pipelines.straight,
            Alpha::PremultipliedSrgb => &pipelines.srgb,
            Alpha::Opaque => &pipelines.opaque,
        };
        for (i, target) in self.targets.iter().enumerate() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-mip"),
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
            match i.checked_sub(1) {
                None => {
                    pass.set_pipeline(first);
                    pass.set_bind_group(0, image.bind_group(), &[]);
                    pass.set_bind_group(1, &self.region_group, &[]);
                }
                Some(above) => {
                    pass.set_pipeline(&pipelines.next);
                    pass.set_bind_group(0, &self.inputs[above], &[]);
                }
            }
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Region, level_count};

    #[test]
    fn a_region_in_the_extent_maps_onto_the_texels() {
        let crop = Region {
            x: 10,
            y: 5,
            width: 20,
            height: 10,
        };
        // Same size: unchanged.
        assert_eq!(crop.in_texels((100, 50), (100, 50)), crop);
        // Drawn at twice the extent: every edge doubles.
        assert_eq!(
            crop.in_texels((100, 50), (200, 100)),
            Region {
                x: 20,
                y: 10,
                width: 40,
                height: 20
            }
        );
        // At 1.5 times, widened outwards to whole texels.
        assert_eq!(
            Region {
                x: 1,
                y: 1,
                width: 1,
                height: 1
            }
            .in_texels((3, 3), (4, 4)),
            Region {
                x: 1,
                y: 1,
                width: 2,
                height: 2
            }
        );
        // Never past the texture.
        assert_eq!(
            Region {
                x: 99,
                y: 49,
                width: 1,
                height: 1
            }
            .in_texels((100, 50), (150, 75)),
            Region {
                x: 148,
                y: 73,
                width: 2,
                height: 2
            }
        );
    }

    #[test]
    fn a_chain_goes_down_to_one_texel() {
        assert_eq!(level_count(1, 1), 1);
        assert_eq!(level_count(2, 1), 2);
        assert_eq!(level_count(64, 64), 7);
        assert_eq!(level_count(65, 3), 7);
        assert_eq!(level_count(1920, 1080), 11);
    }
}
