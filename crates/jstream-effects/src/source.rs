//! Shader sources: a pack's `[[source]]` tables, each a `source` kind whose
//! picture is a program of passes ([`jstream_render::ExternalProgram`]).
//!
//! Each pass's WGSL is the generated header, the source's `common` file and the pass's
//! own file. The header declares `p` (the parameters with a uniform form, at binding 3)
//! and one texture per name the pass reads, in its `inputs` order from binding 4, each
//! with four functions of its name `n`:
//! - `n(uv)`: bilinear, clamped to the edge, premultiplied linear;
//! - `n_wrap(uv)`: the same, repeating;
//! - `n_texel(px)`: one texel, clamped to the image;
//! - `n_size()`: the image's size in pixels.
//!
//! An `audio` source's `audio` input also gets `audio_band(i)` (band `i` of
//! [`AUDIO_BANDS`], 0 to 1) and `audio_wave(i)` (sample `i` of the latest waveform, −1
//! to 1).
//!
//! A `daw` source's `daw` input also gets `daw_mod(i)` (Mod `i` of
//! [`DAW_MODS`], 0 to 1), `daw_bend()` (−1 to 1), `daw_pressure()`, `daw_note(n)` (MIDI
//! note `n`'s held velocity, 0 while up), `daw_hit(n)` (its velocity when it last went
//! down, halving every 100 ms) and `daw_cc(n)` (controller `n`), each 0 to 1 unless
//! said.
//!
//! A cube map named in `cubes` is read as `<name>_cube(dir)`; a key switch as
//! `p.key_<code>` (a WGSL pass may not name `keyboard`). The prelude's `sys` carries the
//! song's position for every source, with nothing to declare.
//!
//! The manifest's `[[source]]` table has an effect's fields (`id`, `name`, `version`,
//! `renames`, `[[source.param]]`) and: `width` and `height` (the defaults of the `width`
//! and `height` settings every shader source has, live, within
//! [`SOURCE_SIDE`](crate::SOURCE_SIDE), 1920 by 1080 when left out); an optional
//! `common` file; `audio` (the `audio` bus and `audio_source` settings, not live); `daw`
//! (the `daw` input, with no setting); `images`, up to [`MAX_IMAGES`](crate::MAX_IMAGES)
//! names of PNG or JPEG files in the pack (each at most [`MAX_IMAGE_BYTES`] and
//! [`MAX_IMAGE_SIDE`] each way), which the `cubes` count towards; `mouse` and `keys`;
//! and 1 to 8 `[[source.pass]]` tables, each an `id`, a `shader`, a `scale` (1/16 to 1,
//! the last pass's 1) and `inputs`, at most 12 names (4 for a GLSL pass, where an empty
//! name is an unbound channel). The names a pass can read are its source's pass IDs,
//! image and cube names, `scene` parameters, and `audio`, `daw` and `keyboard` when the
//! source has them. None may be a name the prelude defines (`sys`, `noise`, `luma` and
//! the rest), or another name plus `_tex`, `_wrap`, `_texel`, `_size` or `_cube`. An
//! error names the file it is in (the `common` file or the pass's) with that file's line.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jstream_protocol::{KindCategory, KindDescriptor, Media, ParamDescriptor, ParamType, Settings};
use jstream_render::{
    ExternalProgram, FIRST_INPUT_BINDING, PROGRAM_PARAMS_BINDING, ProgramImage, ProgramInput,
    ProgramPass,
};
use serde_json::Value;

use crate::error::PackError;
use crate::glsl::{self, Channel, ChannelKind, GlslPass};
use crate::manifest::{
    self, AUDIO_INPUT, DAW_INPUT, KEYBOARD_INPUT, MOUSE_SETTINGS, ParamKind, SOURCE_SIDE,
    SourceSection,
};
use crate::pack::{MAX_SHADER_BYTES, read, real_path};
use crate::shader::{self, FieldType, Layout};

/// How many spectrum bands, and waveform samples, the `audio` input holds: its width.
pub const AUDIO_BANDS: usize = jstream_render::PROGRAM_AUDIO_BANDS;

