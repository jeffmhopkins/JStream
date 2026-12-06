//! The `model` source: a glTF 2.0 file or a built-in shape, drawn by the
//! engine in 3D where an item places it.
//!
//! The model is built when the source is created or a setting changes, off the render
//! thread: the file read through the asset roots, its images decoded by the image
//! source's decoders, its mesh checked against the model caps. The source's frame is a
//! transparent stand-in at the model's size (its bounds' width and height, the larger
//! [`NATURAL_SIDE`] px), which is what `source.sizes` reports and a new item is sized by;
//! the picture itself is [`Source::model`].

mod gltf;
mod texture;

pub(crate) use texture::ModelTextureKind;

use std::sync::{Arc, Mutex, PoisonError};

use jstream_media::model::rig::{Mat4, Posing};
use jstream_media::model::shapes::Shape;
use jstream_media::model::{AlphaMode, Lighting, Material, Model, ObjectPose};
use jstream_media::{FrameSize, MediaTime, Rounding, Timebase, VideoFrame};
use jstream_protocol::{
    AssetRoot, EnumOption, KindDescriptor, Media, ParamDescriptor, ParamType, Reference, Settings,
    SourceId, TextureMap, not_a_reference,
};
use serde_json::{Value, json};

use crate::color::{parse_color, rgba_frame};
use crate::describe::{asset, kind, param};
use crate::image::decode::decode;
use crate::source::{self, changed_non_live, setting};
use crate::{
    Context, MAX_LIVE_TEXTURES, ShownModel, ShownTexture, Source, SourceError, SourceKind,
};

/// The longer side of a model's stand-in frame, in pixels: the size `source.sizes`
/// reports for it.
pub const NATURAL_SIDE: u32 = 512;

/// The `model` kind.
pub struct ModelKind(KindDescriptor);

