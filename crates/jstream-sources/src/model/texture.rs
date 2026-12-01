//! The `model_texture` source (ADR-0298): one material's base-colour texture of a glTF
//! file, as a picture of its own. Placed in a scene, it takes filters, layers and
//! animation like any picture, and that scene in a model's texture slot puts the result
//! back on the model's surfaces.

use std::sync::Arc;

use jstream_media::{FrameSize, MediaTime, Timebase, VideoFrame};
use jstream_protocol::{KindDescriptor, ParamDescriptor, ParamType, Settings};
use serde_json::{Value, json};

use crate::color::rgba_frame;
use crate::describe::{asset, kind, param};
use crate::source::{self, changed_non_live, setting};
use crate::{Context, Source, SourceError, SourceKind};

/// The `model_texture` kind.
pub(crate) struct ModelTextureKind(KindDescriptor);

impl ModelTextureKind {
    pub(crate) fn new() -> Self {
        let described = |p: ParamDescriptor, text: &str| ParamDescriptor {
            description: Some(text.into()),
            ..p
        };
        Self(KindDescriptor {
            params: vec![
                described(
                    param("file", "Model file", asset(&["glb", "gltf"]), Value::Null),
                    "The glTF 2.0 file (.glb, or .gltf with its files beside it) whose \
                     texture it shows.",
                ),
                described(
                    param(
                        "material",
                        "Material",
                        ParamType::String {
                            multiline: false,
                            max_len: 256,
                        },
                        json!(""),
                    ),
                    "The material whose base-colour texture it shows, by its name in the \
                     file. Empty shows the first material's that has one.",
                ),
            ],
            ..kind("model_texture", "3D model texture", true, false)
        })
    }
}

impl SourceKind for ModelTextureKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.0
    }

    /// Reads and builds the model to take its texture, so this blocks on I/O and
    /// decoding. Its textures are kept as the file has them, not block compressed, so
    /// the picture is the file's own texels.
    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
        let material = setting(settings, "material")?
            .as_str()
            .ok_or_else(|| SourceError::Setting {
                param: "material".into(),
                reason: "must be a string".into(),
            })?
            .to_owned();
        let frame = match source::asset(settings, "file")? {
            Some((root, path)) => {
                let mut ctx = ctx.clone();
                ctx.limits.model.compress_textures = false;
                let (model, _) = super::load_file(root, &path, u32::MAX, &ctx)?;
                texture_frame(&model, &material).ok_or_else(|| SourceError::Setting {
                    param: "material".into(),
                    reason: if material.is_empty() {
                        format!("`{path}` has no material with a base-colour texture")
                    } else {
                        format!("`{path}` has no material `{material}` with a base-colour texture")
                    },
                })??
            }
            None => rgba_frame(
                FrameSize::new(1, 1)?,
                vec![0; 4],
                MediaTime::zero(Timebase::MILLIS),
            )?,
        };
        Ok(Box::new(ModelTextureSource {
            descriptor: self.0.clone(),
            settings: settings.clone(),
            frame: Arc::new(frame),
        }))
    }
}

/// The base-colour texture of `model`'s material `material` (the first that has one
/// for an empty name) as a frame: its full-size level, straight sRGB RGBA8. `None` when
/// no such material has one.
fn texture_frame(
    model: &jstream_media::model::Model,
    material: &str,
) -> Option<Result<VideoFrame, SourceError>> {
    let texture = model
        .materials()
        .iter()
        .filter(|m| material.is_empty() || m.name == material)
        .find_map(|m| m.base_color_texture)?;
    let texture = model.textures().get(texture.texture)?;
    Some((|| {
        let size = FrameSize::new(texture.width(), texture.height())?;
        Ok(rgba_frame(
            size,
            texture.rgba(0).into_owned(),
            MediaTime::zero(Timebase::MILLIS),
        )?)
    })())
}

/// A running `model_texture` source: one still picture.
struct ModelTextureSource {
    descriptor: KindDescriptor,
    settings: Settings,
    frame: Arc<VideoFrame>,
}

impl Source for ModelTextureSource {
    fn frame(&mut self, _at: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        Ok(Arc::clone(&self.frame))
    }

    fn next_change(&self, _at: MediaTime) -> Option<MediaTime> {
        None
    }

    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        match changed_non_live(&self.descriptor, &self.settings, settings) {
            Some(param) => Err(SourceError::NotLive {
                param: param.to_owned(),
            }),
            None => {
                self.settings = settings.clone();
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::texture_frame;
    use jstream_media::model::{
        Material, Model, ModelTexture, ModelVertex, Primitive, TextureColor, TextureRef,
    };

    /// A triangle on a plain material, and one on `screen`, whose base colour is a 2 × 1
    /// texture of a red texel and a half-transparent green one.
    fn model() -> Model {
        let triangle = |material| Primitive {
            vertices: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
                .into_iter()
                .map(|p| ModelVertex::new(p, [0.0, 0.0, 1.0], [0.0, 0.0]))
                .collect(),
            indices: vec![0, 1, 2],
            material,
            names: Vec::new(),
            morph: None,
        };
        let plain = Material {
            name: "plain".into(),
            ..Material::default()
        };
        let screen = Material {
            name: "screen".into(),
            base_color_texture: Some(TextureRef::new(0)),
            ..Material::default()
        };
        let texels = vec![255, 0, 0, 255, 0, 255, 0, 128];
        let texture = ModelTexture::new(2, 1, texels, TextureColor::Srgb).expect("texture");
        Model::new(
            vec![triangle(0), triangle(1)],
            vec![plain, screen],
            vec![texture],
        )
        .expect("model")
    }

    #[test]
    fn a_material_gives_its_base_colour_texture_as_the_file_has_it() {
        let model = model();
        for name in ["screen", ""] {
            let frame = texture_frame(&model, name)
                .expect("a texture")
                .expect("a frame");
            let size = frame.info().size;
            assert_eq!((size.width(), size.height()), (2, 1), "{name:?}");
            assert_eq!(
                &frame.planes()[0].data()[..8],
                &[255, 0, 0, 255, 0, 255, 0, 128],
                "{name:?}"
            );
        }
    }

    #[test]
    fn a_material_without_a_texture_or_name_gives_none() {
        let model = model();
        assert!(texture_frame(&model, "plain").is_none());
        assert!(texture_frame(&model, "missing").is_none());
    }
}
