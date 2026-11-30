//! A model's view depth from the depth its layer's pass tested (ADR-0143 decision 4):
//! one full-screen pass after the layer's, in its encoder, instead of drawing the
//! model's geometry a second time ([`super::ModelRuntime::draw_depth`]).

use crate::gpu::Gpu;
use crate::image::DEPTH_LAYER_FORMAT;

const SOURCE: &str = include_str!("depth_resolve.wgsl");

/// The pass's pipelines and layouts, for a single-sampled depth and a multisampled one.
pub(super) struct DepthResolve {
    single: (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    multi: (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    /// Keeps the nearer of the scene depth and what `target` already holds (ADR-0263).
    max: (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    /// A shared pass's multisampled scene depth into the single-sampled one the cards
    /// test (`fs_scene`, ADR-0264), with the multisampled layout.
    scene: wgpu::RenderPipeline,
    /// `fs_single_behind` and `fs_multi_behind`: the view depth of a model drawn behind
    /// other models' depth (ADR-0291), with that depth at binding 2.
    single_behind: (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    multi_behind: (wgpu::BindGroupLayout, wgpu::RenderPipeline),
    /// `fs_seed`'s layout, and its pipelines by the samples of the depth they write.
    seed_layout: wgpu::BindGroupLayout,
    seeds: Vec<(u32, wgpu::RenderPipeline)>,
}

/// A layout entry for `fs_*_behind`'s and `fs_seed`'s `behind`, a view depth layer.
fn behind_entry() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: 2,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

impl DepthResolve {
    pub(super) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-model-depth-resolve"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let near_w = [("NEAR_W", f64::from(jstream_protocol::NEAR_W))];
        let made = |multisampled: bool| {
            let binding = u32::from(multisampled);
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("jstream-render-model-depth-resolve"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                }],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("jstream-render-model-depth-resolve"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let options = wgpu::PipelineCompilationOptions {
                constants: &near_w,
                ..Default::default()
            };
            let desc = wgpu::RenderPipelineDescriptor {
                label: Some(if multisampled {
                    "jstream-render-model-depth-resolve-multi"
                } else {
                    "jstream-render-model-depth-resolve"
                }),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: options.clone(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if multisampled {
                        "fs_multi"
                    } else {
                        "fs_single"
                    }),
                    compilation_options: options,
                    targets: &[Some(wgpu::ColorTargetState {
                        format: DEPTH_LAYER_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            };
            let pipeline = gpu.built.render(device, SOURCE, &multisampled, &desc);
            (layout, pipeline)
        };
        let max = {
            let (layout, _) = made(false);
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("jstream-render-scene-depth-max"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let options = wgpu::PipelineCompilationOptions {
                constants: &near_w,
                ..Default::default()
            };
            let desc = wgpu::RenderPipelineDescriptor {
                label: Some("jstream-render-scene-depth-max"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: options.clone(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_single"),
                    compilation_options: options,
                    targets: &[Some(wgpu::ColorTargetState {
                        format: DEPTH_LAYER_FORMAT,
                        // Nearer is the larger 1/w. Max keeps a card the scene depth
                        // doesn't hold, and a model nearer than that card.
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Max,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Max,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            };
            let pipeline = gpu.built.render(device, SOURCE, &"max", &desc);
            (layout, pipeline)
        };
        let multi = made(true);
        let scene = {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("jstream-render-scene-depth-resolve"),
                bind_group_layouts: &[Some(&multi.0)],
                immediate_size: 0,
            });
            let options = wgpu::PipelineCompilationOptions {
                constants: &near_w,
                ..Default::default()
            };
            let desc = wgpu::RenderPipelineDescriptor {
                label: Some("jstream-render-scene-depth-resolve"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: options.clone(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::blend::SCENE_DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_scene"),
                    compilation_options: options,
                    targets: &[],
                }),
                multiview_mask: None,
                cache: None,
            };
            gpu.built.render(device, SOURCE, &"scene", &desc)
        };
        let behind = |multisampled: bool| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("jstream-render-model-depth-resolve-behind"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: u32::from(multisampled),
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled,
                        },
                        count: None,
                    },
                    behind_entry(),
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("jstream-render-model-depth-resolve-behind"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let options = wgpu::PipelineCompilationOptions {
                constants: &near_w,
                ..Default::default()
            };
            let desc = wgpu::RenderPipelineDescriptor {
                label: Some("jstream-render-model-depth-resolve-behind"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: options.clone(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if multisampled {
                        "fs_multi_behind"
                    } else {
                        "fs_single_behind"
                    }),
                    compilation_options: options,
                    targets: &[Some(wgpu::ColorTargetState {
                        format: DEPTH_LAYER_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            };
            let pipeline = gpu
                .built
                .render(device, SOURCE, &("behind", multisampled), &desc);
            (layout, pipeline)
        };
        let seed_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-depth-seed"),
            entries: &[behind_entry()],
        });
        Self {
            single: made(false),
            multi,
            max,
            scene,
            single_behind: behind(false),
            multi_behind: behind(true),
            seed_layout,
            seeds: Vec::new(),
        }
    }

    /// Records the pass that writes `behind`, the view depth of the models a model's
    /// layer goes behind (ADR-0291), into every sample of `depth`, that layer's depth of
    /// `samples` samples and `behind`'s size, before the model is drawn into it: only
    /// over `reach`, the texels the model can reach, when that is known; the rest is
    /// cleared.
    pub(super) fn record_seed(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        behind: &wgpu::TextureView,
        (depth, samples): (&wgpu::TextureView, u32),
        reach: Option<super::Region>,
    ) {
        let at = match self.seeds.iter().position(|(n, _)| *n == samples) {
            Some(at) => at,
            None => {
                let device = &gpu.device;
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("jstream-render-model-depth-seed"),
                    source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
                });
                let near_w = [("NEAR_W", f64::from(jstream_protocol::NEAR_W))];
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("jstream-render-model-depth-seed"),
                        bind_group_layouts: &[Some(&self.seed_layout)],
                        immediate_size: 0,
                    });
                let options = wgpu::PipelineCompilationOptions {
                    constants: &near_w,
                    ..Default::default()
                };
                let desc = wgpu::RenderPipelineDescriptor {
                    label: Some("jstream-render-model-depth-seed"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs"),
                        compilation_options: options.clone(),
                        buffers: &[],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: super::DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_seed"),
                        compilation_options: options,
                        targets: &[],
                    }),
                    multiview_mask: None,
                    cache: None,
                };
                let pipeline = gpu.built.render(device, SOURCE, &("seed", samples), &desc);
                self.seeds.push((samples, pipeline));
                self.seeds.len() - 1
            }
        };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-depth-seed"),
            layout: &self.seed_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(behind),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-depth-seed"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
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
        if let Some(reach) = reach {
            if reach.width == 0 || reach.height == 0 {
                return;
            }
            pass.set_scissor_rect(reach.x, reach.y, reach.width, reach.height);
        }
        if let Some((_, pipeline)) = self.seeds.get(at) {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Records the pass that replaces every texel of `target`, a depth layer of the
    /// tested depth's size, with the view depth `depth` (sampled `samples` times) holds.
    /// With `behind`, the depth was seeded from it ([`Self::record_seed`]), and a sample
    /// still at the seed is not the model's (ADR-0291).
    pub(super) fn record(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        (depth, samples): (&wgpu::TextureView, u32),
        behind: Option<&wgpu::TextureView>,
        target: &wgpu::TextureView,
    ) {
        let multisampled = samples > 1;
        let (layout, pipeline) = match (behind, multisampled) {
            (Some(_), true) => &self.multi_behind,
            (Some(_), false) => &self.single_behind,
            (None, true) => &self.multi,
            (None, false) => &self.single,
        };
        let depth_entry = wgpu::BindGroupEntry {
            binding: u32::from(multisampled),
            resource: wgpu::BindingResource::TextureView(depth),
        };
        let entries = match behind {
            Some(behind) => vec![
                depth_entry,
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(behind),
                },
            ],
            None => vec![depth_entry],
        };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-depth-resolve"),
            layout,
            entries: &entries,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-depth-resolve"),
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
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Max-blends `depth`, a single-sampled scene depth, into `target` as `1 / w`.
    /// A texel already nearer in `target` stays. `depth` of 0 (the far clear) writes 0
    /// and loses to anything drawn.
    pub(super) fn record_max(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let (layout, pipeline) = &self.max;
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-scene-depth-max"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-scene-depth-max"),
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Records the pass that replaces every texel of `target`, a single-sampled scene
    /// depth, with the farthest sample of `depth`, the multisampled one a shared pass
    /// tested, of the same size (ADR-0264).
    pub(super) fn record_scene(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-scene-depth-resolve"),
            layout: &self.multi.0,
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-scene-depth-resolve"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target,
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
        pass.set_pipeline(&self.scene);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