/// How many Mods the `daw` input holds.
pub const DAW_MODS: usize = jstream_render::PROGRAM_DAW_MODS;

/// The largest image file a source reads.
pub const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;

/// The longest side of an image a source reads, in pixels.
pub const MAX_IMAGE_SIDE: u32 = 2048;

/// The longest side of a cube map's face, in pixels: its six faces are one image of
/// three by two faces.
pub const MAX_CUBE_SIDE: u32 = 1024;

/// One shader source: a `source` kind with the program that draws it.
#[derive(Clone, Debug)]
pub struct ShaderSource {
    descriptor: KindDescriptor,
    passes: Vec<ProgramPass>,
    images: Vec<ProgramImage>,
    /// The parameters with a uniform form, in declaration order.
    uniform_params: Vec<ParamDescriptor>,
    layout: Layout,
    renames: Vec<(String, String)>,
    /// The `scene` parameters, by the slot each fills, in declaration order.
    scenes: Vec<String>,
    audio: bool,
    daw: bool,
    files: Vec<PathBuf>,
}

impl ShaderSource {
    /// Loads `section` from the pack in `dir` (whose canonical path is `root`), with
    /// each pass validated against `prelude`.
    pub(crate) fn load(
        pack_id: &str,
        dir: &Path,
        root: &Path,
        manifest_path: &Path,
        section: SourceSection,
        prelude: &str,
    ) -> Result<Self, PackError> {
        let at = |field: String| format!("source.{}.{field}", section.id);
        let mut files = Vec::new();
        let load_text = |rel: &str, field: String| -> Result<(PathBuf, String), PackError> {
            let path = real_path(dir, root, rel, manifest_path, &field)?;
            let text = read(&path, MAX_SHADER_BYTES)?;
            Ok((path, text))
        };
        let common = match &section.common {
            Some(rel) => Some(load_text(rel, at("common".into()))?),
            None => None,
        };
        files.extend(common.as_ref().map(|(path, _)| path.clone()));
        let mut params: Vec<ParamDescriptor> = vec![
            side("width", "Width", section.width),
            side("height", "Height", section.height),
        ];
        if section.audio {
            params.push(audio_param());
            params.push(audio_source_param());
        }
        let declared: Vec<ParamDescriptor> =
            section.params.iter().map(manifest::descriptor).collect();
        let uniform_params: Vec<ParamDescriptor> = section
            .params
            .iter()
            .zip(&declared)
            .filter(|(p, _)| !matches!(p.ty, ParamKind::Scene))
            .map(|(_, d)| d.clone())
            .collect();
        let scenes: Vec<String> = section
            .params
            .iter()
            .filter(|p| matches!(p.ty, ParamKind::Scene))
            .map(|p| p.id.clone())
            .collect();
        // The settings `mouse` and `keys` add are live uniforms, before the
        // declared ones, so value bindings and channels drive them.
        let mut generated = Vec::new();
        if section.mouse {
            for id in MOUSE_SETTINGS {
                generated.push(mouse_param(id));
            }
        }
        let mut keys = Vec::with_capacity(section.keys.len());
        for (code, label) in &section.keys {
            // The manifest check took every code.
            if let Some(code) = manifest::key_code(code) {
                keys.push(code);
                generated.push(key_param(code, label));
            }
        }
        let mut uniform_params = uniform_params;
        uniform_params.splice(0..0, generated.iter().cloned());
        params.extend(generated);
        params.extend(declared);
        let layout = Layout::new(&uniform_params);
        let params_header = layout.header_at(PROGRAM_PARAMS_BINDING);
        // The images, by name, in the manifest's (sorted) order.
        let mut images = Vec::with_capacity(section.images.len());
        let mut image_index = BTreeMap::new();
        for (name, rel) in &section.images {
            let field = format!("images.{name}");
            let path = real_path(dir, root, rel, manifest_path, &at(field))?;
            images.push(decode(&path)?);
            files.push(path);
            image_index.insert(name.as_str(), images.len() - 1);
        }
        // A cube map is its six faces in one image, three across and two down.
        let mut cubes = BTreeMap::new();
        for (name, faces) in &section.cubes {
            let field = at(format!("cubes.{name}"));
            let mut decoded = Vec::with_capacity(6);
            for rel in faces {
                let path = real_path(dir, root, rel, manifest_path, &field)?;
                decoded.push((decode(&path)?, path.clone()));
                files.push(path);
            }
            images.push(cube_atlas(&decoded)?);
            cubes.insert(name.as_str(), images.len() - 1);
        }
        let pass_index: BTreeMap<&str, usize> = section
            .passes
            .iter()
            .enumerate()
            .map(|(n, p)| (p.id.as_str(), n))
            .collect();
        let mut passes = Vec::with_capacity(section.passes.len());
        // A `common` file goes into the passes of its own language.
        let common_glsl = section.common.as_deref().is_some_and(manifest::is_glsl);
        let glsl_params: Vec<(String, FieldType)> = uniform_params
            .iter()
            .map(|d| (d.id.clone(), FieldType::of(&d.ty)))
            .collect();
        for pass in &section.passes {
            let (path, text) = load_text(&pass.shader, at(format!("pass.{}.shader", pass.id)))?;
            files.push(path.clone());
            let glsl = manifest::is_glsl(&pass.shader);
            let mut header = params_header.clone();
            let mut inputs = Vec::with_capacity(pass.inputs.len());
            let mut channels = Vec::with_capacity(pass.inputs.len());
            for name in &pass.inputs {
                if glsl && name.is_empty() {
                    channels.push(None);
                    continue;
                }
                if glsl && name == KEYBOARD_INPUT && !keys.is_empty() {
                    // Read from the key settings: no texture.
                    channels.push(Some(Channel {
                        name: name.clone(),
                        input: 0,
                        kind: ChannelKind::Keyboard,
                    }));
                    continue;
                }
                let (input, kind) = if let Some(&k) = pass_index.get(name.as_str()) {
                    (ProgramInput::Pass(k), ChannelKind::Pass)
                } else if let Some(&k) = image_index.get(name.as_str()) {
                    (ProgramInput::Image(k), ChannelKind::Image)
                } else if let Some(&k) = cubes.get(name.as_str()) {
                    (ProgramInput::Image(k), ChannelKind::Cube)
                } else if let Some(k) = scenes.iter().position(|s| s == name) {
                    (ProgramInput::Slot(k), ChannelKind::Scene)
                } else if name == AUDIO_INPUT && section.audio {
                    (ProgramInput::Audio, ChannelKind::Audio)
                } else if name == DAW_INPUT && section.daw {
                    // Data, as the audio image is: read as stored, row 0 first.
                    (ProgramInput::Daw, ChannelKind::Audio)
                } else {
                    // The manifest check names every input.
                    return Err(PackError::Manifest {
                        path: manifest_path.to_owned(),
                        at: at(format!("pass.{}.inputs", pass.id)),
                        message: format!("`{name}` names nothing"),
                    });
                };
                let n = inputs.len() as u32;
                header.push_str(&input_header(name, n));
                if kind == ChannelKind::Cube {
                    header.push_str(&cube_header(name));
                }
                if name == AUDIO_INPUT && section.audio {
                    header.push_str(AUDIO_HELPERS);
                }
                if name == DAW_INPUT && section.daw {
                    header.push_str(DAW_HELPERS);
                }
                inputs.push(input);
                channels.push(Some(Channel {
                    name: name.clone(),
                    input: n,
                    kind,
                }));
            }
            let common_path = common.as_ref().map(|(p, _)| p.clone());
            let translated;
            let mut parts: Vec<&str> = Vec::with_capacity(2);
            if glsl {
                let glsl_common = common
                    .as_ref()
                    .filter(|_| common_glsl)
                    .map(|(_, t)| t.as_str());
                translated = glsl::translate(&GlslPass {
                    common: glsl_common,
                    code: &text,
                    channels: &channels,
                    last: passes.len() + 1 == section.passes.len(),
                    params: &glsl_params,
                    mouse: section.mouse,
                    keys: &keys,
                })
                .map_err(|e| PackError::Shader {
                    path: match (&common_path, e.in_common) {
                        (Some(common_path), true) => common_path.clone(),
                        _ => path.clone(),
                    },
                    message: e.text(),
                })?;
                parts.push(&translated);
            } else {
                if let Some((_, common)) = common.as_ref().filter(|_| !common_glsl) {
                    parts.push(common);
                }
                parts.push(&text);
            }
            let wgsl_common = !glsl && parts.len() == 2;
            shader::validate_parts(prelude, &header, &parts).map_err(|(part, message)| {
                let path = match (&common_path, wgsl_common && part == 0) {
                    (Some(common_path), true) => common_path.clone(),
                    _ => path.clone(),
                };
                let message = if glsl {
                    format!("its translation to WGSL fails: {message}")
                } else {
                    message
                };
                PackError::Shader { path, message }
            })?;
            let mut wgsl = header;
            wgsl.push('\n');
            for part in &parts {
                wgsl.push_str(part);
                wgsl.push('\n');
            }
            passes.push(ProgramPass {
                wgsl: wgsl.into(),
                scale: pass.scale as f32,
                inputs,
            });
        }
        let descriptor = KindDescriptor {
            kind_id: format!("{pack_id}/{}", section.id),
            category: KindCategory::Source,
            name: section.name,
            version: section.version,
            video: true,
            audio: false,
            max_outset_px: None,
            params,
        };
        Ok(Self {
            descriptor,
            passes,
            images,
            uniform_params,
            layout,
            renames: section.renames.into_iter().collect(),
            scenes,
            audio: section.audio,
            daw: section.daw,
            files,
        })
    }