impl ModelKind {
    /// The kind and its settings.
    pub fn new() -> Self {
        let options = |list: &[(&str, &str)]| ParamType::Enum {
            options: list
                .iter()
                .map(|(value, label)| EnumOption {
                    value: (*value).into(),
                    label: (*label).into(),
                })
                .collect(),
        };
        let unit = || ParamType::Float {
            min: Some(0.0),
            max: Some(1.0),
            step: Some(0.01),
            unit: None,
        };
        let described = |p: ParamDescriptor, text: &str| ParamDescriptor {
            description: Some(text.into()),
            ..p
        };
        let live = |p: ParamDescriptor| ParamDescriptor { live: true, ..p };
        Self(KindDescriptor {
            params: with_texture_slots(vec![
                described(
                    param(
                        "shape",
                        "Shape",
                        options(&[
                            ("file", "From a file"),
                            ("plane", "Plane"),
                            ("cube", "Cube"),
                            ("sphere", "Sphere"),
                            ("cylinder", "Cylinder"),
                            ("cone", "Cone"),
                        ]),
                        json!("file"),
                    ),
                    "A glTF file, or a built-in shape one unit across.",
                ),
                described(
                    param("file", "Model file", asset(&["glb", "gltf"]), Value::Null),
                    "A glTF 2.0 file (.glb, or .gltf with its files beside it), for the shape `file`.",
                ),
                described(
                    param(
                        "texture_size",
                        "Texture size",
                        options(&[
                            ("full", "As in the file"),
                            ("2048", "At most 2048 px"),
                            ("1024", "At most 1024 px"),
                            ("512", "At most 512 px"),
                        ]),
                        json!("full"),
                    ),
                    "The longest side a file's textures keep: one longer is halved until it \
                     fits, a quarter of its memory each time. Smaller textures save GPU \
                     memory and load faster, at a softer look up close.",
                ),
                live(described(
                    param(
                        "color",
                        "Color",
                        ParamType::Color { alpha: true },
                        json!("#ffffffff"),
                    ),
                    "A shape's base colour; multiplies a file's own.",
                )),
                live(described(
                    param("metallic", "Metallic", unit(), json!(0.0)),
                    "How metallic a shape is. A file's materials keep their own unless \
                     Override file surface is on.",
                )),
                live(described(
                    param("roughness", "Roughness", unit(), json!(0.5)),
                    "How rough a shape is, 0 a mirror. A file's materials keep their own \
                     unless Override file surface is on.",
                )),
                live(described(
                    param(
                        "override_surface",
                        "Override file surface",
                        ParamType::Bool,
                        json!(false),
                    ),
                    "Whether Metallic and Roughness replace a file's own metalness and \
                     roughness, on every material and in place of its metal-roughness \
                     texture, to make a whole model matte or mirror-like. Off, a file's \
                     materials keep their own. A shape always takes them.",
                )),
                live(described(
                    param(
                        "lighting",
                        "Lighting",
                        options(&[("studio", "Studio"), ("unlit", "Unlit"), ("scene", "Scene")]),
                        json!("studio"),
                    ),
                    "Studio lights it from above and to the left of the camera; unlit shows its colours as they are; scene lights it with the light sources placed in its 3D scene (studio in a 2D scene).",
                )),
                live(described(
                    param(
                        "texture",
                        "Texture",
                        ParamType::Source {
                            media: Some(Media::Video),
                        },
                        Value::Null,
                    ),
                    "A source whose picture, live and after its own filters, replaces the \
                     base-colour texture (or, by Texture map, the emissive or normal map): \
                     a webcam, a browser page, a shader, a scene. Not another model, whose \
                     picture is drawn only where an item places it. Missing or not yet \
                     drawing, it reads transparent. Texture 2 to 16 put more pictures on \
                     other parts, or other maps, of the same model.",
                )),
                live(described(
                    param(
                        "texture_material",
                        "Textured material",
                        ParamType::String {
                            multiline: false,
                            max_len: 256,
                        },
                        json!(""),
                    ),
                    "What the texture is on, by its name in the file: a material, a node \
                     or a mesh. Empty puts it on every part no other texture names.",
                )),
                live(described(
                    param(
                        "reflection",
                        "Reflection",
                        ParamType::Source {
                            media: Some(Media::Video),
                        },
                        Value::Null,
                    ),
                    "A source the model reflects, read as an equirectangular panorama: \
                     it replaces the studio environment (or its scene's sky) for its \
                     reflections and ambient light. A scene source makes it reflect \
                     that scene.",
                )),
                live(described(
                    param(
                        "double_sided",
                        "Double-sided",
                        ParamType::Bool,
                        json!(false),
                    ),
                    "Draw a shape's back faces too. A file's materials keep their own.",
                )),
                live(described(
                    param(
                        "transparency",
                        "Transparency",
                        options(&[
                            ("opaque", "Opaque"),
                            ("blend", "Blend"),
                            ("cutout", "Cutout"),
                        ]),
                        json!("opaque"),
                    ),
                    "How a shape shows the alpha of its colour and its texture's picture: \
                     opaque ignores it; blend shows partial alpha, drawn after the solid \
                     parts of its scene, far to near; cutout shows a pixel at half alpha \
                     or more and hides the rest, and sorts with the solid parts. A file's \
                     materials keep their own.",
                )),
                live(described(
                    param(
                        "casts_shadows",
                        "Casts shadows",
                        ParamType::Bool,
                        json!(true),
                    ),
                    "Whether it blocks the light of its scene's lights that cast shadows.",
                )),
                live(described(
                    param(
                        "receives_shadows",
                        "Receives shadows",
                        ParamType::Bool,
                        json!(true),
                    ),
                    "Whether, lit by its scene, it is shadowed by the lights that cast them.",
                )),
                live(described(
                    param(
                        "reflections",
                        "Reflects the scene",
                        ParamType::Bool,
                        json!(true),
                    ),
                    "Whether, lit by its scene, it reflects the rest of the scene where \
                     the scene's reflections are on and a reflection probe's box holds \
                     it; off, it reflects only the environment.",
                )),
                live(described(
                    param(
                        "animation",
                        "Animation",
                        ParamType::String {
                            multiline: false,
                            max_len: 256,
                        },
                        json!(""),
                    ),
                    "The file's animation to play, by its name; empty plays none and stands it at rest. A name the file lacks is refused with the names it has. Animation number, when it is set, picks the clip instead.",
                )),
                live(described(
                    param(
                        "animation_speed",
                        "Animation speed",
                        ParamType::Float {
                            min: Some(0.0),
                            max: Some(8.0),
                            step: Some(0.05),
                            unit: None,
                        },
                        json!(1.0),
                    ),
                    "How fast it plays: 1 at its own pace, 0 held at its start, or where \
                     Animation position stands it. \
                     `source.restart` plays it again from its start.",
                )),
                live(described(
                    param(
                        "animation_loop",
                        "Loop the animation",
                        ParamType::Bool,
                        json!(true),
                    ),
                    "Whether it plays again from its start; if not, it holds its last frame.",
                )),
                live(described(
                    param(
                        "animation_clip",
                        "Animation number",
                        ParamType::Int {
                            min: Some(0),
                            max: Some(MAX_CLIP_NUMBER),
                            step: Some(1),
                            unit: None,
                        },
                        json!(0),
                    ),
                    "The file's animation to play by its number, from 1 in the order the \
                     file lists them, in place of Animation's name; 0 plays the one \
                     Animation names, and a number past the file's last stands it at rest. \
                     A value binding drives it, so a channel, a MIDI control or an action \
                     that sets a channel picks the clip. A new clip plays on from where the \
                     last one had got to: `source.restart` starts it.",
                )),
                live(described(
                    param(
                        "animation_position",
                        "Animation position",
                        ParamType::Float {
                            min: Some(0.0),
                            max: Some(1.0),
                            step: Some(0.001),
                            unit: None,
                        },
                        json!(0.0),
                    ),
                    "Where the clip stands, as a share of its length, added to how far it \
                     has played: at Animation speed 0 it holds the clip there, so a value \
                     binding from a channel scrubs it.",
                )),
                ParamDescriptor {
                    group: Some("Objects".to_owned()),
                    advanced: true,
                    ..live(described(
                        param(
                            "object_poses",
                            "Object poses",
                            ParamType::ObjectPoses,
                            json!({}),
                        ),
                        "Where each of a file's named objects stands within the model: moved \
                         in the model's pixels and turned about its own centre, by its name. \
                         An object not named stays where the file puts it. A rigged model's \
                         objects aren't moved.",
                    ))
                },
            ]),
            ..kind("model", "3D model", true, false)
        })
    }
}

