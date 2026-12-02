//! A 3D scene's ground (ADR-0308): a level plane under the scene, infinitely wide, with
//! one of a few procedural surfaces, drawn through the scene's camera into a layer the
//! scene places over its sky and under every item.
//!
//! Each canvas pixel's ray from the camera meets the plane, and `ground.wgsl` works the
//! surface out from where on the plane it is, so nothing is stored and the ground costs
//! one full-canvas pass at any size. It is shaded as a scene-lit model is: by the scene's
//! lights, with the shadow maps they cast, and by its environment light's sky. Far away
//! it hazes into the sky behind it and fades out. The pipeline is built the first time a
//! ground draws, so a compositor that never draws one pays nothing for it.

use crate::error::RenderError;
use crate::gpu::Gpu;
use crate::image::{DEPTH_LAYER_FORMAT, Image, LAYER_FORMAT, Owner};
use crate::model::{
    Environment, MAX_SCENE_LIGHTS, MAX_SHADOW_MAPS, SceneLight, SceneLighting, ShadowMap,
    environment_values, shadow_view,
};
use crate::scene::Color;
use jstream_protocol::{Canvas, SceneCamera};
use std::sync::Weak;
use std::sync::atomic::AtomicU64;
use wgpu::util::DeviceExt;

/// What a ground is covered with (ADR-0308 decision 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundSurface {
    /// Green turf in patches of lusher and drier, with fine blades.
    Grass,
    /// A desert floor in wind ripples over long, low dunes.
    Sand,
    /// Open water in waves that roll with time, mirroring the sky and the scene.
    Water,
    /// Bare stone, cracked into slabs.
    Rock,
    /// A soft field of snow in drifts.
    Snow,
    /// An even grey gloss studio floor, which mirrors the scene.
    Studio,
    /// Glowing grid lines over a dark gloss floor.
    Grid,
}

impl GroundSurface {
    /// Whether it is glossy enough to mirror the scene's items (ADR-0312):
    /// water, the studio floor and the grid's floor.
    #[must_use]
    pub fn mirrors(self) -> bool {
        matches!(self, Self::Water | Self::Studio | Self::Grid)
    }

    /// The surface's number in `ground.wgsl`.
    fn shader_kind(self) -> f32 {
        match self {
            Self::Grass => 1.0,
            Self::Sand => 2.0,
            Self::Water => 3.0,
            Self::Rock => 4.0,
            Self::Snow => 5.0,
            Self::Studio => 6.0,
            Self::Grid => 7.0,
        }
    }
}

/// The longest a ground's time runs before it wraps, in seconds: its water's waves are
/// worked out from it in `f32`, which keeps them smooth this far.
const TIME_WRAP_S: f64 = 3600.0;

/// A ground to draw (ADR-0308): where it is, what it is covered with, and the scene's
/// camera, lights and sky that it is seen through and lit by.
#[derive(Clone, Copy, Debug)]
pub struct GroundDraw<'a> {
    /// What it is covered with.
    pub surface: GroundSurface,
    /// Its height: the plane `y = height_px` of the scene's space, in scene pixels.
    pub height_px: f32,
    /// How big the surface's pattern is: about the size of a metre of it, in scene pixels.
    pub scale_px: f32,
    /// How far across the ground it reaches before it has faded out, in scene pixels.
    pub fade_px: f32,
    /// What its colours are multiplied by, straight sRGB. Alpha is ignored.
    pub tint: Color,
    /// How opaque it is, 0 to 1.
    pub opacity: f32,
    /// The time its water moves by, in seconds.
    pub time_s: f64,
    /// Whether it hazes into the sky far away, for a scene that draws its sky as a
    /// backdrop: without one it only fades out.
    pub hazes: bool,
    /// The camera the scene is seen through.
    pub camera: SceneCamera,
    /// The scene's lights, as a `scene`-lit model receives them.
    pub lights: &'a [SceneLight],
    /// The shadow maps of `lights` it receives; empty for none.
    pub shadows: &'a [ShadowMap<'a>],
    /// The scene's environment light, which lights it and which it reflects.
    pub environment: Option<Environment<'a>>,
    /// The scene's items drawn through its camera mirrored in the ground's plane, at the
    /// target's size, as the engine draws them for `floor_reflection` (ADR-0308 decision
    /// 8), with how strongly the ground mirrors them, 0 to 1. A surface that doesn't
    /// [`GroundSurface::mirrors`], a strength of 0 or `None` mirrors only the sky.
    pub mirror: Option<(&'a Image, f32)>,
}