    /// The kind ID, `<pack>/<source>`.
    pub fn kind_id(&self) -> &str {
        &self.descriptor.kind_id
    }

    /// The kind's descriptor: a `source`, every parameter live.
    pub fn descriptor(&self) -> &KindDescriptor {
        &self.descriptor
    }

    /// The `scene` parameters, in declaration order: the `n`th fills slot `n`.
    pub fn scene_params(&self) -> &[String] {
        &self.scenes
    }

    /// Whether it hears audio (`audio = true`): it then has the `audio` and
    /// `audio_source` settings, and a pass may read [`ProgramInput::Audio`].
    pub fn hears(&self) -> bool {
        self.audio
    }

    /// Whether it reads what a DAW or MIDI controller is doing (`daw = true`):
    /// a pass may then read [`ProgramInput::Daw`].
    pub fn reads_daw(&self) -> bool {
        self.daw
    }

    /// Where each parameter with a uniform form sits in the `Params` uniform.
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The files it was loaded from besides the manifest: its WGSL and its images.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// The `Params` uniform's bytes for `settings`, complete as the graph stores them.
    pub fn uniforms(&self, settings: &Settings) -> Vec<u8> {
        self.layout.write(&self.uniform_params, settings)
    }

    /// The picture's size for `settings`: its `width` and `height`, each read as its
    /// default when missing or out of range.
    pub fn size(&self, settings: &Settings) -> (u32, u32) {
        let side = |id: &str| {
            let default = self
                .descriptor
                .param(id)
                .and_then(|p| p.default.as_u64())
                .unwrap_or(u64::from(*SOURCE_SIDE.start()));
            let v = settings
                .0
                .get(id)
                .and_then(Value::as_u64)
                .unwrap_or(default);
            let v = u32::try_from(v).unwrap_or(*SOURCE_SIDE.end());
            if SOURCE_SIDE.contains(&v) {
                v
            } else {
                u32::try_from(default).unwrap_or(*SOURCE_SIDE.start())
            }
        };
        (side("width"), side("height"))
    }