/// The ids of texture slot `n` (from 1), of what it is on, of its region and of the map
/// it takes the place of: slot 1 is `texture`, `texture_material`, `texture_region`
/// and `texture_map`.
fn slot_ids(n: usize) -> (String, String, String, String) {
    match n {
        1 => (
            "texture".into(),
            "texture_material".into(),
            "texture_region".into(),
            "texture_map".into(),
        ),
        n => (
            format!("texture_{n}"),
            format!("texture_material_{n}"),
            format!("texture_region_{n}"),
            format!("texture_map_{n}"),
        ),
    }
}

/// The map parameter of texture slot `n`, labelled `label`.
fn map_param(id: &str, label: &str) -> ParamDescriptor {
    ParamDescriptor {
        description: Some(
            "Which of the parts' maps the picture takes the place of: the base colour, \
             the emissive map (it glows, at full strength where the material doesn't \
             glow) or the normal map (read as a normal map's image holds it)."
                .into(),
        ),
        live: true,
        group: Some("Textures".to_owned()),
        ..param(
            id,
            label,
            ParamType::Enum {
                options: [
                    ("base_color", "Base colour"),
                    ("emissive", "Emissive"),
                    ("normal", "Normal map"),
                ]
                .into_iter()
                .map(|(value, label)| EnumOption {
                    value: value.into(),
                    label: label.into(),
                })
                .collect(),
            },
            json!("base_color"),
        )
    }
}

/// The region parameter of texture slot `n`, labelled `label`.
fn region_param(id: &str, label: &str) -> ParamDescriptor {
    ParamDescriptor {
        description: Some(
            "The part of what the texture is on that the whole picture covers, for a file \
             whose screens share one texture's coordinates: `x y width height`, each from \
             0 to 1 of those coordinates (`0.5 0 0.5 0.5` is their top right quarter). \
             Empty covers all of them."
                .into(),
        ),
        live: true,
        group: Some("Textures".to_owned()),
        ..param(
            id,
            label,
            ParamType::String {
                multiline: false,
                max_len: 64,
            },
            json!(""),
        )
    }
}

/// A region setting's value: four numbers, `x y width height`, each from 0 to 1, the
/// width and height more than 0 and the region inside the square, apart by spaces or
/// commas; `None` for an empty one.
fn parse_region(text: &str) -> Option<Option<[f32; 4]>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    let numbers: Vec<f32> = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let [x, y, width, height] = <[f32; 4]>::try_from(numbers).ok()?;
    let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
    let fits = [x, y, width, height].into_iter().all(unit)
        && width > 0.0
        && height > 0.0
        && x + width <= 1.0 + 1e-6
        && y + height <= 1.0 + 1e-6;
    fits.then_some(Some([x, y, width, height]))
}

/// `params` with texture slots 2 to [`MAX_LIVE_TEXTURES`] after the first's, all in the
/// group `Textures`.
fn with_texture_slots(mut params: Vec<ParamDescriptor>) -> Vec<ParamDescriptor> {
    let group = || Some("Textures".to_owned());
    let Some(first) = params.iter().position(|p| p.id == "texture") else {
        return params;
    };
    let mut slots = Vec::new();
    for n in 2..=MAX_LIVE_TEXTURES {
        let (texture, on, region, map) = slot_ids(n);
        slots.push(ParamDescriptor {
            description: Some(format!(
                "Another source whose picture replaces a base-colour texture (or the map \
                 Texture {n} map names), as Texture does, on the part Texture {n} on names."
            )),
            live: true,
            group: group(),
            ..param(
                &texture,
                &format!("Texture {n}"),
                ParamType::Source {
                    media: Some(Media::Video),
                },
                Value::Null,
            )
        });
        slots.push(ParamDescriptor {
            description: Some(format!(
                "What Texture {n} is on, by its name in the file: a material, a node or a \
                 mesh. A part takes the first texture that names it; the first with this \
                 empty takes the rest."
            )),
            live: true,
            group: group(),
            ..param(
                &on,
                &format!("Texture {n} on"),
                ParamType::String {
                    multiline: false,
                    max_len: 256,
                },
                json!(""),
            )
        });
        slots.push(region_param(&region, &format!("Texture {n} region")));
        slots.push(map_param(&map, &format!("Texture {n} map")));
    }
    params[first].group = group();
    if let Some(on) = params.get_mut(first + 1) {
        on.group = group();
    }
    slots.insert(0, map_param("texture_map", "Texture map"));
    slots.insert(0, region_param("texture_region", "Texture region"));
    params.splice(first + 2..first + 2, slots);
    params
}

