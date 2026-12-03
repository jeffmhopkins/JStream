//! Post-process anti-aliasing of a 3D scene's models: a full-screen pass over
//! the picture once the models are drawn, alone or after multisampling, which finds edges
//! by contrast and blends across them.
//!
//! A pass reads its picture from a scratch target of its size and writes the result into
//! the picture's own layer, so the layer stays the one the scene places. A caller that
//! resolves a multisampled colour resolves it into [`Smoothing::scratch`] directly;
//! otherwise [`Smoothing::record_in_place`] copies the layer there first.
//!
//! The *temporal* pass instead draws the shared pass at one sample, its clip transform
//! moved by the frame's Halton (2, 3) offset, with its depth prepass writing each texel's
//! screen motion. `taa.wgsl` then blends the picture into the target's history (two
//! pictures read and written in turn, for at most 4 targets) along that motion, clipped
//! to the neighbourhood's colours. A texel that moved less than a pixel keeps at least
//! 98 % of its history, and a history's first frames are their running mean, so a still
//! scene settles rather than shimmering. A non-finite texel reads as nothing, so it can't
//! turn the history to NaN. A model new to its target keeps no history at its texels that
//! frame, and a target not drawn on the tick before starts its history again. A model's
//! own layer, a mirror and a probe's faces are never temporal.

use crate::gpu::Gpu;
use crate::image::LAYER_FORMAT;

const FXAA: &str = include_str!("fxaa.wgsl");
const TAA: &str = include_str!("taa.wgsl");

/// How many targets keep a temporal history at once: the program's scene and a
/// few others drawn in the same frames.
const HISTORIES: usize = 4;

/// The most frames a history counts (`History::frames`): past it the weight it is
/// blended with is the one the pass asks for.
const FRAMES_HELD: u32 = 1024;

/// What the motion buffer is cleared to where no model draws (`NO_MOTION` in
/// `taa.wgsl`).
pub(super) const NO_MOTION: f64 = 60000.0;

/// How a 3D scene's models are smoothed after they are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PostAntialiasing {
    /// No pass: the models' edges are as their samples left them.
    #[default]
    Off,
    /// Fast approximate anti-aliasing: one pass, a few texel reads where there is an edge.
    Fxaa,
    /// Temporal anti-aliasing: the shared scene pass drawn with one sample,
    /// its samples moved by a sub-pixel offset each frame, blended into a history of the
    /// frames before at `history` (0 to 1) along each texel's motion. A model's own layer
    /// is not, and keeps its samples.
    Temporal {
        /// How much of the picture is the history, a percentage: more is smoother and
        /// ghosts more behind fast motion.
        history: u8,
    },
}

impl PostAntialiasing {
    /// Whether this is [`Self::Temporal`].
    pub fn is_temporal(self) -> bool {
        matches!(self, Self::Temporal { .. })
    }
}

/// The sub-pixel offset of a temporal pass's `tick`th frame, in pixels: the Halton (2, 3)
/// sequence's first eight points about the texel's centre.
pub(super) fn jitter(tick: u64) -> [f32; 2] {
    let halton = |mut index: u64, base: u64| {
        let (mut f, mut r) = (1.0f64, 0.0f64);
        while index > 0 {
            f /= base as f64;
            r += f * (index % base) as f64;
            index /= base;
        }
        r
    };
    let n = tick % 8 + 1;
    [(halton(n, 2) - 0.5) as f32, (halton(n, 3) - 0.5) as f32]
}