/// The uniform's floats: nine `vec4`, the lights, the shadow maps and the environment.
const HEAD: usize = 36;
const LIGHT_VALUES: usize = 16;
const ENVIRONMENT_VALUES: usize = 24;
const VALUES: usize =
    HEAD + MAX_SCENE_LIGHTS * LIGHT_VALUES + MAX_SHADOW_MAPS * 16 + ENVIRONMENT_VALUES;

/// The most layers whose grounds are remembered: a scene has one, and a transition
/// between two 3D scenes draws both.
const MAX_KEPT: usize = 4;

/// The images a ground reads: its shadow maps, its sky's picture and its mirror.
const READ: usize = MAX_SHADOW_MAPS + 2;

/// A ground a layer holds: what was drawn into it, and the state it was left in. While
/// the layer, the shadow maps and the sky's picture are as they were then, drawing the
/// same values again would write the same texels, so a still camera over a still ground
/// pays for it once.
struct Kept {
    /// The layer, by the counter its clones share; `Weak`, so a layer let go of is
    /// forgotten, not kept alive.
    target: Weak<AtomicU64>,
    /// The layer's [`Image::generation`] once the ground was drawn.
    generation: u64,
    /// The shader's values ([`ground_values`]), compared bit for bit.
    values: Vec<u32>,
    /// The shadow maps, the sky's picture and the mirrored scene it read, with their
    /// generations then.
    read: [Option<(Weak<AtomicU64>, u64)>; READ],
}

impl Kept {
    /// Whether `target` still holds the ground of `values` and `read`.
    fn holds(&self, target: &Image, values: &[u32], read: &[Option<&Image>; READ]) -> bool {
        let same = |kept: &Weak<AtomicU64>, image: &Image| {
            std::ptr::eq(kept.as_ptr(), std::sync::Arc::as_ptr(image.identity()))
        };
        same(&self.target, target)
            && self.generation == target.generation()
            && self.values == values
            && self
                .read
                .iter()
                .zip(read)
                .all(|(kept, image)| match (kept, image) {
                    (None, None) => true,
                    (Some((kept, generation)), Some(image)) => {
                        same(kept, image) && *generation == image.generation()
                    }
                    _ => false,
                })
    }
}

/// The ground's pipeline, its sampler and the stand-ins for a missing shadow map, sky
/// picture or mirror.
pub(crate) struct GroundRuntime {
    pipeline: wgpu::RenderPipeline,
    /// `fs_depth` into a depth layer, nearest winning (ADR-0313).
    depth_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blank: wgpu::TextureView,
    /// The grounds the layers drawn lately hold, newest first.
    kept: Vec<Kept>,
    /// How many grounds it drew, not counting the ones a layer already held.
    #[cfg(test)]
    pub(crate) draws: u64,
}

