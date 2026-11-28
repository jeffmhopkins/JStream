//! Post-process anti-aliasing of a 3D scene's models (ADR-0265): a full-screen pass over
//! the picture once the models are drawn, alone or after multisampling, which finds edges
//! by contrast and blends across them.
//!
//! A pass reads its picture from a scratch target of its size and writes the result into
//! the picture's own layer, so the layer stays the one the scene places. A caller that
//! resolves a multisampled colour resolves it into [`Smoothing::scratch`] directly;
//! otherwise [`Smoothing::record_in_place`] copies the layer there first.

use crate::gpu::Gpu;
use crate::image::LAYER_FORMAT;

const FXAA: &str = include_str!("fxaa.wgsl");

/// How a 3D scene's models are smoothed after they are drawn (ADR-0265).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PostAntialiasing {
    /// No pass: the models' edges are as their samples left them.
    #[default]
    Off,
    /// Fast approximate anti-aliasing: one pass, a few texel reads where there is an edge.
    Fxaa,
}

/// The scratch target of one size and the bind group that reads it.
struct Scratch {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

/// The post-process passes, and the scratch target of the size drawn last.
pub(super) struct Smoothing {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    fxaa: Option<wgpu::RenderPipeline>,
    scratch: Option<Scratch>,
}

impl Smoothing {
    pub(super) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-smooth"),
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
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-model-smooth"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            layout,
            sampler,
            fxaa: None,
            scratch: None,
        }
    }

    fn fxaa(&mut self, gpu: &Gpu) -> &wgpu::RenderPipeline {
        let layout = &self.layout;
        self.fxaa.get_or_insert_with(|| {
            let device = &gpu.device;
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("jstream-render-model-fxaa"),
                source: wgpu::ShaderSource::Wgsl(FXAA.into()),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("jstream-render-model-fxaa"),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            let desc = wgpu::RenderPipelineDescriptor {
                label: Some("jstream-render-model-fxaa"),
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
                    targets: &[Some(wgpu::ColorTargetState {
                        format: LAYER_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            };
            gpu.built.render(device, FXAA, &"fxaa", &desc)
        })
    }

    /// The scratch target of `size`, made when the last was another size.
    pub(super) fn scratch(&mut self, gpu: &Gpu, size: (u32, u32)) -> &wgpu::TextureView {
        if self.scratch.as_ref().is_none_or(|kept| kept.size != size) {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("jstream-render-model-smooth-scratch"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LAYER_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("jstream-render-model-smooth-scratch"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.scratch = Some(Scratch {
                size,
                texture,
                view,
                bind,
            });
        }
        &self.scratch.as_ref().expect("just made").view
    }

    /// Records `mode`'s pass from the scratch target, which holds the picture, into
    /// `target`, a layer of its size whose every texel it replaces. Nothing for
    /// [`PostAntialiasing::Off`].
    pub(super) fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        mode: PostAntialiasing,
        target: &wgpu::TextureView,
    ) {
        if mode == PostAntialiasing::Off {
            return;
        }
        self.fxaa(gpu);
        let (Some(pipeline), Some(scratch)) = (&self.fxaa, &self.scratch) else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-fxaa"),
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &scratch.bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Records `mode`'s pass over `layer` in place: the layer copied into the scratch
    /// target, then the pass from there back into it.
    pub(super) fn record_in_place(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        mode: PostAntialiasing,
        (layer, view): (&wgpu::Texture, &wgpu::TextureView),
    ) {
        if mode == PostAntialiasing::Off {
            return;
        }
        let size = (layer.width(), layer.height());
        self.scratch(gpu, size);
        let scratch = &self.scratch.as_ref().expect("just made").texture;
        encoder.copy_texture_to_texture(
            layer.as_image_copy(),
            scratch.as_image_copy(),
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        self.record(gpu, encoder, mode, view);
    }
}