impl Default for ModelKind {
    fn default() -> Self {
        Self::new()
    }
}

impl SourceKind for ModelKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.0
    }

    /// Reads and builds the model, so this blocks on I/O, decoding and checking.
    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
        let (base, ignored) = build(settings, ctx)?;
        let look = Look::of(settings)?;
        let play = Play::of(settings, base.as_ref())?;
        let shown = base.as_ref().map(|base| look.apply(base));
        Ok(Box::new(ModelSource {
            descriptor: self.0.clone(),
            settings: settings.clone(),
            frame: stand_in(base.as_deref())?,
            base,
            look,
            play,
            fps: ctx.program_fps().max(1),
            shown,
            warning: (!ignored.is_empty()).then(|| {
                format!(
                    "The file's {} are not drawn: JStream doesn't read them.",
                    ignored.join(", ")
                )
            }),
            posing: Default::default(),
            clip_zero_s: 0.0,
        }))
    }
}

/// The live settings that change a model's look, not its mesh.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    color: [f32; 4],
    metallic: f32,
    roughness: f32,
    /// Whether `metallic` and `roughness` replace a file's own.
    override_surface: bool,
    lighting: Lighting,
    double_sided: bool,
    /// How a shape shows alpha: its material's alpha mode.
    alpha_mode: AlphaMode,
    casts_shadows: bool,
    receives_shadows: bool,
    /// Whether it reflects the rest of its scene.
    reflections: bool,
    /// The sources whose pictures are base-colour textures, with what each is on,
    /// in slot order.
    textures: Vec<ShownTexture>,
    /// The source the model reflects.
    reflection: Option<SourceId>,
    /// Where its named objects stand within it, in the model's pixels.
    poses: Vec<(String, ObjectPose)>,
}

/// The `object_poses` setting, which the engine has checked against its
/// type: each named object's offset, in the model's pixels, and its angles. Settings
/// saved before it existed have none.
fn object_poses(settings: &Settings) -> Vec<(String, ObjectPose)> {
    let Some(Value::Object(poses)) = settings.get("object_poses") else {
        return Vec::new();
    };
    let triple = |pose: &Value, field: &str| -> [f32; 3] {
        let parts = pose.get(field).and_then(Value::as_array);
        [0, 1, 2].map(|i| {
            parts
                .and_then(|p| p.get(i))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map_or(0.0, |v| v as f32)
        })
    };
    poses
        .iter()
        .map(|(name, pose)| {
            (
                name.clone(),
                ObjectPose {
                    offset: triple(pose, "offset"),
                    rotation_deg: triple(pose, "rotation"),
                },
            )
        })
        .collect()
}

/// The source a `texture` or `reflection` setting names: a source reference or `null`.
/// Settings saved before the setting existed have neither: none.
fn named_source(settings: &Settings, id: &str) -> Result<Option<SourceId>, SourceError> {
    match settings.get(id) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match Reference::from_value(value) {
            Some(Reference::Source { source_id }) => Ok(Some(source_id)),
            _ => Err(SourceError::Setting {
                param: id.into(),
                reason: not_a_reference("source"),
            }),
        },
    }
}