/// A target's temporal history: two pictures of its size, read and written in turn.
struct History {
    size: (u32, u32),
    views: [wgpu::TextureView; 2],
    /// Which of `views` holds the history; the other is written.
    held: usize,
    /// The history holds a frame.
    filled: bool,
    /// The target's pass that frame was drawn on: a history whose target's pass count
    /// moved on by more than one (a pass that drew nothing, or the target not drawn,
    /// or the temporal pass off, on the compositor tick before) starts again.
    tick: u64,
    /// The frames blended into it since it started again, so its first frames are
    /// their running mean rather than mostly the first.
    frames: u32,
    used: u64,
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
    /// The temporal pass's layout, pipeline and parameters.
    taa: Option<(wgpu::BindGroupLayout, wgpu::RenderPipeline, wgpu::Buffer)>,
    /// The motion buffer of the size drawn last (`Rg16Float`).
    velocity: Option<((u32, u32), wgpu::TextureView)>,
    histories: Vec<(u64, History)>,
    /// Counts the temporal passes drawn, for which history was used last.
    drawn: u64,
    /// The tick [`Self::trim`] last gave, and the ticks the scratch target and the
    /// temporal pass's targets were last used at, to let them go once idle.
    now: u64,
    scratch_used: u64,
    temporal_used: u64,
    /// How many temporal passes started their history again, for tests.
    #[cfg(test)]
    pub(super) restarts: u64,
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
            taa: None,
            velocity: None,
            histories: Vec::new(),
            drawn: 0,
            now: 0,
            scratch_used: 0,
            temporal_used: 0,
            #[cfg(test)]
            restarts: 0,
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
        self.scratch_used = self.now;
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
        if mode != PostAntialiasing::Fxaa {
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
        if mode != PostAntialiasing::Fxaa {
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

    /// The motion buffer of `size`, made when the last was another size, and
    /// recorded cleared to "no model here".
    pub(super) fn velocity(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32),
    ) -> wgpu::TextureView {
        self.temporal_used = self.now;
        if self.velocity.as_ref().is_none_or(|(kept, _)| *kept != size) {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("jstream-render-model-velocity"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: super::VELOCITY_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.velocity = Some((size, view));
        }
        let view = self.velocity.as_ref().expect("just made").1.clone();
        let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("jstream-render-model-velocity-clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: NO_MOTION,
                        g: NO_MOTION,
                        b: 0.0,
                        a: 0.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        view
    }

    fn taa(&mut self, gpu: &Gpu) {
        if self.taa.is_some() {
            return;
        }
        let device = &gpu.device;
        let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jstream-render-model-taa"),
            entries: &[
                texture(0),
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-model-taa"),
            source: wgpu::ShaderSource::Wgsl(TAA.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-model-taa"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let target = Some(wgpu::ColorTargetState {
            format: LAYER_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        });
        let desc = wgpu::RenderPipelineDescriptor {
            label: Some("jstream-render-model-taa"),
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
                targets: &[target.clone(), target],
            }),
            multiview_mask: None,
            cache: None,
        };
        let pipeline = gpu.built.render(device, TAA, &"taa", &desc);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("jstream-render-model-taa"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.taa = Some((layout, pipeline, params));
    }

    /// The history kept under `key` for a target of `size`, made (empty) when there is
    /// none of that size; the one used longest ago makes way past [`HISTORIES`].
    fn history(&mut self, gpu: &Gpu, key: u64, size: (u32, u32)) -> usize {
        self.drawn += 1;
        if let Some(at) = self
            .histories
            .iter()
            .position(|(k, kept)| *k == key && kept.size == size)
        {
            self.histories[at].1.used = self.drawn;
            return at;
        }
        self.histories.retain(|(k, _)| *k != key);
        if self.histories.len() >= HISTORIES
            && let Some(oldest) = self
                .histories
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, kept))| kept.used)
                .map(|(at, _)| at)
        {
            self.histories.swap_remove(oldest);
        }
        let view = || {
            gpu.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("jstream-render-model-taa-history"),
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
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        self.histories.push((
            key,
            History {
                size,
                views: [view(), view()],
                held: 0,
                filled: false,
                tick: 0,
                frames: 0,
                used: self.drawn,
            },
        ));
        self.histories.len() - 1
    }

    /// Lets go of every temporal history and the motion buffer, when the temporal pass
    /// is turned off.
    fn drop_temporal(&mut self) {
        self.histories.clear();
        self.velocity = None;
    }

    /// Advances the tick to `now`, and lets go of the scratch target and the temporal
    /// pass's motion buffer and histories once no draw has used them for more than
    /// `idle` ticks, as the model runtime's own targets go.
    pub(super) fn trim(&mut self, now: u64, idle: u64) {
        self.now = now;
        if now.saturating_sub(self.scratch_used) > idle {
            self.scratch = None;
        }
        if now.saturating_sub(self.temporal_used) > idle {
            self.drop_temporal();
        }
    }

    /// The bytes of the targets kept, for tests and the GPU memory log.
    pub(super) fn held_bytes(&self) -> u64 {
        let bytes = |(w, h): (u32, u32), texel: u64| u64::from(w) * u64::from(h) * texel;
        self.scratch.as_ref().map_or(0, |kept| bytes(kept.size, 8))
            + self
                .velocity
                .as_ref()
                .map_or(0, |(size, _)| bytes(*size, 4))
            + self
                .histories
                .iter()
                .map(|(_, history)| 2 * bytes(history.size, 8))
                .sum::<u64>()
    }

    /// Records the temporal pass over `layer`: the layer copied into the
    /// scratch target, then blended with the history kept under `key` along `velocity`
    /// back into the layer and into the history's other picture, which then holds it.
    /// `history` is the history's weight, 0 to 1, and `tick` the target's pass count.
    /// Called under the submit lock, since it writes the pass's parameters.
    pub(super) fn record_temporal(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        (layer, view): (&wgpu::Texture, &wgpu::TextureView),
        (velocity, (key, tick), history): (&wgpu::TextureView, (u64, u64), f32),
    ) {
        let size = (layer.width(), layer.height());
        self.taa(gpu);
        self.scratch(gpu, size);
        let at = self.history(gpu, key, size);
        let scratch = self.scratch.as_ref().expect("just made");
        encoder.copy_texture_to_texture(
            layer.as_image_copy(),
            scratch.texture.as_image_copy(),
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        let (layout, pipeline, params) = self.taa.as_ref().expect("just made");
        let kept = &self.histories[at].1;
        let restart = !(kept.filled && kept.tick + 1 == tick);
        let reset = if !restart {
            0.0f32
        } else {
            #[cfg(test)]
            {
                self.restarts += 1;
            }
            1.0
        };
        let frames = if restart { 0 } else { kept.frames };
        #[allow(
            clippy::cast_precision_loss,
            reason = "frames is capped at FRAMES_HELD"
        )]
        let values = [history.clamp(0.0, 1.0), reset, frames as f32, 0.0];
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        gpu.queue.write_buffer(params, 0, &bytes);
        let (read, write) = (&kept.views[kept.held], &kept.views[1 - kept.held]);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-model-taa"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&scratch.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(velocity),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(read),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params.as_entire_binding(),
                },
            ],
        });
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
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-model-taa"),
                color_attachments: &[attachment(view), attachment(write)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let kept = &mut self.histories[at].1;
        kept.held = 1 - kept.held;
        kept.filled = true;
        kept.frames = if restart {
            1
        } else {
            (kept.frames + 1).min(FRAMES_HELD)
        };
        kept.tick = tick;
    }
}