    /// Migrates settings stored by version `from` of this kind, as [`crate::Effect::migrate`].
    pub fn migrate(&self, stored: &Settings, from: u32) -> Option<Settings> {
        if from > self.descriptor.version {
            return None;
        }
        let mut out = stored.clone();
        if from < self.descriptor.version {
            for (old, new) in &self.renames {
                if !out.0.contains_key(new)
                    && let Some(value) = out.0.remove(old)
                {
                    out.0.insert(new.clone(), value);
                }
            }
        }
        Some(out)
    }

    /// The program's passes, the picture last.
    pub fn passes(&self) -> &[ProgramPass] {
        &self.passes
    }

    /// A render filter drawing this source's program with `settings`: the first filter
    /// of the source's chain.
    pub fn video_filter(&self, settings: &Settings) -> jstream_render::VideoFilter {
        jstream_render::VideoFilter::program(self.kind_id(), Arc::new(self.clone()), settings)
    }
}

impl ExternalProgram for ShaderSource {
    fn label(&self) -> &str {
        self.kind_id()
    }

    fn passes(&self) -> &[ProgramPass] {
        &self.passes
    }

    fn images(&self) -> &[ProgramImage] {
        &self.images
    }

    fn uniforms(&self, settings: &Settings) -> Vec<u8> {
        ShaderSource::uniforms(self, settings)
    }