impl Look {
    fn of(settings: &Settings) -> Result<Self, SourceError> {
        let bad = |param: &str, reason: &str| SourceError::Setting {
            param: param.into(),
            reason: reason.into(),
        };
        let rgba = setting(settings, "color")?
            .as_str()
            .and_then(parse_color)
            .ok_or_else(|| bad("color", "must be a color as `#rrggbb` or `#rrggbbaa`"))?;
        let unit = |id: &str| -> Result<f32, SourceError> {
            setting(settings, id)?
                .as_f64()
                .filter(|v| (0.0..=1.0).contains(v))
                .map(|v| v as f32)
                .ok_or_else(|| bad(id, "must be a number from 0 to 1"))
        };
        let lighting = setting(settings, "lighting")?
            .as_str()
            .and_then(Lighting::from_name)
            .ok_or_else(|| bad("lighting", "must be `studio`, `unlit` or `scene`"))?;
        let double_sided = setting(settings, "double_sided")?
            .as_bool()
            .ok_or_else(|| bad("double_sided", "must be true or false"))?;
        // Settings saved before it existed have none: opaque, as shapes were drawn.
        let alpha_mode = match settings.get("transparency").map(Value::as_str) {
            None | Some(Some("opaque")) => AlphaMode::Opaque,
            Some(Some("blend")) => AlphaMode::Blend,
            Some(Some("cutout")) => AlphaMode::Mask { cutoff: 0.5 },
            Some(_) => return Err(bad("transparency", "must be `opaque`, `blend` or `cutout`")),
        };
        // Settings saved before shadows had neither: both on.
        let flag = |id: &str| match settings.get(id) {
            None => Ok(true),
            Some(value) => value
                .as_bool()
                .ok_or_else(|| bad(id, "must be true or false")),
        };
        let (casts_shadows, receives_shadows) = (flag("casts_shadows")?, flag("receives_shadows")?);
        // Settings saved before it existed have none: a file keeps its own surface.
        let override_surface = match settings.get("override_surface") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| bad("override_surface", "must be true or false"))?,
        };
        // Settings saved before scene reflections had none: on.
        let reflections = flag("reflections")?;
        // Settings saved before a slot existed have none.
        let mut textures = Vec::new();
        for n in 1..=MAX_LIVE_TEXTURES {
            let (texture, on, region, map) = slot_ids(n);
            let map = match settings.get(&map) {
                None => TextureMap::BaseColor,
                Some(value) => value
                    .as_str()
                    .and_then(TextureMap::parse)
                    .ok_or_else(|| bad(&map, "must be base_color, emissive or normal"))?,
            };
            let region = match settings.get(&region) {
                None => None,
                Some(value) => value.as_str().and_then(parse_region).ok_or_else(|| {
                    bad(
                        &region,
                        "must be `x y width height`, each from 0 to 1, inside the square",
                    )
                })?,
            };
            let on = match settings.get(&on) {
                None => None,
                Some(value) => {
                    let name = value.as_str().ok_or_else(|| {
                        bad(&on, "must be the name of a material, a node or a mesh")
                    })?;
                    (!name.is_empty()).then(|| name.to_owned())
                }
            };
            if let Some(source) = named_source(settings, &texture)? {
                textures.push(ShownTexture {
                    source,
                    on,
                    region,
                    map,
                });
            }
        }
        // The colour setting is sRGB; a material's base colour is linear.
        let decode = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        Ok(Self {
            color: [
                decode(rgba[0]),
                decode(rgba[1]),
                decode(rgba[2]),
                f32::from(rgba[3]) / 255.0,
            ],
            metallic: unit("metallic")?,
            roughness: unit("roughness")?,
            override_surface,
            lighting,
            double_sided,
            alpha_mode,
            casts_shadows,
            receives_shadows,
            reflections,
            textures,
            reflection: named_source(settings, "reflection")?,
            poses: object_poses(settings),
        })
    }

    /// The base model with this look: a shape takes every field, a file the colour as a
    /// multiplier, and its metalness and roughness when `override_surface` is on.
    fn apply(&self, base: &Base) -> ShownModel {
        let model = match base {
            Base::Shape(model) => model.with_materials(|m| {
                m.base_color = self.color;
                m.metallic = self.metallic;
                m.roughness = self.roughness;
                m.double_sided = self.double_sided;
                m.alpha_mode = self.alpha_mode;
            }),
            Base::File(model) => {
                let tinted = model.with_materials(|m| {
                    for (c, tint) in m.base_color.iter_mut().zip(self.color) {
                        *c *= tint;
                    }
                    if self.override_surface {
                        m.metallic = self.metallic;
                        m.roughness = self.roughness;
                        m.metallic_roughness_texture = None;
                    }
                });
                // Offsets are in the pixels its stand-in reports it in: its longer side is
                // NATURAL_SIDE of them.
                let [w, h, _] = model.bounds().size();
                let per_px = w.max(h) / NATURAL_SIDE as f32;
                let poses: Vec<(String, ObjectPose)> = self
                    .poses
                    .iter()
                    .map(|(name, pose)| {
                        let offset = pose.offset.map(|v| v * per_px);
                        (name.clone(), ObjectPose { offset, ..*pose })
                    })
                    .collect();
                tinted.with_object_poses(&poses).unwrap_or(tinted)
            }
        };
        // A rigged model stands at rest until a clip poses it.
        let pose = model.rig().map(|r| r.rest().into());
        ShownModel {
            model: Arc::new(model),
            lighting: self.lighting,
            casts_shadows: self.casts_shadows,
            receives_shadows: self.receives_shadows,
            reflections: self.reflections,
            pose,
            textures: self.textures.clone(),
            reflection: self.reflection.clone(),
        }
    }
}

/// The live settings that play a file's animation.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Play {
    /// The clip, `None` for none (standing at rest).
    clip: Option<usize>,
    speed: f64,
    looped: bool,
    /// Where the clip stands before it plays on, as a share of its length.
    position: f64,
}

/// The highest `animation_clip` number.
const MAX_CLIP_NUMBER: i64 = 1024;

