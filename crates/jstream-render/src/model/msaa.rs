//! Multisampled anti-aliasing of a model's layer (ADR-0242): the samples a model is drawn
//! with, the multisampled targets its pass draws into before they resolve into its
//! layer, and the pass that resolves its surface buffer's three layers.
//!
//! The colour resolves in the pass itself, the samples averaged by the GPU into the
//! layer, which is premultiplied linear light, so an edge's texel holds the model's
//! share of it with that share as its alpha, and the layer's filters (bloom among them)
//! run on the smoothed picture. The surface buffer can't be averaged: a normal or a
//! depth half one surface and half another is neither, so [`SurfaceResolve`] keeps one
//! sample of each texel.

use crate::gpu::Gpu;
use crate::image::{LAYER_FORMAT, surface_formats};

use super::DEPTH_FORMAT;

/// The sample counts a model may be drawn with, as `RenderFeatures::model_antialiasing`
/// names them, most first: 1 draws it without anti-aliasing.
const COUNTS: [u32; 4] = [8, 4, 2, 1];

/// The targets of the sizes and counts used last that are kept: as the depth targets
/// are, four, since models drawn with fewer pixels than their canvas (ADR-0197), or
/// over a part of it in a few sizes (ADR-0251), alternate with one drawn at the
/// canvas's size.
const KEPT: usize = 4;

/// The most samples no more than `asked` that this device draws a model's layer and its
/// depth with, and resolves: 1 when `asked` is 1 or less. A count the device can't draw
/// steps down to the next it can, so a setting made on one machine draws on another.
pub(super) fn supported(gpu: &Gpu, asked: u32) -> u32 {
    // Without the adapter's own format features a device takes only the counts every
    // WebGPU device takes: 1 and 4.
    let specific = gpu
        .device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let takes = |count: u32| {
        if count == 1 {
            return true;
        }
        if !specific {
            return count == 4;
        }
        let colour = gpu.adapter.get_texture_format_features(LAYER_FORMAT).flags;
        let depth = gpu.adapter.get_texture_format_features(DEPTH_FORMAT).flags;
        colour.sample_count_supported(count)
            && colour.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
            && depth.sample_count_supported(count)
    };
    COUNTS
        .into_iter()
        .filter(|&count| count <= asked.max(1))
        .find(|&count| takes(count))
        .unwrap_or(1)
}

/// The multisampled targets of one size and sample count.
#[derive(Clone)]
pub(super) struct Drawn {
    /// The layer's colour, resolved into the layer by the pass.
    pub colour: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    /// The surface buffer's three, when a draw had one, and the bind group that reads
    /// them into [`SurfaceResolve`].
    pub surface: Option<([wgpu::TextureView; 3], wgpu::BindGroup)>,
}

/// The multisampled targets of the sizes and counts drawn last.
#[derive(Default)]
pub(super) struct Targets {
    kept: Vec<Set>,
}

/// One size and count's targets, with the ticks ([`Targets::trim`]) they were last
/// drawn with, and their surface buffer's.
struct Set {
    size: (u32, u32),
    samples: u32,
    drawn: Drawn,
    used: u64,
    surface_used: u64,
    /// The bytes a texel of each sample of its surface buffer's three takes, in their
    /// formats on this device ([`surface_formats`]).
    surface_texel: u64,
}

impl Targets {
    /// The targets of `size` and `samples`, with a surface buffer's when `surface`: the
    /// ones kept, else made, the latest used kept first. `now` is the compositor's tick,
    /// which [`Self::trim`] lets idle targets go by.
    pub(super) fn get(
        &mut self,
        gpu: &Gpu,
        (size, samples): ((u32, u32), u32),
        surface: Option<&SurfaceResolve>,
        now: u64,
    ) -> Drawn {
        let at = self
            .kept
            .iter()
            .position(|set| (set.size, set.samples) == (size, samples));
        match at {
            Some(at) => self.kept[..=at].rotate_right(1),
            None => {
                let drawn = Drawn {
                    colour: target(
                        gpu,
                        "jstream-render-model-msaa",
                        size,
                        samples,
                        LAYER_FORMAT,
                    ),
                    depth: target(
                        gpu,
                        "jstream-render-model-msaa-depth",
                        size,
                        samples,
                        DEPTH_FORMAT,
                    ),
                    surface: None,
                };
                self.kept.truncate(KEPT - 1);
                self.kept.insert(
                    0,
                    Set {
                        size,
                        samples,
                        drawn,
                        used: now,
                        surface_used: now,
                        surface_texel: surface_formats(gpu)
                            .iter()
                            .map(|&format| super::texel_bytes(format))
                            .sum(),
                    },
                );
            }
        }
        let set = &mut self.kept[0];
        set.used = now;
        if let Some(resolve) = surface {
            set.surface_used = now;
            if set.drawn.surface.is_none() {
                let views = std::array::from_fn(|n| {
                    target(
                        gpu,
                        "jstream-render-model-msaa-surface",
                        size,
                        samples,
                        surface_formats(gpu)[n],
                    )
                });
                let bind = resolve.bind(gpu, &views);
                set.drawn.surface = Some((views, bind));
            }
        }
        set.drawn.clone()
    }