    fn size(&self, settings: &Settings) -> (u32, u32) {
        ShaderSource::size(self, settings)
    }
}

/// The header lines for input `n` of a pass, read as `name`.
fn input_header(name: &str, n: u32) -> String {
    let binding = FIRST_INPUT_BINDING + n;
    format!(
        "@group(0) @binding({binding}) var {name}_tex: texture_2d<f32>;\n\
         fn {name}(uv: vec2<f32>) -> vec4<f32> {{ return to_premul_linear(textureSampleLevel({name}_tex, lin, uv, 0.0), input_alpha({n}u)); }}\n\
         fn {name}_wrap(uv: vec2<f32>) -> vec4<f32> {{ return to_premul_linear(textureSampleLevel({name}_tex, rep, uv, 0.0), input_alpha({n}u)); }}\n\
         fn {name}_texel(px: vec2<i32>) -> vec4<f32> {{ let m = vec2<i32>(textureDimensions({name}_tex)) - vec2<i32>(1); return to_premul_linear(textureLoad({name}_tex, clamp(px, vec2<i32>(0), m), 0), input_alpha({n}u)); }}\n\
         fn {name}_size() -> vec2<f32> {{ return vec2<f32>(textureDimensions({name}_tex)); }}\n"
    )
}

/// A cube map input's helper: `<name>_cube(dir)`, the colour its faces show
/// in direction `dir`, premultiplied linear, from the atlas [`cube_atlas`] lays out.
fn cube_header(name: &str) -> String {
    format!(
        "fn {name}_cube(dir: vec3<f32>) -> vec4<f32> {{ \
         let a = abs(dir); var face = 0.0; var st = vec2<f32>(0.0); var m = 1.0; \
         if (a.x >= a.y && a.x >= a.z) {{ m = a.x; face = select(1.0, 0.0, dir.x > 0.0); st = vec2<f32>(select(dir.z, -dir.z, dir.x > 0.0), -dir.y); }} \
         else if (a.y >= a.z) {{ m = a.y; face = select(3.0, 2.0, dir.y > 0.0); st = vec2<f32>(dir.x, select(-dir.z, dir.z, dir.y > 0.0)); }} \
         else {{ m = a.z; face = select(5.0, 4.0, dir.z > 0.0); st = vec2<f32>(select(-dir.x, dir.x, dir.z > 0.0), -dir.y); }} \
         let half = 0.5 / ({name}_size().y * 0.5); \
         let uv = clamp(st / max(m, 1e-6) * 0.5 + 0.5, vec2<f32>(half), vec2<f32>(1.0 - half)); \
         return {name}((vec2<f32>(face % 3.0, floor(face / 3.0)) + uv) / vec2<f32>(3.0, 2.0)); }}\n"
    )
}