impl Play {
    fn of(settings: &Settings, base: Option<&Base>) -> Result<Self, SourceError> {
        let bad = |param: &str, reason: String| SourceError::Setting {
            param: param.into(),
            reason,
        };
        // Settings saved before animation had none of these: play none.
        let name = match settings.get("animation") {
            None | Some(Value::Null) => "",
            Some(value) => value
                .as_str()
                .ok_or_else(|| bad("animation", "must be a string".into()))?,
        };
        let speed = match settings.get("animation_speed") {
            None => 1.0,
            Some(value) => value
                .as_f64()
                .filter(|v| (0.0..=8.0).contains(v))
                .ok_or_else(|| bad("animation_speed", "must be a number from 0 to 8".into()))?,
        };
        let looped = match settings.get("animation_loop") {
            None => true,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| bad("animation_loop", "must be true or false".into()))?,
        };
        // Settings saved before these existed have neither: the named clip, from its start.
        let number = match settings.get("animation_clip") {
            None => 0,
            Some(value) => value
                .as_u64()
                .filter(|n| i64::try_from(*n).is_ok_and(|n| n <= MAX_CLIP_NUMBER))
                .ok_or_else(|| {
                    bad(
                        "animation_clip",
                        format!("must be a whole number from 0 to {MAX_CLIP_NUMBER}"),
                    )
                })?,
        };
        let position = match settings.get("animation_position") {
            None => 0.0,
            Some(value) => value
                .as_f64()
                .filter(|v| (0.0..=1.0).contains(v))
                .ok_or_else(|| bad("animation_position", "must be a number from 0 to 1".into()))?,
        };
        let numbered = |model: &Model| {
            let count = model.rig().map_or(0, |r| r.clips().len());
            usize::try_from(number - 1).ok().filter(|i| *i < count)
        };
        let clip = match (name, base) {
            (_, Some(Base::File(model))) if number > 0 => numbered(model),
            ("", _) | (_, None | Some(Base::Shape(_))) => None,
            (name, Some(Base::File(model))) => {
                let clips = model.rig().map(|r| r.clips()).unwrap_or_default();
                let found = clips.iter().position(|c| c.name == name);
                if found.is_none() {
                    let names: Vec<&str> = clips.iter().map(|c| c.name.as_str()).collect();
                    return Err(bad(
                        "animation",
                        if names.is_empty() {
                            format!("the file has no animation `{name}`: it has none")
                        } else {
                            format!(
                                "the file has no animation `{name}`; it has {}",
                                names.join(", ")
                            )
                        },
                    ));
                }
                found
            }
        };
        Ok(Self {
            clip,
            speed,
            looped,
            position,
        })
    }

    /// The time into the clip `played` seconds after it started: that times the speed,
    /// on from its position, looped over the clip's length or held at its end.
    fn seconds(&self, played: f64, duration: f64) -> f64 {
        let t = played.max(0.0) * self.speed + self.position * duration;
        if duration <= 0.0 {
            0.0
        } else if self.looped {
            t.rem_euclid(duration)
        } else {
            t.min(duration)
        }
    }
}

/// The model before the live settings: a shape, or what a file holds.
#[derive(Debug)]
enum Base {
    Shape(Model),
    File(Model),
}

impl std::ops::Deref for Base {
    type Target = Model;

    fn deref(&self) -> &Model {
        match self {
            Base::Shape(model) | Base::File(model) => model,
        }
    }
}

/// The model the `shape` and `file` settings name: `None` for the shape `file` with no
/// file chosen.
/// The longest side the `texture_size` setting lets a file's textures keep, before the
/// engine's own limit. Settings saved before it existed have none: as in the file.
fn texture_side(settings: &Settings) -> Result<u32, SourceError> {
    match settings.get("texture_size") {
        None => Ok(jstream_media::model::MAX_TEXTURE_SIDE),
        Some(value) => match value.as_str() {
            Some("full") => Ok(jstream_media::model::MAX_TEXTURE_SIDE),
            Some("2048") => Ok(2048),
            Some("1024") => Ok(1024),
            Some("512") => Ok(512),
            _ => Err(SourceError::Setting {
                param: "texture_size".into(),
                reason: "must be `full`, `2048`, `1024` or `512`".into(),
            }),
        },
    }
}

/// With what of the file isn't drawn, each a short phrase ("cameras").
fn build(settings: &Settings, ctx: &Context) -> Result<(Option<Base>, Vec<String>), SourceError> {
    let shape = setting(settings, "shape")?
        .as_str()
        .ok_or_else(|| SourceError::Setting {
            param: "shape".into(),
            reason: "must be a string".into(),
        })?;
    if shape != "file" {
        let shape = Shape::from_name(shape).ok_or_else(|| SourceError::Setting {
            param: "shape".into(),
            reason: format!("`{shape}` is not a shape"),
        })?;
        let model = shape
            .model(Material::default())
            .map_err(|err| SourceError::Setting {
                param: "shape".into(),
                reason: err.to_string(),
            })?;
        return Ok((Some(Base::Shape(model)), Vec::new()));
    }
    let Some((root, path)) = source::asset(settings, "file")? else {
        return Ok((None, Vec::new()));
    };
    let side = texture_side(settings)?;
    let (model, ignored, _) = load_file(root, &path, side, ctx)?;
    Ok((Some(Base::File(model)), ignored))
}