    /// Lets go of the targets no draw has used for more than `idle` ticks before `now`,
    /// and of a surface buffer's (a scene whose screen-space reflections were turned
    /// off) the same way, so turning anti-aliasing down or a pass off frees its memory
    /// within a bounded time. Targets of a count other than `samples`, the one set as the
    /// tick ends, go at once: only that count draws again.
    pub(super) fn trim(&mut self, now: u64, idle: u64, samples: u32) {
        let fresh = |used: u64| now.saturating_sub(used) <= idle;
        self.kept
            .retain(|set| set.samples == samples && fresh(set.used));
        for set in &mut self.kept {
            if !fresh(set.surface_used) {
                set.drawn.surface = None;
            }
        }
    }

    /// How many sets of targets are kept, and how many of them hold a surface
    /// buffer's, for tests.
    #[cfg(test)]
    pub(super) fn held(&self) -> (usize, usize) {
        let surfaces = self
            .kept
            .iter()
            .filter(|set| set.drawn.surface.is_some())
            .count();
        (self.kept.len(), surfaces)
    }

    /// The bytes the kept targets hold, for tests and the GPU memory log.
    pub(super) fn held_bytes(&self) -> u64 {
        self.kept
            .iter()
            .map(|set| {
                let texels = u64::from(set.size.0) * u64::from(set.size.1) * u64::from(set.samples);
                let surface = if set.drawn.surface.is_some() {
                    set.surface_texel
                } else {
                    0
                };
                texels
                    * (super::texel_bytes(LAYER_FORMAT)
                        + surface
                        + super::texel_bytes(DEPTH_FORMAT))
            })
            .sum()
    }
}

/// One multisampled attachment.
fn target(
    gpu: &Gpu,
    label: &str,
    (width, height): (u32, u32),
    samples: u32,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        // The depth too is read, for a model's view depth (`ModelRuntime::record_view_depth`),
        // and copied, for a faded model of a shared pass (ADR-0303).
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The pass of `surface_resolve.wgsl`: a multisampled surface buffer into its three
/// layers, each texel the nearest of its samples.
pub(super) struct SurfaceResolve {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl SurfaceResolve {
    pub(super) fn new(gpu: &Gpu) -> Self {
        const SOURCE: &str = include_str!("surface_resolve.wgsl");
        let device = &gpu.device;
        let entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: true,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-surface-resolve"),
            entries: &[entry(0), entry(1), entry(2)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-model-surface-resolve"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-model-surface-resolve"),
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
            label: Some("jstream-render-model-surface-resolve"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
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
        Self { layout, pipeline }
    }

    fn bind(&self, gpu: &Gpu, views: &[wgpu::TextureView; 3]) -> wgpu::BindGroup {
        let entry = |binding: u32| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(&views[binding as usize]),
        };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-surface-resolve"),
            layout: &self.layout,
            entries: &[entry(0), entry(1), entry(2)],
        })
    }

    /// Records the resolve of `bind`'s multisampled surface into `layers`, every texel
    /// of them replaced.
    pub(super) fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        bind: &wgpu::BindGroup,
        layers: [&wgpu::TextureView; 3],
    ) {
        let attachment = |view| {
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
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-surface-resolve"),
            color_attachments: &[
                attachment(layers[0]),
                attachment(layers[1]),
                attachment(layers[2]),
            ],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The pass of `msaa_seed.wgsl`, one pipeline a sample count: what a shared scene pass
/// draws over copied into every sample of its multisampled colour (ADR-0264).
pub(super) struct Seed {
    layout: wgpu::BindGroupLayout,
    shader: wgpu::ShaderModule,
    pipelines: Vec<(u32, wgpu::RenderPipeline)>,
}

const SEED_SOURCE: &str = include_str!("msaa_seed.wgsl");

impl Seed {
    pub(super) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-msaa-seed"),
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
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-model-msaa-seed"),
            source: wgpu::ShaderSource::Wgsl(SEED_SOURCE.into()),
        });
        Self {
            layout,
            shader,
            pipelines: Vec::new(),
        }
    }

    fn pipeline(&mut self, gpu: &Gpu, samples: u32) -> &wgpu::RenderPipeline {
        let at = match self.pipelines.iter().position(|(n, _)| *n == samples) {
            Some(at) => at,
            None => {
                let device = &gpu.device;
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("jstream-render-model-msaa-seed"),
                        bind_group_layouts: &[Some(&self.layout)],
                        immediate_size: 0,
                    });
                let desc = wgpu::RenderPipelineDescriptor {
                    label: Some("jstream-render-model-msaa-seed"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.shader,
                        entry_point: Some("vs"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.shader,
                        entry_point: Some("fs"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: LAYER_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                };
                let made = gpu.built.render(device, SEED_SOURCE, &samples, &desc);
                self.pipelines.push((samples, made));
                self.pipelines.len() - 1
            }
        };
        &self.pipelines[at].1
    }

    /// Records the copy of `under`, a single-sampled layer, into every sample of
    /// `colour`, a multisampled target of its size drawn with `samples`.
    pub(super) fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        under: &wgpu::TextureView,
        (colour, samples): (&wgpu::TextureView, u32),
    ) {
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-msaa-seed"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(under),
            }],
        });
        let pipeline = self.pipeline(gpu, samples);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-msaa-seed"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: colour,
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Records the resolve of a shared pass's multisampled colour into `target`, a
/// single-sampled layer of its size: a pass that draws nothing, its colour's samples
/// averaged into `target` as it ends (ADR-0264).
pub(super) fn record_colour_resolve(
    encoder: &mut wgpu::CommandEncoder,
    colour: &wgpu::TextureView,
    target: &wgpu::TextureView,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("jstream-render-model-msaa-resolve"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: colour,
            depth_slice: None,
            resolve_target: Some(target),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Discard,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}