/// One image of a cube map's six square faces of one size, `+X −X +Y` across the top
/// and `−Y +Z −Z` across the bottom.
fn cube_atlas(faces: &[(ProgramImage, PathBuf)]) -> Result<ProgramImage, PackError> {
    let side = faces.first().map_or(0, |(f, _)| f.width);
    for (face, path) in faces {
        if face.width != face.height || face.width != side || side > MAX_CUBE_SIDE {
            return Err(PackError::Image {
                path: path.clone(),
                message: format!(
                    "is {}x{}; a cube map's faces are square, all one size, at most {MAX_CUBE_SIDE} pixels",
                    face.width, face.height
                ),
            });
        }
    }
    let (width, height) = (side * 3, side * 2);
    let row = side as usize * 4;
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    for (n, (face, _)) in faces.iter().enumerate() {
        let (fx, fy) = (n % 3, n / 3);
        for y in 0..side as usize {
            let at = ((fy * side as usize + y) * width as usize + fx * side as usize) * 4;
            rgba[at..at + row].copy_from_slice(&face.rgba[y * row..(y + 1) * row]);
        }
    }
    Ok(ProgramImage {
        width,
        height,
        rgba: rgba.into(),
    })
}

/// A mouse setting: `mouse_down` a switch, the rest 0 to 1.
fn mouse_param(id: &str) -> ParamDescriptor {
    let (ty, default, label) = match id {
        "mouse_down" => (ParamType::Bool, Value::from(false), "Mouse down"),
        _ => (
            ParamType::Float {
                min: Some(0.0),
                max: Some(1.0),
                step: None,
                unit: None,
            },
            Value::from(0.5),
            match id {
                "mouse_x" => "Mouse X",
                "mouse_y" => "Mouse Y",
                "click_x" => "Click X",
                _ => "Click Y",
            },
        ),
    };
    ParamDescriptor {
        warning: None,
        id: id.into(),
        ty,
        default,
        label: label.into(),
        description: Some(
            "Shadertoy's iMouse: 0 to 1 across, and up from the bottom. A value binding \
             or a channel can drive it."
                .into(),
        ),
        group: Some("Mouse".into()),
        advanced: false,
        visible_if: None,
        live: true,
    }
}

/// Key `code`'s switch, held while on.
fn key_param(code: u32, label: &str) -> ParamDescriptor {
    ParamDescriptor {
        warning: None,
        id: manifest::key_setting(code),
        ty: ParamType::Bool,
        default: Value::from(false),
        label: label.into(),
        description: Some(format!(
            "Key {code} on Shadertoy's keyboard, held while on. A key chord, a controller or \
             a channel can drive it."
        )),
        group: Some("Keys".into()),
        advanced: false,
        visible_if: None,
        live: true,
    }
}

/// The audio input's helpers: its first row is the spectrum, its second the waveform
/// stored as `0.5 + 0.5 * sample`.
const AUDIO_HELPERS: &str = "fn audio_band(i: i32) -> f32 { return audio_texel(vec2<i32>(i, 0)).r; }\n\
     fn audio_wave(i: i32) -> f32 { return audio_texel(vec2<i32>(i, 1)).r * 2.0 - 1.0; }\n";

/// The `width` or `height` setting, from 16 to 4096 pixels.
fn side(id: &str, label: &str, default: u32) -> ParamDescriptor {
    ParamDescriptor {
        warning: None,
        id: id.into(),
        ty: ParamType::Int {
            min: Some(i64::from(*SOURCE_SIDE.start())),
            max: Some(i64::from(*SOURCE_SIDE.end())),
            step: Some(1),
            unit: Some("px".into()),
        },
        default: Value::from(default),
        label: label.into(),
        description: None,
        group: None,
        advanced: false,
        visible_if: None,
        live: true,
    }
}

/// The `daw` input's helpers, as [`jstream_render::ProgramDaw`] lays its rows out.
const DAW_HELPERS: &str = "fn daw_mod(i: i32) -> f32 { return daw_texel(vec2<i32>(clamp(i, 0, 31), 0)).r; }\n\
     fn daw_bend() -> f32 { return daw_texel(vec2<i32>(32, 0)).r * 2.0 - 1.0; }\n\
     fn daw_pressure() -> f32 { return daw_texel(vec2<i32>(33, 0)).r; }\n\
     fn daw_note(n: i32) -> f32 { return daw_texel(vec2<i32>(n, 1)).r; }\n\
     fn daw_hit(n: i32) -> f32 { return daw_texel(vec2<i32>(n, 1)).g; }\n\
     fn daw_cc(n: i32) -> f32 { return daw_texel(vec2<i32>(n, 2)).r; }\n";