/// Reads and builds the glTF file at `path` under `root`, its textures at most `side`
/// texels a side, with what of it isn't drawn and how many times a texture was halved
/// to fit the model's memory limit: blocks on I/O, decoding and checking.
fn load_file(
    root: AssetRoot,
    path: &str,
    side: u32,
    ctx: &Context,
) -> Result<(Model, Vec<String>, u32), SourceError> {
    let path = path.to_owned();
    // A model file may be as large as the memory a model may take, when that is more
    // than any other asset's.
    let model_limits = ctx.limits.model;
    let file_bytes = ctx.limits.max_file_bytes.max(model_limits.bytes);
    let bytes = ctx.assets.read(root, &path, file_bytes)?;
    let mut files = Files {
        ctx,
        root,
        path: &path,
        errors: Mutex::new(Vec::new()),
    };
    let limits = jstream_media::model::ModelLimits {
        texture_side: side.min(model_limits.texture_side),
        ..model_limits
    };
    let loaded = gltf::load_within(&bytes, &mut files, limits);
    // A failed read or decode keeps its own error, with the message the loader got: the
    // one the load stopped at, of those that failed (images decode on several threads,
    // so more than one may have).
    let errors = files
        .errors
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    let (model, ignored) = loaded.map_err(|err| {
        let failed = errors
            .iter()
            .find(|(message, _)| *message == err.0)
            .or(errors.first());
        // A file the model names that isn't there says where it has to be.
        let hint = match failed {
            Some((
                _,
                SourceError::AssetRead {
                    kind: std::io::ErrorKind::NotFound,
                    ..
                },
            )) => {
                " A .gltf's .bin and image files must be beside it, at the paths it names; \
                 or export a .glb, which holds them inside it."
            }
            _ => "",
        };
        SourceError::Model {
            path: path.clone(),
            reason: format!("{}.{hint}", err.0.trim_end_matches('.')),
        }
    })?;
    if ignored.1 > 0 {
        tracing::warn!(
            path = %path,
            halvings = ignored.1,
            limit_mib = limits.bytes >> 20,
            "the model's largest textures were halved to fit its memory limit"
        );
    }
    let halvings = ignored.1;
    let ignored: Vec<String> = ignored.0.into_iter().collect();
    if !ignored.is_empty() {
        tracing::warn!(path = %path, "the model's {} are not drawn", ignored.join(", "));
    }
    Ok((model, ignored, halvings))
}

/// The files a `.gltf` names, read beside it under the same asset root.
struct Files<'a> {
    ctx: &'a Context,
    root: AssetRoot,
    path: &'a str,
    /// Each read or decode that failed, kept whole, with the message the loader got.
    errors: Mutex<Vec<(String, SourceError)>>,
}

impl Files<'_> {
    /// Keeps `err` and gives the loader its message.
    fn failed(&self, err: SourceError) -> gltf::LoadError {
        let message = err.to_string();
        self.errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((message.clone(), err));
        gltf::LoadError(message)
    }
}

impl gltf::Resources for Files<'_> {
    fn read(&mut self, uri: &str) -> Result<Vec<u8>, gltf::LoadError> {
        let folder = match self.path.rfind(['/', '\\']) {
            Some(at) => &self.path[..=at],
            None => "",
        };
        let joined = format!("{folder}{uri}");
        self.ctx
            .assets
            .read(
                self.root,
                &joined,
                self.ctx
                    .limits
                    .max_file_bytes
                    .max(self.ctx.limits.model.bytes),
            )
            .map_err(|err| self.failed(err))
    }

    fn decode(&self, bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), gltf::LoadError> {
        let path = format!("{} ({name})", self.path);
        let decoded = decode(bytes, &path, &self.ctx.limits).map_err(|err| self.failed(err))?;
        let (width, height) = (decoded.width, decoded.height);
        let rgba = decoded
            .frames
            .into_iter()
            .next()
            .map(|(rgba, _)| rgba)
            .ok_or_else(|| gltf::LoadError(format!("{name} has no frame")))?;
        Ok((width, height, rgba))
    }

    fn size(&self, bytes: &[u8]) -> Option<(u32, u32)> {
        crate::image::decode::size(bytes)
    }
}

/// A transparent frame the size of the model's bounds, its larger side
/// [`NATURAL_SIDE`]; square for no model or a flat one.
fn stand_in(model: Option<&Model>) -> Result<Arc<VideoFrame>, SourceError> {
    let (w, h) = model.map_or((1.0, 1.0), |m| {
        let [w, h, _] = m.bounds().size();
        (w.max(0.0), h.max(0.0))
    });
    let side = |v: f32, of: f32| {
        if of <= 0.0 {
            NATURAL_SIDE
        } else {
            ((v / of) * NATURAL_SIDE as f32).round().max(1.0) as u32
        }
    };
    let longest = w.max(h);
    let size = FrameSize::new(side(w, longest).max(1), side(h, longest).max(1))?;
    let pixels = vec![0; (size.width() * size.height() * 4) as usize];
    Ok(Arc::new(rgba_frame(
        size,
        pixels,
        MediaTime::zero(Timebase::MILLIS),
    )?))
}

