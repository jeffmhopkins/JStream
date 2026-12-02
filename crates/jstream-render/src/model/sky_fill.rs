//! A scene's sky backdrop drawn inside its shared pass (#1989), `sky_fill.wgsl`: one
//! pipeline a sample count and attachment set, over the opaque models' depth.

use super::{DEPTH_FORMAT, LAYER_FORMAT};
use crate::gpu::Gpu;
use crate::image::surface_formats;

const SOURCE: &str = include_str!("sky_fill.wgsl");

/// The sky fill's layout, shader and pipelines, made as a pass first needs them.
pub(super) struct SkyFill {
    layout: wgpu::BindGroupLayout,
    shader: wgpu::ShaderModule,
    /// By sample count, and whether the pass has a surface buffer's three targets.
    pipelines: Vec<((u32, bool), wgpu::RenderPipeline)>,
}

impl SkyFill {
    pub(super) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-sky-fill"),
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
            label: Some("jstream-render-model-sky-fill"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        Self {
            layout,
            shader,
            pipelines: Vec::new(),
        }
    }

    /// The pipeline for a pass of `samples` with or without a surface buffer, made now
    /// if no pass has needed it yet.
    pub(super) fn pipeline(&mut self, gpu: &Gpu, key: (u32, bool)) -> usize {
        if let Some(at) = self.pipelines.iter().position(|(kept, _)| *kept == key) {
            return at;
        }
        let device = &gpu.device;
        let (samples, surface) = key;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-model-sky-fill"),
            bind_group_layouts: &[Some(&self.layout)],
            immediate_size: 0,
        });
        // Source-over the pass's clear, as the sky's layer was placed over its scene's.
        let colour = Some(wgpu::ColorTargetState {
            format: LAYER_FORMAT,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        });
        // The surface buffer holds no surface where the sky shows. Its layers are in
        // their own formats (ADR-0311).
        let [first, second, third] = surface_formats(gpu).map(|format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::empty(),
            })
        });
        let targets = [colour, first, second, third];
        let desc = wgpu::RenderPipelineDescriptor {
            label: Some("jstream-render-model-sky-fill"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: if surface { &targets[..] } else { &targets[..1] },
            }),
            multiview_mask: None,
            cache: None,
        };
        let made = gpu.built.render(device, SOURCE, &key, &desc);
        self.pipelines.push((key, made));
        self.pipelines.len() - 1
    }

    /// Records the sky `layer`, a single-sampled layer of the pass's size, drawn with
    /// the pipeline [`Self::pipeline`] gave as `at`, into `pass`.
    pub(super) fn record(
        &self,
        gpu: &Gpu,
        pass: &mut wgpu::RenderPass<'_>,
        at: usize,
        layer: &wgpu::TextureView,
    ) {
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-sky-fill"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(layer),
            }],
        });
        pass.set_pipeline(&self.pipelines[at].1);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