/// The `audio` setting, as the `spectrum` kind has it.
fn audio_param() -> ParamDescriptor {
    ParamDescriptor {
        warning: None,
        id: "audio".into(),
        ty: ParamType::Bus,
        default: Value::Null,
        label: "Audio".into(),
        description: Some(
            "What it hears. None hears the program mix: the master after its filters, as \
             the outputs hear it. A bus is that bus after its fader. Either is silent \
             while no output runs."
                .into(),
        ),
        group: None,
        advanced: false,
        visible_if: None,
        live: false,
    }
}

/// The `audio_source` setting, as the `spectrum` kind has it.
fn audio_source_param() -> ParamDescriptor {
    ParamDescriptor {
        warning: None,
        id: "audio_source".into(),
        ty: ParamType::Source {
            media: Some(Media::Audio),
        },
        default: Value::Null,
        label: "Audio source".into(),
        description: Some(
            "A source to hear instead of the audio above: that source after its own \
             filters, fader, mute and follow, before any bus. Silent while that source \
             isn't playing into the mixer, and while no output runs."
                .into(),
        ),
        group: None,
        advanced: false,
        visible_if: None,
        live: false,
    }
}

/// Decodes the PNG or JPEG at `path` into straight-alpha sRGB RGBA8.
fn decode(path: &Path) -> Result<ProgramImage, PackError> {
    let io = |source| PackError::Io {
        path: path.to_owned(),
        source,
    };
    let size = std::fs::metadata(path).map_err(io)?.len();
    if size > MAX_IMAGE_BYTES {
        return Err(PackError::TooLarge {
            path: path.to_owned(),
            size,
            limit: MAX_IMAGE_BYTES,
        });
    }
    let bytes = std::fs::read(path).map_err(io)?;
    let bad = |message: String| PackError::Image {
        path: path.to_owned(),
        message,
    };
    let (width, height, rgba) = if bytes.starts_with(b"\x89PNG") {
        png_rgba(&bytes).map_err(bad)?
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        jpeg_rgba(&bytes).map_err(bad)?
    } else {
        return Err(bad("is neither a PNG nor a JPEG".into()));
    };
    Ok(ProgramImage {
        width,
        height,
        rgba: rgba.into(),
    })
}

fn check_side(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE {
        return Err(format!(
            "is {width}x{height}; a source's images are 1 to {MAX_IMAGE_SIDE} pixels each way"
        ));
    }
    Ok(())
}

fn png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (width, height) = (reader.info().width, reader.info().height);
    check_side(width, height)?;
    let len = reader
        .output_buffer_size()
        .ok_or_else(|| "its frame size overflows".to_owned())?;
    let mut buf = vec![0; len];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err("its palette was not expanded".into()),
    };
    let row = width as usize * channels;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for line in buf.chunks(info.line_size.max(1)).take(height as usize) {
        let pixels = line
            .get(..row)
            .ok_or_else(|| "a scanline is short".to_owned())?;
        for px in pixels.chunks_exact(channels) {
            rgba.extend_from_slice(&match *px {
                [l] => [l, l, l, 0xff],
                [l, a] => [l, l, l, a],
                [r, g, b] => [r, g, b, 0xff],
                [r, g, b, a] => [r, g, b, a],
                _ => return Err("a pixel has no channels".into()),
            });
        }
    }
    if rgba.len() != width as usize * height as usize * 4 {
        return Err("it is truncated".into());
    }
    Ok((width, height, rgba))
}

fn jpeg_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    let max = MAX_IMAGE_SIDE as usize;
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(max)
        .set_max_height(max);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(Cursor::new(bytes), options);
    decoder.decode_headers().map_err(|e| e.to_string())?;
    let info = decoder
        .info()
        .ok_or_else(|| "it has no image header".to_owned())?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    check_side(width, height)?;
    let rgba = decoder.decode().map_err(|e| e.to_string())?;
    if rgba.len() != width as usize * height as usize * 4 {
        return Err("the decoder returned the wrong number of pixels".into());
    }
    Ok((width, height, rgba))
}