/// A running `model` source.
struct ModelSource {
    descriptor: KindDescriptor,
    settings: Settings,
    frame: Arc<VideoFrame>,
    base: Option<Base>,
    look: Look,
    play: Play,
    /// The program's frame rate, which a playing clip moves on at.
    fps: u32,
    shown: Option<ShownModel>,
    /// What of the file isn't drawn, for a person to read ([`Source::warning`]): made
    /// once, at the build, as `sync_sizes` asks for it often.
    warning: Option<String>,
    /// What posing the rig works in, and the palette it last worked out, kept so a pose
    /// allocates only when it changes the one shown.
    posing: (Posing, Vec<Mat4>),
    /// When on the source's clock its clip started, in seconds: 0 at the build, moved by
    /// [`Source::restart`] and [`Source::seek`].
    clip_zero_s: f64,
}

impl ModelSource {
    /// Poses the shown model for `at`, when it plays a clip.
    fn pose(&mut self, at: MediaTime) {
        let (Some(clip), Some(base), Some(shown)) = (self.play.clip, &self.base, &mut self.shown)
        else {
            return;
        };
        let Some(rig) = base.rig() else {
            return;
        };
        let duration = rig.clips().get(clip).map_or(0.0, |c| c.duration);
        let seconds = self
            .play
            .seconds(at.as_secs_f64() - self.clip_zero_s, duration);
        let (posing, palette) = &mut self.posing;
        rig.pose_into(clip, seconds, posing, palette);
        // The same pose again keeps the one shown: no copy, and what is kept of its
        // draws by its identity stays.
        if shown.pose.as_deref() != Some(palette.as_slice()) {
            shown.pose = Some(Arc::from(palette.as_slice()));
        }
    }

    /// Whether the picture moves on from `at`: a clip playing, not yet held at its end.
    fn moving(&self, at: MediaTime) -> bool {
        let (Some(clip), Some(rig)) = (self.play.clip, self.base.as_ref().and_then(|b| b.rig()))
        else {
            return false;
        };
        let duration = rig.clips().get(clip).map_or(0.0, |c| c.duration);
        self.play.speed > 0.0
            && duration > 0.0
            && (self.play.looped || self.played(at) * self.play.speed < duration)
    }

    /// How long the clip has played at `at`, in seconds, at its own pace.
    fn played(&self, at: MediaTime) -> f64 {
        at.as_secs_f64() - self.clip_zero_s
    }
}

impl Source for ModelSource {
    fn frame(&mut self, at: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        self.pose(at);
        Ok(Arc::clone(&self.frame))
    }

    /// Plays the clip again from its start at `at` (`source.restart`): one that doesn't
    /// loop plays once more and holds at its end.
    fn restart(&mut self, at: MediaTime) {
        self.clip_zero_s = at.as_secs_f64();
    }

    /// Plays the clip on from `to` into it at `at` (`source.seek`), at its own pace:
    /// the speed scales `to` as it scales the time since the start.
    fn seek(&mut self, at: MediaTime, to: MediaTime) {
        self.clip_zero_s = at.as_secs_f64() - to.as_secs_f64();
    }

    /// A playing clip moves on every program frame; the stand-in frame itself never
    /// changes.
    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        if !self.moving(at) {
            return None;
        }
        let step = Timebase::per_second(self.fps)
            .ok()
            .and_then(|tb| {
                MediaTime::new(1, tb)
                    .rescale(at.timebase(), Rounding::Up)
                    .ok()
            })
            .filter(|step| step.ticks() > 0)
            .unwrap_or_else(|| MediaTime::new(1, at.timebase()));
        at.checked_add(step).ok()
    }

    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        if let Some(param) = changed_non_live(&self.descriptor, &self.settings, settings) {
            return Err(SourceError::NotLive {
                param: param.to_owned(),
            });
        }
        let look = Look::of(settings)?;
        let play = Play::of(settings, self.base.as_ref())?;
        if look != self.look {
            self.shown = self.base.as_ref().map(|base| look.apply(base));
            self.look = look;
        }
        if play != self.play {
            if let Some(shown) = &mut self.shown {
                shown.pose = shown.model.rig().map(|r| r.rest().into());
            }
            self.play = play;
        }
        self.settings = settings.clone();
        Ok(())
    }

    /// The `animation` setting's description names the file's animations.
    fn describe(&self, descriptor: &mut KindDescriptor) {
        let Some(Base::File(model)) = &self.base else {
            return;
        };
        let names: Vec<&str> = model
            .rig()
            .map(|r| r.clips().iter().map(|c| c.name.as_str()).collect())
            .unwrap_or_default();
        let Some(param) = descriptor.params.iter_mut().find(|p| p.id == "animation") else {
            return;
        };
        let note = if names.is_empty() {
            "This file has no animations.".to_owned()
        } else {
            format!("This file's animations: {}.", names.join(", "))
        };
        param.description = Some(match param.description.take() {
            Some(text) => format!("{text} {note}"),
            None => note,
        });
    }

    fn model(&self) -> Option<ShownModel> {
        self.shown.clone()
    }

    fn warning(&self) -> Option<String> {
        self.warning.clone()
    }
}

#[cfg(test)]
mod tests;