impl GroundRuntime {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        const SOURCE: &str = concat!(
            include_str!("filter/colour.wgsl"),
            include_str!("ground.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jstream-render-ground"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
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
            label: Some("jstream-render-ground"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(3),
                texture(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jstream-render-ground"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let desc = wgpu::RenderPipelineDescriptor {
            label: Some("jstream-render-ground"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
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
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: LAYER_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        };
        let pipeline = gpu.built.render(device, SOURCE, &(), &desc);
        // The view depth keeps the nearest `1 / w`: the larger.
        let max = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let depth_targets = [Some(wgpu::ColorTargetState {
            format: DEPTH_LAYER_FORMAT,
            blend: Some(wgpu::BlendState {
                color: max,
                alpha: max,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let depth_desc = wgpu::RenderPipelineDescriptor {
            label: Some("jstream-render-ground-depth"),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_depth"),
                compilation_options: Default::default(),
                targets: &depth_targets,
            }),
            ..desc.clone()
        };
        let depth_pipeline = gpu.built.render(device, SOURCE, &"depth", &depth_desc);
        // A panorama wraps around left to right, as the sky backdrop reads it.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jstream-render-ground"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let blank = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("jstream-render-ground-blank"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            pipeline,
            depth_pipeline,
            layout,
            sampler,
            blank,
            kept: Vec::new(),
            #[cfg(test)]
            draws: 0,
        }
    }

    /// Draws `ground` into `target`, a layer of this compositor, replacing every texel.
    pub(crate) fn draw(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        ground: &GroundDraw<'_>,
        target: &Image,
    ) -> Result<(), RenderError> {
        let Some(view) = target.target().filter(|_| target.owner().is(owner)) else {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "the target is not a layer this compositor made".into(),
            });
        };
        let canvas = Canvas {
            width: target.width(),
            height: target.height(),
        };
        let camera = ground
            .camera
            .view(canvas)
            .map_err(|err| RenderError::Invalid {
                what: "camera",
                detail: err.to_string(),
            })?;
        let lighting = SceneLighting::new(ground.lights, &camera);
        let mut maps: [Option<&Image>; MAX_SHADOW_MAPS] = [None; MAX_SHADOW_MAPS];
        let mut views = [[0.0f32; 16]; MAX_SHADOW_MAPS];
        let mut count = 0;
        for shadow in ground.shadows {
            if count == MAX_SHADOW_MAPS {
                break;
            }
            if !shadow.image.owner().is(owner) {
                continue;
            }
            if let Some(seen) = shadow_view(shadow, &lighting, &camera) {
                views[count] = seen;
                maps[count] = Some(shadow.image);
                count += 1;
            }
        }
        let picture = ground
            .environment
            .and_then(|environment| environment.image)
            .filter(|image| image.owner().is(owner));
        let mirror = ground
            .mirror
            .filter(|(image, strength)| {
                ground.surface.mirrors()
                    && strength.is_finite()
                    && *strength > 0.0
                    && image.owner().is(owner)
                    && image.width() == target.width()
                    && image.height() == target.height()
            })
            .map(|(image, strength)| (image, strength.min(1.0)));
        let values = ground_values(
            ground,
            (&lighting, &views[..count]),
            (picture, mirror),
            &camera,
        );
        let bits: Vec<u32> = values.iter().map(|v| v.to_bits()).collect();
        let read = [maps[0], maps[1], picture, mirror.map(|(image, _)| image)];
        self.kept.retain(|kept| kept.target.strong_count() > 0);
        if self
            .kept
            .iter()
            .any(|kept| kept.holds(target, &bits, &read))
        {
            return Ok(());
        }
        let device = &gpu.device;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("jstream-render-ground"),
            contents: bytemuck::cast_slice(&values),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let view_of = |image: Option<&Image>| {
            image.map(|image| {
                image
                    .texture()
                    .create_view(&wgpu::TextureViewDescriptor::default())
            })
        };
        let [shadow0, shadow1] = [view_of(maps[0]), view_of(maps[1])];
        let picture = view_of(picture);
        let mirrored = view_of(mirror.map(|(image, _)| image));
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-ground"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        shadow0.as_ref().unwrap_or(&self.blank),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        shadow1.as_ref().unwrap_or(&self.blank),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        picture.as_ref().unwrap_or(&self.blank),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(
                        mirrored.as_ref().unwrap_or(&self.blank),
                    ),
                },
            ],
        });
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-ground");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-ground"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // The triangle writes every texel.
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit_work(encoder);
        target.mark_changed();
        drop(submitting);
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let same = std::sync::Arc::as_ptr(target.identity());
        self.kept
            .retain(|kept| !std::ptr::eq(kept.target.as_ptr(), same));
        self.kept.truncate(MAX_KEPT - 1);
        self.kept.insert(
            0,
            Kept {
                target: std::sync::Arc::downgrade(target.identity()),
                generation: target.generation(),
                values: bits,
                read: read.map(|image| {
                    image.map(|image| {
                        (
                            std::sync::Arc::downgrade(image.identity()),
                            image.generation(),
                        )
                    })
                }),
            },
        );
        Ok(())
    }
}

impl GroundRuntime {
    /// Max-blends `ground`'s `1 / w` into `target`, a depth layer of this compositor,
    /// where it is at least half opaque (ADR-0313): the view depth the depth-aware
    /// filters read. Only the ground's place, camera, fade and opacity count. With
    /// `clear`, `target` is emptied first, so it holds the ground's depth alone.
    pub(crate) fn draw_depth(
        &mut self,
        gpu: &Gpu,
        owner: &Owner,
        ground: &GroundDraw<'_>,
        target: &Image,
        clear: bool,
    ) -> Result<(), RenderError> {
        let Some(view) = target.depth_target().filter(|_| target.owner().is(owner)) else {
            return Err(RenderError::Invalid {
                what: "layer",
                detail: "the target is not a depth layer this compositor made".into(),
            });
        };
        let canvas = Canvas {
            width: target.width(),
            height: target.height(),
        };
        let camera = ground
            .camera
            .view(canvas)
            .map_err(|err| RenderError::Invalid {
                what: "camera",
                detail: err.to_string(),
            })?;
        let lighting = SceneLighting::new(&[], &camera);
        let bare = GroundDraw {
            lights: &[],
            shadows: &[],
            environment: None,
            mirror: None,
            ..*ground
        };
        let values = ground_values(&bare, (&lighting, &[]), (None, None), &camera);
        let device = &gpu.device;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("jstream-render-ground-depth"),
            contents: bytemuck::cast_slice(&values),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let blank = wgpu::BindingResource::TextureView(&self.blank);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jstream-render-ground-depth"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: blank.clone(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: blank.clone(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: blank.clone(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: blank,
                },
            ],
        });
        let lock = gpu.submit.clone();
        let submitting = lock.lock();
        let mut encoder = gpu.work_encoder("jstream-render-ground-depth");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("jstream-render-ground-depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if clear {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.depth_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit_work(encoder);
        target.mark_changed();
        drop(submitting);
        Ok(())
    }
}

/// `value` when it is a finite number, held to `low..=high`; `low` otherwise.
fn finite(value: f32, low: f32, high: f32) -> f32 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        low
    }
}

/// The ground in the shader's terms (`ground.wgsl`'s `Ground`).
fn ground_values(
    ground: &GroundDraw<'_>,
    (lighting, shadows): (&SceneLighting, &[[f32; 16]]),
    (picture, mirror): (Option<&Image>, Option<(&Image, f32)>),
    view: &jstream_protocol::CameraView,
) -> Vec<f32> {
    let [right, down, forward] = view.axes().map(|axis| axis.map(|c| c as f32));
    let [cx, cy] = view.principal();
    let position = view.position();
    let height = f64::from(finite(ground.height_px, -1.0e7, 1.0e7));
    // Only water moves, so only its values change with the time: a still ground drawn
    // again through a still camera is the same ground.
    let time = if ground.surface == GroundSurface::Water && ground.time_s.is_finite() {
        ground.time_s.rem_euclid(TIME_WRAP_S) as f32
    } else {
        0.0
    };
    let [r, g, b, _] = crate::color::premultiplied_linear(Color {
        a: 1.0,
        ..ground.tint
    });
    let up = view.direction_in_view([0.0, -1.0, 0.0]).map(|c| c as f32);
    let mut values = Vec::with_capacity(VALUES);
    values.extend([right[0], right[1], right[2], cx]);
    values.extend([down[0], down[1], down[2], cy]);
    values.extend([forward[0], forward[1], forward[2], view.focal_px()]);
    values.extend([
        position[0] as f32,
        (position[1] - height) as f32,
        position[2] as f32,
        time,
    ]);
    values.extend([
        ground.surface.shader_kind(),
        finite(ground.scale_px, 1.0, 1.0e6),
        finite(ground.fade_px, 1.0, 1.0e8),
        finite(ground.opacity, 0.0, 1.0),
    ]);
    values.extend([r, g, b, if ground.hazes { 1.0 } else { 0.0 }]);
    values.extend([up[0], up[1], up[2], 1.0]);
    values.extend(lighting.ambient);
    values.push(lighting.lights.len() as f32);
    values.extend(match mirror {
        Some((image, strength)) => [strength, image.alpha().shader_mode(), 0.0, 0.0],
        None => [0.0; 4],
    });
    for light in &lighting.lights {
        values.extend(light);
    }
    values.resize(HEAD + MAX_SCENE_LIGHTS * LIGHT_VALUES, 0.0);
    for slot in 0..MAX_SHADOW_MAPS {
        match shadows.get(slot) {
            Some(shadow) => values.extend(shadow),
            None => {
                let mut none = [0.0f32; 16];
                none[3] = -1.0;
                values.extend(none);
            }
        }
    }
    match &ground.environment {
        Some(environment) => {
            values.extend(environment_values(environment, picture, lighting, view));
        }
        None => values.extend([0.0; ENVIRONMENT_VALUES]),
    }
    values
}

#[cfg(test)]
mod tests;
