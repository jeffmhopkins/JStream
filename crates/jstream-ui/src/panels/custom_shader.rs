//! Custom shaders (#1232): a video filter written as WGSL right in the Filters window.
//! Under the hood each one is an effect pack (ADR-0093, ADR-0097) with one effect,
//! `shader`, in `shader.wgsl`, written with `pack.write`, so it has a pack's validation,
//! limits and GPU-hang quarantine (ADR-0087), and shows in Add filter as a kind of its
//! own for any other item.
//!
//! A shader source (ADR-0135) is the same editor from Add source: a pack with one
//! `[[source]]`, `shader`, of one pass in `shader.wgsl` ([`Mode::Source`]). Its
//! `// @size`, `// @feedback`, `// @audio` and `// @daw` lines and `scene` settings
//! make the source's size, its last frame, its audio, the DAW data it reads (ADR-0304)
//! and the scenes it reads ([`source_toml`]).
//!
//! The shader file is the whole of it. Its `// @name` line names the pack and its
//! effect, and each `// @param` line declares one setting, which becomes a field of
//! `p` in the shader and an ordinary filter setting: a slider, a switch, a choice or a
//! colour, animatable and settable over MCP. [`effect_toml`] makes the manifest from
//! those lines, so a person edits one file and an agent following the same
//! [`TEMPLATE`] writes a pack this editor opens.
//!
//! [`ShaderEditor`] is the editor: the shader's text with its line numbers, compiled
//! with `pack.write` a moment after each change. The engine keeps drawing the last good
//! version while the text has a problem, and the problem shows under the text with its
//! line marked. Everything else here is plain functions, tested natively.
//!
//! Docs: docs/UI-FEATURES.md#filters

use crate::app::SessionContext;
use crate::dialog::Modal;
use crate::panels::shader_library::{self, HearsPicker, LibraryPanel, Picked};
use crate::store::{Studio, query};
use jstream_control::protocol::{
    Action, Call, PackContent, PackFile, PackFileInfo, PackInfo, Query, QueryResult, SourceId,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::time::Duration;

/// How long after the last keystroke the editor compiles.
pub const COMPILE_AFTER: Duration = Duration::from_millis(400);

/// The spaces Tab puts in.
const INDENT: &str = "    ";

/// The effect's ID in every custom shader's pack, so its kind is `<pack>/shader`.
pub const EFFECT: &str = "shader";

/// The shader's file in the pack.
pub const SHADER_FILE: &str = "shader.wgsl";

/// The file a Shadertoy shader is in (ADR-0301): text that defines `mainImage`.
pub const GLSL_FILE: &str = "shader.glsl";

/// The channel a Shadertoy shader reads its declared keys through (ADR-0297).
const KEYBOARD: &str = "keyboard";

/// The settings `// @mouse` adds (ADR-0297), as the engine names them.
const MOUSE_SETTINGS: [&str; 5] = ["mouse_x", "mouse_y", "mouse_down", "click_x", "click_y"];

/// The most `// @key` lines a shader has, as the engine allows.
const MAX_KEYS: usize = 32;

/// The most channels a Shadertoy shader reads, `iChannel0` to `iChannel3`.
const CHANNELS: usize = 4;

/// Whether `text` is a Shadertoy shader (ADR-0301): GLSL that defines
/// `void mainImage(…)`, which the editor writes as [`GLSL_FILE`] for a shader source.
pub fn is_shadertoy(text: &str) -> bool {
    text.lines().any(|line| {
        line.trim_start()
            .strip_prefix("void")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .and_then(|rest| rest.trim_start().strip_prefix("mainImage"))
            .is_some_and(|rest| rest.trim_start().starts_with('('))
    })
}

/// The file `text` is written as: [`GLSL_FILE`] for a Shadertoy shader, else
/// [`SHADER_FILE`].
pub fn shader_file(text: &str) -> &'static str {
    if is_shadertoy(text) {
        GLSL_FILE
    } else {
        SHADER_FILE
    }
}

/// The manifest's file in the pack.
pub const MANIFEST_FILE: &str = "effect.toml";

/// What a new custom shader's pack ID starts with, before its number.
pub const PACK_PREFIX: &str = "custom-";

/// The name a shader with no `// @name` line gets.
pub const DEFAULT_NAME: &str = "Custom shader";

/// The name a shader source with no `// @name` line gets.
pub const DEFAULT_SOURCE_NAME: &str = "Shader source";

/// The name a shader source's `// @feedback` line reads its last frame by: its one
/// pass's ID, which the pass reads back (ADR-0093 decision 2).
pub const PREVIOUS: &str = "previous";

/// A shader source's sides, in pixels, as the engine takes them (ADR-0093 decision 2).
const SIDE: std::ops::RangeInclusive<u32> = 16..=4096;

/// The settings every shader source has already, which a `// @param` can't declare.
const SOURCE_SETTINGS: [&str; 4] = ["width", "height", "audio", "audio_source"];

/// What a custom shader's pack makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A video filter, from Add filter: one `[[effect]]`.
    Filter,
    /// A shader source, from Add source: one `[[source]]` of one pass (ADR-0135).
    Source,
}

/// The longest name the engine takes for a pack or an effect (its `check_name`).
const MAX_NAME: usize = 64;

/// A new custom shader's text: a tint over the input, with one setting of each common
/// type, and the built-ins a shader can use.
pub const TEMPLATE: &str = r#"// @name Custom shader
//
// Each `// @param` line is one setting, read in the shader as `p.<id>`:
//   // @param <id> float <min>..<max> = <default> "Label"
//   // @param <id> int <min>..<max> = <default> "Label"
//   // @param <id> bool = true "Label"            (a u32: 1 is on)
//   // @param <id> color = #rrggbbaa "Label"      (a vec4, linear light, straight alpha)
//   // @param <id> enum a|b|c = a "Label"         (a u32: the option's index)
// Give a setting a new ID with a `// @renamed <old> <new>` line: the pack records the
// rename, and every filter of it, and Save as pack…, carry the value over. Never delete
// the line: each one is a version.
//
// Built in: src(uv) is the input at uv (premultiplied linear light), texel(px) one of
// its pixels, frame.in_size and frame.out_size the sizes in pixels, frame.time the
// seconds on the media clock, and in.uv this pixel, (0, 0) top left. The song, from a
// DAW's clock over JTunnel or a MIDI clock: frame.beat (quarter notes),
// frame.beat_phase and frame.bar_phase (0 to 1), frame.bar, frame.bpm and frame.playing.
//
// @param amount float 0..1 = 0.5 "Amount"
// @param tint color = #ff9a3cff "Tint"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = src(in.uv);
    let tinted = vec4<f32>(c.rgb * p.tint.rgb, c.a);
    return mix(c, tinted, p.amount);
}
"#;

/// A new shader source's text (ADR-0135): moving bands between two colours, with the
/// lines a source adds to a filter's.
pub const SOURCE_TEMPLATE: &str = r#"// @name Shader source
// @size 1920x1080
//
// Each `// @param` line is one setting, read in the shader as `p.<id>`:
//   // @param <id> float <min>..<max> = <default> "Label"
//   // @param <id> int <min>..<max> = <default> "Label"
//   // @param <id> bool = true "Label"            (a u32: 1 is on)
//   // @param <id> color = #rrggbbaa "Label"      (a vec4, linear light, straight alpha)
//   // @param <id> enum a|b|c = a "Label"         (a u32: the option's index)
//   // @param <id> scene "Label"                  (read as <id>(uv): that scene's picture)
// `// @size <w>x<h>` is the size it starts at (16 to 4096 px a side); Width and Height
// change it later. `// @feedback` lets it read its own last frame as previous(uv)
// (transparent at first), for trails. `// @audio` gives it Audio settings, and
// audio_band(i) (64 bands, 0 to 1), audio_wave(i), sys.level, sys.peak and sys.onset.
// `// @daw` lets it read what a DAW or MIDI controller is doing, each 0 to 1: daw_mod(i)
// (a JTunnel sender's Mod i + 1, i from 0 to 31), daw_note(n) (MIDI note n's held
// velocity), daw_hit(n) (its velocity when struck, halving every 100 ms), daw_cc(n),
// daw_bend() (-1 to 1) and daw_pressure().
// Give a setting a new ID with a `// @renamed <old> <new>` line; never delete the line.
//
// Built in: sys.size is the picture's size in pixels, sys.time the seconds since it was
// last shown, sys.clock the media clock's, sys.frame the frames since, and in.uv this
// pixel, (0, 0) top left. The song, from a DAW's clock over JTunnel or a MIDI clock:
// sys.beat (quarter notes), sys.beat_phase and sys.bar_phase (0 to 1), sys.bar,
// sys.bpm and sys.playing (1 or 0). Return premultiplied linear light. For a 3D scene's
// sky, size it 2:1 and draw what sky_dir(in.uv) looks toward (y up, -z ahead); then
// pick it as an environment light's Image.
//
// Or paste a Shadertoy shader (GLSL with mainImage) over all of this: it runs as is.
// `// @iChannel<n> <name>` lines say what iChannel0 to 3 read: previous (its last
// frame), audio, keyboard or a scene setting. Settings read by their IDs, as `speed`.
// `// @mouse` gives it Mouse settings, which iMouse reads; each `// @key <code> "Label"`
// line (32 is Space) a switch the keyboard channel reads as that key.
//
// @param speed float 0..4 = 1 "Speed"
// @param color_a color = #1b3a8cff "Colour A"
// @param color_b color = #ff5c8aff "Colour B"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let t = sys.time * p.speed;
    let wave = 0.5 + 0.5 * sin(in.uv.x * 6.2832 + t) * cos(in.uv.y * 3.1416 - t * 0.7);
    let c = mix(p.color_a, p.color_b, wave);
    return vec4<f32>(c.rgb * c.a, c.a);
}
"#;

/// A setting's type and constraints, as a `// @param` line declares them.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    /// `float <min>..<max> = <default>`; the range is optional.
    Float {
        /// The default.
        default: f64,
        /// The range, when given.
        range: Option<(f64, f64)>,
    },
    /// `int <min>..<max> = <default>`; the range is optional.
    Int {
        /// The default.
        default: i64,
        /// The range, when given.
        range: Option<(i64, i64)>,
    },
    /// `bool = <true|false>`.
    Bool {
        /// The default.
        default: bool,
    },
    /// `color = #rrggbb` or `#rrggbbaa`; eight digits give it an alpha.
    Color {
        /// The default, as written.
        default: String,
    },
    /// `enum a|b|c = a`.
    Enum {
        /// The options' values, in order.
        options: Vec<String>,
        /// The default option.
        default: String,
    },
    /// `scene`, with no default: a shader source reads the scene it names as `<id>(uv)`
    /// (ADR-0093 decision 2). A filter can't have one.
    Scene,
}

/// One `// @param` line.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// Its ID, a WGSL field name.
    pub id: String,
    /// Its label: the quoted text, or the ID read as words.
    pub label: String,
    /// Its type.
    pub kind: ParamKind,
}

/// What a shader's annotations declare.
#[derive(Clone, Debug, PartialEq)]
pub struct Declared {
    /// The pack's and the effect's name.
    pub name: String,
    /// The settings, in order.
    pub params: Vec<Param>,
    /// Each `// @renamed <old> <new>` line, in order: a setting saved under `old` is
    /// read as `new` (ADR-0025 › Versioning a kind).
    pub renames: Vec<(String, String)>,
    /// A shader source's `// @size <w>x<h>`: its Width and Height defaults.
    pub size: Option<(u32, u32)>,
    /// A shader source's `// @feedback`: it reads its last frame as [`PREVIOUS`].
    pub feedback: bool,
    /// A shader source's `// @audio`: it hears a bus or a source.
    pub audio: bool,
    /// A Shadertoy shader's `// @iChannel<n> <name>` lines (ADR-0301): what each of
    /// `iChannel0` to `iChannel3` reads ([`PREVIOUS`], `audio`, `daw` or a `scene` setting), or
    /// `None` for a channel no line names. Empty without such lines.
    pub channels: Vec<Option<String>>,
    /// A shader source's `// @daw`: it reads the DAW data image (ADR-0304).
    pub daw: bool,
    /// A shader source's `// @mouse` (ADR-0297): it has the pointer's settings, which
    /// a Shadertoy shader reads as `iMouse`.
    pub mouse: bool,
    /// A shader source's `// @key <code> "Label"` lines (ADR-0297): each key a switch
    /// setting `key_<code>`, which a Shadertoy shader reads through the `keyboard`
    /// channel. In order.
    pub keys: Vec<(u32, String)>,
}

impl Declared {
    /// The effect's version: 1, and one more for each `@renamed` line, so each rename
    /// moves the settings saved before it.
    pub fn version(&self) -> usize {
        1 + self.renames.len()
    }
}

/// A problem with one annotation, at a line of the shader (from 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineError {
    /// The line, from 1.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl std::fmt::Display for LineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// The text of a line comment, or `None` for a line that isn't one.
fn comment(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("//").map(str::trim)
}

/// Whether `id` is a parameter ID the engine takes: a WGSL field name of `a-z`, `0-9`
/// and single `_`, starting with a letter, at most 32 characters.
fn good_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && !id.ends_with('_')
        && !id.contains("__")
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `id` read as words: `edge_width` is "Edge width".
fn words(id: &str) -> String {
    let text = id.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

/// Splits a trailing `"Label"` off `rest`.
fn split_label(rest: &str) -> Result<(&str, Option<String>), String> {
    let rest = rest.trim_end();
    if !rest.ends_with('"') {
        return Ok((rest, None));
    }
    let body = &rest[..rest.len() - 1];
    let Some(open) = body.rfind('"') else {
        return Err("a label is in double quotes: \"Label\"".into());
    };
    let label = body[open + 1..].trim();
    if label.is_empty() {
        return Err("a label is not empty".into());
    }
    if label.chars().count() > MAX_NAME {
        return Err(format!("a label is at most {MAX_NAME} characters"));
    }
    Ok((&body[..open], Some(label.to_owned())))
}

/// A `<min>..<max>` range.
fn range<T: std::str::FromStr + PartialOrd + Copy>(text: &str) -> Result<(T, T), String> {
    let (lo, hi) = text
        .split_once("..")
        .ok_or_else(|| "a range is `<min>..<max>`".to_owned())?;
    let num = |s: &str| {
        s.trim()
            .parse::<T>()
            .map_err(|_| format!("`{}` is not a number of this type", s.trim()))
    };
    let (lo, hi) = (num(lo)?, num(hi)?);
    if lo >= hi {
        return Err("a range's min is below its max".into());
    }
    Ok((lo, hi))
}

/// Whether `text` is `#rrggbb` or `#rrggbbaa`.
fn good_color(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Parses the body of one `@param` line, after `@param`.
fn param(body: &str) -> Result<Param, String> {
    let (body, label) = split_label(body)?;
    if let [id, "scene"] = body.split_whitespace().collect::<Vec<_>>()[..]
        && !body.contains('=')
    {
        if !good_id(id) {
            return Err(format!(
                "`{id}` is not a setting ID: lower-case letters, digits and single `_`, \
                 starting with a letter, at most 32 characters"
            ));
        }
        return Ok(Param {
            id: id.to_owned(),
            label: label.unwrap_or_else(|| words(id)),
            kind: ParamKind::Scene,
        });
    }
    let (spec, default) = body
        .split_once('=')
        .ok_or_else(|| "a setting has a default: `= <value>`".to_owned())?;
    let default = default.trim();
    if default.is_empty() {
        return Err("a setting has a default: `= <value>`".into());
    }
    let mut words_in = spec.split_whitespace();
    let id = words_in
        .next()
        .ok_or_else(|| "`@param` is followed by the setting's ID".to_owned())?;
    if !good_id(id) {
        return Err(format!(
            "`{id}` is not a setting ID: lower-case letters, digits and single `_`, \
             starting with a letter, at most 32 characters"
        ));
    }
    let ty = words_in.next().ok_or_else(|| {
        "the ID is followed by a type: float, int, bool, color, enum or scene".to_owned()
    })?;
    let extra = words_in.next();
    if words_in.next().is_some() {
        return Err("too many words before `=`".into());
    }
    let kind = match ty {
        "float" => {
            let default: f64 = default
                .parse()
                .ok()
                .filter(|d: &f64| d.is_finite())
                .ok_or_else(|| format!("`{default}` is not a number"))?;
            let range = extra.map(range::<f64>).transpose()?;
            if let Some((lo, hi)) = range
                && !(lo..=hi).contains(&default)
            {
                return Err("the default is inside the range".into());
            }
            ParamKind::Float { default, range }
        }
        "int" => {
            let default: i64 = default
                .parse()
                .ok()
                .filter(|d| i32::try_from(*d).is_ok())
                .ok_or_else(|| format!("`{default}` is not a whole number an i32 holds"))?;
            let range = extra.map(range::<i64>).transpose()?;
            if let Some((lo, hi)) = range {
                if i32::try_from(lo).is_err() || i32::try_from(hi).is_err() {
                    return Err("an int's range is inside an i32".into());
                }
                if !(lo..=hi).contains(&default) {
                    return Err("the default is inside the range".into());
                }
            }
            ParamKind::Int { default, range }
        }
        "bool" => {
            if extra.is_some() {
                return Err("a bool has no range: `bool = true`".into());
            }
            let default = match default {
                "true" => true,
                "false" => false,
                _ => return Err("a bool's default is `true` or `false`".into()),
            };
            ParamKind::Bool { default }
        }
        "color" => {
            if extra.is_some() {
                return Err("a color has no range: `color = #rrggbbaa`".into());
            }
            if !good_color(default) {
                return Err("a color's default is `#rrggbb` or `#rrggbbaa`".into());
            }
            ParamKind::Color {
                default: default.to_ascii_lowercase(),
            }
        }
        "enum" => {
            let options: Vec<String> = extra
                .ok_or_else(|| "an enum lists its options: `enum a|b|c = a`".to_owned())?
                .split('|')
                .map(str::to_owned)
                .collect();
            for (at, o) in options.iter().enumerate() {
                if !good_id(o) {
                    return Err(format!(
                        "`{o}` is not an option: lower-case letters, digits and single `_`"
                    ));
                }
                if options[..at].contains(o) {
                    return Err(format!("`{o}` is listed twice"));
                }
            }
            if !options.iter().any(|o| o == default) {
                return Err(format!("the default `{default}` is not one of the options"));
            }
            ParamKind::Enum {
                options,
                default: default.to_owned(),
            }
        }
        "scene" => return Err("a scene setting has no default: `scene \"Label\"`".into()),
        other => {
            return Err(format!(
                "`{other}` is not a type: float, int, bool, color, enum or scene"
            ));
        }
    };
    Ok(Param {
        id: id.to_owned(),
        label: label.unwrap_or_else(|| words(id)),
        kind,
    })
}

/// Reads a custom shader filter's `// @name` and `// @param` lines: [`declared_as`] a
/// [`Mode::Filter`].
pub fn declared(wgsl: &str) -> Result<Declared, LineError> {
    declared_as(wgsl, Mode::Filter)
}

/// `<w>x<h>`, each side within [`SIDE`].
fn size(text: &str) -> Result<(u32, u32), String> {
    let bad = || {
        format!(
            "a size is `// @size <width>x<height>`, {} to {} pixels a side",
            SIDE.start(),
            SIDE.end()
        )
    };
    let (w, h) = text.split_once('x').ok_or_else(bad)?;
    let side = |t: &str| {
        t.trim()
            .parse::<u32>()
            .ok()
            .filter(|n| SIDE.contains(n))
            .ok_or_else(bad)
    };
    Ok((side(w)?, side(h)?))
}

/// Reads a shader's `// @name`, `// @param` and `// @renamed` lines, and for a
/// [`Mode::Source`] its `// @size`, `// @feedback`, `// @audio` and `// @daw` lines. Every other
/// line, comments included, is the shader's own; naga checks it when the pack loads.
pub fn declared_as(wgsl: &str, mode: Mode) -> Result<Declared, LineError> {
    let mut name = None;
    let mut params: Vec<Param> = Vec::new();
    let mut renames: Vec<(String, String, usize)> = Vec::new();
    let mut size_at: Option<(u32, u32)> = None;
    let mut feedback = false;
    let mut audio = false;
    let glsl = is_shadertoy(wgsl);
    let mut channels: Vec<Option<(String, usize)>> = Vec::new();
    let mut daw = false;
    let mut mouse = false;
    let mut keys: Vec<(u32, String)> = Vec::new();
    for (at, line) in wgsl.lines().enumerate() {
        let fail = |message: String| LineError {
            line: at + 1,
            message,
        };
        let Some(text) = comment(line) else {
            continue;
        };
        // A source's own lines: a word after `@`, alone or with a value.
        let source_line = ["@size", "@feedback", "@audio", "@daw", "@mouse", "@key"]
            .into_iter()
            .find(|tag| {
                text.strip_prefix(tag)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            });
        if let Some(rest) = text.strip_prefix("@iChannel") {
            let (n, name) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let Some(n) = n.parse::<usize>().ok().filter(|n| *n < CHANNELS) else {
                return Err(fail(
                    "a channel line is `// @iChannel<0 to 3> <previous, audio, daw or a scene setting>`"
                        .into(),
                ));
            };
            if mode == Mode::Filter || !glsl {
                return Err(fail(format!(
                    "`@iChannel{n}` is for a Shadertoy shader (one that defines `mainImage`) in a \
                     shader source"
                )));
            }
            let name = name.trim();
            if name.is_empty() || name.contains(char::is_whitespace) {
                return Err(fail(format!(
                    "`@iChannel{n}` names what it reads: previous, audio, daw or a scene setting"
                )));
            }
            if channels.len() <= n {
                channels.resize(n + 1, None);
            }
            if channels[n].is_some() {
                return Err(fail(format!("the shader has one `@iChannel{n}` line")));
            }
            if channels.iter().flatten().any(|(c, _)| c == name) {
                return Err(fail(format!("another channel reads `{name}`")));
            }
            channels[n] = Some((name.to_owned(), at + 1));
            if name == PREVIOUS {
                feedback = true;
            } else if name == "audio" {
                audio = true;
            } else if name == "daw" {
                daw = true;
            }
        } else if let Some(tag) = source_line {
            if mode == Mode::Filter {
                return Err(fail(format!(
                    "`{tag}` is for a shader source, from Add source; a filter draws over its input"
                )));
            }
            let rest = text[tag.len()..].trim();
            match tag {
                "@size" => {
                    if size_at.is_some() {
                        return Err(fail("the shader has one `@size` line".into()));
                    }
                    size_at = Some(size(rest).map_err(fail)?);
                }
                "@key" => {
                    let (body, label) = split_label(rest).map_err(fail)?;
                    let code = body
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|c| *c <= 255 && c.to_string() == body.trim())
                        .ok_or_else(|| {
                            fail(
                                "a key line is `// @key <code, 0 to 255> \"Label\"`, the code \
                                 as Shadertoy's keyboard numbers it (32 is Space)"
                                    .into(),
                            )
                        })?;
                    if keys.iter().any(|(c, _)| *c == code) {
                        return Err(fail(format!("another `@key` line reads key {code}")));
                    }
                    if keys.len() >= MAX_KEYS {
                        return Err(fail(format!("a shader reads at most {MAX_KEYS} keys")));
                    }
                    keys.push((code, label.unwrap_or_else(|| format!("Key {code}"))));
                }
                _ if !rest.is_empty() => {
                    return Err(fail(format!(
                        "`{tag}` is a line of its own, with nothing after it"
                    )));
                }
                "@feedback" => feedback = true,
                "@daw" => daw = true,
                "@mouse" => mouse = true,
                _ => audio = true,
            }
        } else if let Some(rest) = text.strip_prefix("@name") {
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let rest = rest.trim();
            if name.is_some() {
                return Err(fail("the shader has one `@name` line".into()));
            }
            if rest.is_empty() || rest.chars().count() > MAX_NAME {
                return Err(fail(format!("a name is 1 to {MAX_NAME} characters")));
            }
            if rest.chars().any(char::is_control) {
                return Err(fail("a name has no control characters".into()));
            }
            name = Some(rest.to_owned());
        } else if let Some(rest) = text.strip_prefix("@param") {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let p = param(rest).map_err(fail)?;
            match mode {
                Mode::Filter if p.kind == ParamKind::Scene => {
                    return Err(fail(
                        "a filter reads its input, not a scene setting; a shader source from \
                         Add source can"
                            .into(),
                    ));
                }
                Mode::Source if SOURCE_SETTINGS.contains(&p.id.as_str()) => {
                    return Err(fail(format!(
                        "every shader source has a `{}` setting already",
                        p.id
                    )));
                }
                Mode::Source if p.id == PREVIOUS && p.kind == ParamKind::Scene => {
                    return Err(fail(format!(
                        "`{PREVIOUS}` names the source's last frame, so a scene setting can't"
                    )));
                }
                _ => {}
            }
            if params.iter().any(|q| q.id == p.id) {
                return Err(fail(format!("another setting is called `{}`", p.id)));
            }
            if params.len() >= 64 {
                return Err(fail("a shader has at most 64 settings".into()));
            }
            params.push(p);
        } else if let Some(rest) = text.strip_prefix("@renamed") {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let ids: Vec<&str> = rest.split_whitespace().collect();
            let [old, new] = ids[..] else {
                return Err(fail("a rename is `// @renamed <old id> <new id>`".into()));
            };
            if !good_id(old) || !good_id(new) || old == new {
                return Err(fail(
                    "a rename names two different setting IDs: `// @renamed <old id> <new id>`"
                        .into(),
                ));
            }
            if renames.iter().any(|(o, _, _)| o == old) {
                return Err(fail(format!("`{old}` is already renamed")));
            }
            if renames.len() >= 32 {
                return Err(fail("a shader has at most 32 renames".into()));
            }
            renames.push((old.to_owned(), new.to_owned(), at + 1));
        }
    }
    // Checked against every setting, wherever its line is.
    for (old, new, line) in &renames {
        let fail = |message: String| LineError {
            line: *line,
            message,
        };
        if params.iter().any(|p| p.id == *old) {
            return Err(fail(format!(
                "`{old}` is still a setting: a renamed ID is no longer declared"
            )));
        }
        if !params.iter().any(|p| p.id == *new) {
            return Err(fail(format!(
                "`{new}` is not a setting; after another rename, point this line at the newest ID"
            )));
        }
    }
    // A channel reads its last frame, the audio or a scene setting, wherever its line is.
    for (name, line) in channels.iter().flatten() {
        let scene = params
            .iter()
            .any(|p| p.id == *name && p.kind == ParamKind::Scene);
        let keyboard = name == KEYBOARD && !keys.is_empty();
        if name != PREVIOUS && name != "audio" && name != "daw" && !scene && !keyboard {
            return Err(LineError {
                line: *line,
                message: if name == KEYBOARD {
                    "the keyboard reads the keys `// @key <code> \"Label\"` lines declare; \
                     this shader has none"
                        .into()
                } else {
                    format!(
                        "`{name}` is not previous, audio, daw, keyboard or a `scene` setting \
                         this shader declares"
                    )
                },
            });
        }
    }
    // The settings `@mouse` and `@key` add are not declared again.
    for p in &params {
        let mouse_setting = mouse && MOUSE_SETTINGS.contains(&p.id.as_str());
        let key_setting = keys.iter().any(|(c, _)| p.id == format!("key_{c}"));
        if mouse_setting || key_setting {
            return Err(LineError {
                line: 1,
                message: format!(
                    "`{}` is a setting `@mouse` or `@key` adds; give yours another ID",
                    p.id
                ),
            });
        }
    }
    if glsl && mode == Mode::Filter {
        return Err(LineError {
            line: 1,
            message: "a Shadertoy shader (one that defines `mainImage`) makes a picture: add it \
                      from Add source › Shader, and give it a `scene` setting on a channel to \
                      read a scene"
                .into(),
        });
    }
    let fallback = match mode {
        Mode::Filter => DEFAULT_NAME,
        Mode::Source => DEFAULT_SOURCE_NAME,
    };
    Ok(Declared {
        name: name.unwrap_or_else(|| fallback.to_owned()),
        params,
        renames: renames.into_iter().map(|(o, n, _)| (o, n)).collect(),
        size: size_at,
        feedback,
        audio,
        channels: channels
            .into_iter()
            .map(|c| c.map(|(name, _)| name))
            .collect(),
        daw,
        mouse,
        keys,
    })
}

/// `text` as a TOML basic string.
fn toml_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A float as TOML writes it: always with a `.` or an exponent.
fn toml_float(n: f64) -> String {
    let text = format!("{n:?}");
    if text.contains(['.', 'e', 'E']) {
        text
    } else {
        format!("{text}.0")
    }
}

/// The `[[<table>.param]]` tables of `params`, `table` being `effect` or `source`.
fn params_toml(table: &str, params: &[Param]) -> String {
    let mut out = String::new();
    for p in params {
        out.push_str(&format!(
            "\n[[{table}.param]]\nid = {}\nlabel = {}\n",
            toml_string(&p.id),
            toml_string(&p.label)
        ));
        match &p.kind {
            ParamKind::Float { default, range } => {
                out.push_str(&format!(
                    "type = \"float\"\ndefault = {}\n",
                    toml_float(*default)
                ));
                if let Some((lo, hi)) = range {
                    out.push_str(&format!(
                        "min = {}\nmax = {}\n",
                        toml_float(*lo),
                        toml_float(*hi)
                    ));
                }
            }
            ParamKind::Int { default, range } => {
                out.push_str(&format!("type = \"int\"\ndefault = {default}\n"));
                if let Some((lo, hi)) = range {
                    out.push_str(&format!("min = {lo}\nmax = {hi}\n"));
                }
            }
            ParamKind::Bool { default } => {
                out.push_str(&format!("type = \"bool\"\ndefault = {default}\n"));
            }
            ParamKind::Color { default } => {
                out.push_str(&format!(
                    "type = \"color\"\ndefault = {}\nalpha = {}\n",
                    toml_string(default),
                    default.len() == 9
                ));
            }
            ParamKind::Enum { options, default } => {
                out.push_str(&format!(
                    "type = \"enum\"\ndefault = {}\n",
                    toml_string(default)
                ));
                for o in options {
                    out.push_str(&format!(
                        "\n[[{table}.param.options]]\nvalue = {}\nlabel = {}\n",
                        toml_string(o),
                        toml_string(&words(o))
                    ));
                }
            }
            ParamKind::Scene => out.push_str("type = \"scene\"\n"),
        }
    }
    out
}

/// The `renames = { … }` line of `declared`, or nothing without renames.
fn renames_toml(declared: &Declared) -> String {
    if declared.renames.is_empty() {
        return String::new();
    }
    let pairs: Vec<String> = declared
        .renames
        .iter()
        .map(|(old, new)| format!("{old} = {}", toml_string(new)))
        .collect();
    format!("renames = {{ {} }}\n", pairs.join(", "))
}

/// The `effect.toml` for pack `pack` with these declarations: one effect, `shader`,
/// drawn by `shader.wgsl`, at [`Declared::version`] with its renames.
pub fn effect_toml(pack: &str, declared: &Declared) -> String {
    let name = toml_string(&declared.name);
    let mut out = format!(
        "# Made by the Custom shader editor from the `// @` lines of {SHADER_FILE}.\n\
         [pack]\nid = {}\nname = {name}\n\n[[effect]]\nid = \"{EFFECT}\"\nname = {name}\n\
         version = {}\nshader = \"{SHADER_FILE}\"\n",
        toml_string(pack),
        declared.version()
    );
    out.push_str(&renames_toml(declared));
    out.push_str(&params_toml("effect", &declared.params));
    out
}

/// The `effect.toml` for shader source pack `pack` (ADR-0135): one source, `shader`, at
/// the `// @size` given (1920 × 1080 without one), hearing audio for `// @audio` and
/// reading the DAW data for `// @daw`, of one pass, [`PREVIOUS`], drawn by
/// `shader.wgsl`. The pass reads itself for `// @feedback`, `audio` for `// @audio`,
/// `daw` for `// @daw` and each `scene` setting.
pub fn source_toml(pack: &str, declared: &Declared) -> String {
    source_toml_of(pack, declared, SHADER_FILE)
}

/// [`source_toml`] for a source drawn by `file`: [`SHADER_FILE`], or [`GLSL_FILE`] for a
/// Shadertoy shader, whose `// @iChannel<n>` lines, when it has any, are its inputs in
/// channel order, an unnamed channel an empty name.
pub fn source_toml_of(pack: &str, declared: &Declared, file: &str) -> String {
    let name = toml_string(&declared.name);
    let (width, height) = declared.size.unwrap_or((1920, 1080));
    let mut out = format!(
        "# Made by the Custom shader editor from the `// @` lines of {file}.\n\
         [pack]\nid = {}\nname = {name}\n\n[[source]]\nid = \"{EFFECT}\"\nname = {name}\n\
         version = {}\nwidth = {width}\nheight = {height}\n",
        toml_string(pack),
        declared.version()
    );
    if declared.audio {
        out.push_str("audio = true\n");
    }
    if declared.daw {
        out.push_str("daw = true\n");
    }
    if declared.mouse {
        out.push_str("mouse = true\n");
    }
    if !declared.keys.is_empty() {
        let keys: Vec<String> = declared
            .keys
            .iter()
            .map(|(code, label)| format!("\"{code}\" = {}", toml_string(label)))
            .collect();
        out.push_str(&format!("keys = {{ {} }}\n", keys.join(", ")));
    }
    out.push_str(&renames_toml(declared));
    out.push_str(&params_toml("source", &declared.params));
    let mut inputs: Vec<String> = Vec::new();
    if !declared.channels.is_empty() {
        inputs.extend(
            declared
                .channels
                .iter()
                .map(|c| c.clone().unwrap_or_default()),
        );
    } else {
        if declared.feedback {
            inputs.push(PREVIOUS.to_owned());
        }
        if declared.audio {
            inputs.push("audio".to_owned());
        }
        if declared.daw {
            inputs.push("daw".to_owned());
        }
    }
    if declared.channels.is_empty() {
        inputs.extend(
            declared
                .params
                .iter()
                .filter(|p| p.kind == ParamKind::Scene)
                .map(|p| p.id.clone()),
        );
    }
    let inputs: Vec<String> = inputs.iter().map(|i| toml_string(i)).collect();
    out.push_str(&format!(
        "\n[[source.pass]]\nid = \"{PREVIOUS}\"\nshader = \"{file}\"\ninputs = [{}]\n",
        inputs.join(", ")
    ));
    out
}

/// The manifest `mode` makes from `declared`, for a shader in `file`.
fn manifest_of(mode: Mode, pack: &str, declared: &Declared, file: &str) -> String {
    match mode {
        Mode::Filter => effect_toml(pack, declared),
        Mode::Source => source_toml_of(pack, declared, file),
    }
}

/// The files a `pack.write` of this shader sends: the manifest its annotations make,
/// and the shader itself. An annotation's problem is the error, before anything is
/// sent.
pub fn pack_files(pack: &str, wgsl: &str) -> Result<Vec<PackFile>, LineError> {
    pack_files_as(Mode::Filter, pack, wgsl)
}

/// [`pack_files`] for a pack that makes `mode`. A Shadertoy shader goes in
/// [`GLSL_FILE`] (ADR-0301).
pub fn pack_files_as(mode: Mode, pack: &str, wgsl: &str) -> Result<Vec<PackFile>, LineError> {
    let declared = declared_as(wgsl, mode)?;
    let file = shader_file(wgsl);
    Ok(vec![
        PackFile {
            path: MANIFEST_FILE.to_owned(),
            content: PackContent::Text(manifest_of(mode, pack, &declared, file)),
        },
        PackFile {
            path: file.to_owned(),
            content: PackContent::Text(wgsl.to_owned()),
        },
    ])
}

/// The kind of the custom shader in pack `pack`: its filter's, or its source's, since
/// both are `shader`.
pub fn kind_of(pack: &str) -> String {
    format!("{pack}/{EFFECT}")
}

/// The pack of a custom shader's kind: `custom-1` for `custom-1/shader`, `None` for a
/// kind that isn't one.
pub fn pack_of(kind: &str) -> Option<&str> {
    kind.strip_suffix(EFFECT)?
        .strip_suffix('/')
        .filter(|p| !p.is_empty() && !p.contains('/') && *p != "clap")
}

/// Why `id` can't be the pack a custom shader is saved as, or `None` when it can: a
/// pack ID (`a-z`, `0-9` and `-`, starting with a letter or digit, at most 32
/// characters) that no pack in `pack.list` has, loaded or not, and not `clap`, whose
/// kinds are the CLAP plugins' (ADR-0035).
pub fn save_as_problem(id: &str, packs: &[PackInfo]) -> Option<String> {
    let good = !id.is_empty()
        && id.len() <= 32
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !good {
        return Some(
            "A pack ID is 1 to 32 of a-z, 0-9 and -, starting with a letter or digit.".into(),
        );
    }
    if id == "clap" {
        return Some("`clap` is reserved for CLAP plugins.".into());
    }
    if packs.iter().any(|p| p.id == id || p.folder == id) {
        return Some(format!("A pack called `{id}` already exists."));
    }
    None
}

/// Writes a new custom shader of `mode` from its template ([`TEMPLATE`] or
/// [`SOURCE_TEMPLATE`]) as the first free `custom-<n>` pack (`pack.list` names the taken
/// ones), reads the kinds again, and returns its pack.
pub async fn write_new(
    studio: Studio,
    s: &crate::session::Session,
    mode: Mode,
) -> Result<String, String> {
    let packs = match query(s, Query::PackList).await {
        Ok(QueryResult::PackList { packs }) => packs,
        Ok(_) => Vec::new(),
        Err(error) => return Err(error.to_string()),
    };
    let pack = fresh_pack(&packs);
    let template = match mode {
        Mode::Filter => TEMPLATE,
        Mode::Source => SOURCE_TEMPLATE,
    };
    let files = pack_files_as(mode, &pack, template).map_err(|error| error.to_string())?;
    let action = Action::PackWrite {
        pack: pack.clone(),
        files,
    };
    s.control
        .call(Call::Action { action })
        .await
        .map_err(|error| error.to_string())?;
    studio.relist_kinds(s).await;
    Ok(pack)
}

/// The first `custom-<n>` that no pack in `pack.list` has, loaded or not, so a new
/// shader never replaces one.
pub fn fresh_pack(packs: &[PackInfo]) -> String {
    (1u32..)
        .map(|n| format!("{PACK_PREFIX}{n}"))
        .find(|id| !packs.iter().any(|p| p.id == *id || p.folder == *id))
        .unwrap_or_else(|| format!("{PACK_PREFIX}0"))
}

/// What `pack.read` found in a custom shader's pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    /// The shader's text: WGSL, or a source's Shadertoy GLSL (ADR-0301).
    pub wgsl: String,
    /// Whether its manifest is the one the shader's annotations make. When it isn't (a
    /// pack written by hand), saving replaces it, which the editor says first.
    pub made_here: bool,
    /// What the pack makes: a source when its manifest has a `[[source]]` table.
    pub mode: Mode,
}

/// Opens pack `pack` in the editor from what `pack.read` returned: only a pack of
/// `effect.toml` and `shader.wgsl` (or a source's `shader.glsl`), with nothing else.
/// `Err` says why another pack can't open here.
pub fn open(pack: &str, files: &[PackFileInfo]) -> Result<Opened, String> {
    let text = |path: &str| {
        files
            .iter()
            .find(|f| f.path == path)
            .and_then(|f| f.text.clone())
    };
    if files.len() != 2 {
        return Err(format!(
            "This pack has more files than `{MANIFEST_FILE}` and `{SHADER_FILE}`, so the shader \
             editor can’t open it. Edit its folder instead."
        ));
    }
    let shader = text(SHADER_FILE).or_else(|| text(GLSL_FILE));
    let (Some(manifest), Some(wgsl)) = (text(MANIFEST_FILE), shader) else {
        return Err(format!(
            "The shader editor opens a pack of `{MANIFEST_FILE}` and `{SHADER_FILE}`. Edit \
             this one’s folder instead."
        ));
    };
    let mode = if manifest.lines().any(|l| l.trim() == "[[source]]") {
        Mode::Source
    } else {
        Mode::Filter
    };
    let made_here = declared_as(&wgsl, mode)
        .is_ok_and(|d| manifest_of(mode, pack, &d, shader_file(&wgsl)) == manifest);
    Ok(Opened {
        wgsl,
        made_here,
        mode,
    })
}

/// The line of `shader.wgsl` (or `shader.glsl`) a `pack.write` error names, if it names
/// one: the engine reports a shader's problem as `shader.wgsl: line <n>: …`.
pub fn error_line(message: &str) -> Option<usize> {
    let (at, file) = [SHADER_FILE, GLSL_FILE]
        .into_iter()
        .find_map(|file| message.find(file).map(|at| (at, file)))?;
    let rest = message[at + file.len()..]
        .trim_start_matches(':')
        .trim_start();
    let rest = rest.strip_prefix("line ")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|&n| n > 0)
}

/// `text` with its UTF-16 range `start..end` (a text box's selection) replaced by
/// `insert`, and where the caret goes after it, in UTF-16 units.
pub fn splice_utf16(text: &str, start: u32, end: u32, insert: &str) -> (String, u32) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let len = units.len();
    let end = (end as usize).min(len);
    let start = (start as usize).min(end);
    let mut out: Vec<u16> = units[..start].to_vec();
    out.extend(insert.encode_utf16());
    let caret = out.len();
    out.extend_from_slice(&units[end..]);
    (
        String::from_utf16_lossy(&out),
        u32::try_from(caret).unwrap_or(u32::MAX),
    )
}

/// Where the editor's last compile stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Nothing changed since the shader opened.
    Opened,
    /// A change waits for its compile, or the compile is on its way.
    Compiling,
    /// The engine loaded the last change, and draws it.
    Compiled,
    /// The last change has a problem, at a line when it names one. The engine draws the
    /// last good version.
    Problem {
        /// The shader's line, from 1.
        line: Option<usize>,
        /// What is wrong.
        message: String,
    },
}

/// What closing the editor does first, by where its last change stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    /// Nothing is unsaved: it closes.
    Close,
    /// A change hasn't been sent yet, or is on its way: it is sent now, and the editor
    /// closes once it loads, or stays open showing its problem.
    Flush,
    /// The text has a problem, so the pack keeps the last version that loaded: the
    /// editor says so and closes only on Close anyway.
    Ask,
}

/// What closing the editor does at `status` (#1289 review B2: closing never drops a
/// change unsaid).
pub fn closing(status: &Status) -> Closing {
    match status {
        Status::Opened | Status::Compiled => Closing::Close,
        Status::Compiling => Closing::Flush,
        Status::Problem { .. } => Closing::Ask,
    }
}

/// The status line's text.
pub fn status_text(status: &Status) -> String {
    match status {
        Status::Opened => "Changes compile as you type.".into(),
        Status::Compiling => "Compiling…".into(),
        Status::Compiled => "Compiled. The picture shows this version.".into(),
        Status::Problem { message, .. } => {
            format!("{message} The picture keeps the last version that compiled.")
        }
    }
}

/// What a run of the shader's text is, for its colour in the editor (#1295).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    /// Anything without a colour of its own: names, operators, spaces.
    Plain,
    /// A `//` or `/* */` comment.
    Comment,
    /// A `// @name`, `// @param` or `// @renamed` line, which the editor reads.
    Annotation,
    /// A WGSL keyword (`fn`, `let`, `return`, …).
    Keyword,
    /// A built-in type (`f32`, `vec4`, `texture_2d`, …).
    Type,
    /// A number.
    Number,
    /// An attribute (`@fragment`, `@location`, …).
    Attribute,
    /// A name followed by `(`: a function call or declaration.
    Call,
}

impl Tok {
    /// The class of the span the editor draws this run in; `None` for plain text.
    pub fn class(self) -> Option<&'static str> {
        match self {
            Tok::Plain => None,
            Tok::Comment => Some("hl-comment"),
            Tok::Annotation => Some("hl-annotation"),
            Tok::Keyword => Some("hl-keyword"),
            Tok::Type => Some("hl-type"),
            Tok::Number => Some("hl-number"),
            Tok::Attribute => Some("hl-attribute"),
            Tok::Call => Some("hl-call"),
        }
    }
}

const KEYWORDS: &[&str] = &[
    "alias",
    "break",
    "case",
    "const",
    "const_assert",
    "continue",
    "continuing",
    "default",
    "diagnostic",
    "discard",
    "else",
    "enable",
    "false",
    "fn",
    "for",
    "if",
    "let",
    "loop",
    "override",
    "requires",
    "return",
    "struct",
    "switch",
    "true",
    "var",
    "while",
    "function",
    "private",
    "storage",
    "uniform",
    "workgroup",
    "read",
    "write",
    "read_write",
];

const TYPES: &[&str] = &[
    "bool",
    "f16",
    "f32",
    "i32",
    "u32",
    "array",
    "atomic",
    "ptr",
    "sampler",
    "sampler_comparison",
    "texture_1d",
    "texture_2d",
    "texture_2d_array",
    "texture_3d",
    "texture_cube",
    "texture_cube_array",
    "texture_multisampled_2d",
    "texture_depth_2d",
    "texture_storage_2d",
    "texture_external",
];

/// A built-in type name: one of [`TYPES`], or a vector or matrix (`vec4`, `vec3f`,
/// `mat4x4`, `mat3x3f`).
fn is_type(word: &str) -> bool {
    if TYPES.contains(&word) {
        return true;
    }
    let shape = |rest: &str| {
        let rest = rest.strip_suffix(['f', 'h', 'i', 'u']).unwrap_or(rest);
        matches!(rest, "2" | "3" | "4")
    };
    if let Some(rest) = word.strip_prefix("vec") {
        return shape(rest);
    }
    if let Some(rest) = word.strip_prefix("mat") {
        let rest = rest.strip_suffix(['f', 'h']).unwrap_or(rest);
        let b = rest.as_bytes();
        return b.len() == 3
            && matches!(b[0], b'2'..=b'4')
            && b[1] == b'x'
            && matches!(b[2], b'2'..=b'4');
    }
    false
}

/// `text` split into runs and what each is, in order: their concatenation is `text`.
/// A small WGSL tokenizer for the editor's colours, not a parser; the engine reports
/// what doesn't compile.
pub fn highlight(text: &str) -> Vec<(Tok, &str)> {
    let bytes = text.as_bytes();
    // Runs as `(tok, start, end)`; plain runs next to each other join.
    let mut runs: Vec<(Tok, usize, usize)> = Vec::new();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut at = 0;
    while at < bytes.len() {
        let b = bytes[at];
        let start = at;
        let tok = if bytes[at..].starts_with(b"//") {
            at = text[at..].find('\n').map_or(bytes.len(), |n| at + n);
            let line = text[start..at].trim_start_matches('/').trim_start();
            if [
                "@name",
                "@param",
                "@renamed",
                "@size",
                "@feedback",
                "@audio",
                "@daw",
            ]
            .iter()
            .any(|a| line.starts_with(a))
            {
                Tok::Annotation
            } else {
                Tok::Comment
            }
        } else if bytes[at..].starts_with(b"/*") {
            // WGSL block comments nest.
            let mut depth = 0usize;
            while at < bytes.len() {
                if bytes[at..].starts_with(b"/*") {
                    depth += 1;
                    at += 2;
                } else if bytes[at..].starts_with(b"*/") {
                    depth -= 1;
                    at += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    at += 1;
                }
            }
            Tok::Comment
        } else if b == b'@' {
            at += 1;
            while at < bytes.len() && word(bytes[at]) {
                at += 1;
            }
            Tok::Attribute
        } else if b.is_ascii_digit()
            || (b == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit))
        {
            let hex = bytes[at..].starts_with(b"0x") || bytes[at..].starts_with(b"0X");
            at += if hex { 2 } else { 1 };
            while at < bytes.len() {
                let c = bytes[at];
                let exponent =
                    !hex && matches!(c, b'+' | b'-') && matches!(bytes[at - 1], b'e' | b'E');
                if word(c) || c == b'.' || exponent {
                    at += 1;
                } else {
                    break;
                }
            }
            Tok::Number
        } else if word(b) {
            while at < bytes.len() && word(bytes[at]) {
                at += 1;
            }
            let name = &text[start..at];
            if KEYWORDS.contains(&name) {
                Tok::Keyword
            } else if is_type(name) {
                Tok::Type
            } else if text[at..].trim_start_matches([' ', '\t']).starts_with('(') {
                Tok::Call
            } else {
                Tok::Plain
            }
        } else {
            // One character, whole even when it isn't ASCII.
            at += text[at..].chars().next().map_or(1, char::len_utf8);
            Tok::Plain
        };
        match runs.last_mut() {
            Some((Tok::Plain, _, end)) if tok == Tok::Plain => *end = at,
            _ => runs.push((tok, start, at)),
        }
    }
    runs.into_iter()
        .map(|(tok, start, end)| (tok, &text[start..end]))
        .collect()
}

/// Whether `text` is a new custom shader's, untouched: [`TEMPLATE`] or
/// [`SOURCE_TEMPLATE`].
pub fn is_template(text: &str) -> bool {
    text == TEMPLATE || text == SOURCE_TEMPLATE
}

/// The custom shader editor over the Filters window, or for a shader source over its
/// Properties dialog: the shader of pack `pack`, as [`open`] read it. Undimmed, so the
/// canvas shows each version as it compiles.
#[component]
pub fn ShaderEditor(
    /// The pack.
    pack: String,
    /// What `pack.read` found.
    opened: Opened,
    /// Closes the editor.
    close: impl Fn() + Copy + Send + Sync + 'static,
    /// Moves the filter being edited to the custom shader in the pack named, carrying
    /// its settings through the shader's renames, once Save as pack… has written and
    /// loaded it (#1295).
    save_as: impl Fn(String, Vec<(String, String)>) + Copy + Send + Sync + 'static,
    /// The shader source being edited, for a source: the editor then offers what it
    /// hears while its shader has a `// @audio` line.
    #[prop(optional)]
    source: Option<SourceId>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let mode = opened.mode;
    let text = RwSignal::new(opened.wgsl);
    let status = RwSignal::new(Status::Opened);
    // Each change's number: a compile only reports for the latest change.
    let change = StoredValue::new(0u64);
    let pack = StoredValue::new(pack);
    let area = NodeRef::<leptos::html::Textarea>::new();
    let gutter = NodeRef::<leptos::html::Div>::new();
    // Closing waits for a change being sent; `unsaved` says the text hasn't compiled
    // and offers Close anyway.
    let flushing = RwSignal::new(false);
    let unsaved = RwSignal::new(false);
    let failed = move || {
        if flushing.get_untracked() {
            flushing.set(false);
            unsaved.set(true);
        }
    };
    let compile = move |mine: u64| {
        if change.try_get_value() != Some(mine) {
            return;
        }
        let Some(s) = session.get() else {
            return;
        };
        let pack_id = pack.get_value();
        let files = match pack_files_as(mode, &pack_id, &text.get_untracked()) {
            Ok(files) => files,
            Err(error) => {
                status.set(Status::Problem {
                    line: Some(error.line),
                    message: format!("{error}."),
                });
                failed();
                return;
            }
        };
        spawn_local(async move {
            let action = Action::PackWrite {
                pack: pack_id.clone(),
                files,
            };
            let result = s.control.call(Call::Action { action }).await;
            let latest = change.try_get_value() == Some(mine);
            match result {
                Ok(_) => {
                    // The settings may have changed: read the kind again.
                    let kind = kind_of(&pack_id);
                    studio.descriptors.update(|d| _ = d.remove(&kind));
                    _ = studio.descriptor(&s, &kind).await;
                    studio.relist_kinds(&s).await;
                    if latest {
                        _ = status.try_set(Status::Compiled);
                        if flushing.try_get_untracked() == Some(true) {
                            close();
                        }
                    }
                }
                Err(error) if latest => {
                    let message = error.to_string();
                    _ = status.try_set(Status::Problem {
                        line: error_line(&message),
                        message,
                    });
                    if flushing.try_get_untracked().is_some() {
                        failed();
                    }
                }
                Err(_) => {}
            }
        });
    };
    let finish = move || match closing(&status.get_untracked()) {
        Closing::Close => close(),
        Closing::Flush => {
            flushing.set(true);
            unsaved.set(false);
            let mine = change.get_value() + 1;
            change.set_value(mine);
            compile(mine);
        }
        Closing::Ask => unsaved.set(true),
    };
    let changed = move |next: String| {
        unsaved.set(false);
        text.set(next);
        status.set(Status::Compiling);
        let mine = change.get_value() + 1;
        change.set_value(mine);
        set_timeout(move || compile(mine), COMPILE_AFTER);
    };
    let on_input = move |event: leptos::ev::Event| changed(event_target_value(&event));
    // Tab indents rather than leaving the box.
    let on_key = move |event: leptos::ev::KeyboardEvent| {
        if event.key() != "Tab" || event.shift_key() || event.ctrl_key() || event.alt_key() {
            return;
        }
        let Some(el) = area.get() else {
            return;
        };
        event.prevent_default();
        let start = el.selection_start().ok().flatten().unwrap_or(0);
        let end = el.selection_end().ok().flatten().unwrap_or(start);
        let (next, caret) = splice_utf16(&el.value(), start, end, INDENT);
        el.set_value(&next);
        _ = el.set_selection_range(caret, caret);
        changed(next);
    };
    let shade = NodeRef::<leptos::html::Pre>::new();
    // The copy has no scrollbars: sized to the text's box inside them (as CSSOM, which
    // the page's CSP allows), it scrolls as far as the text does, to the last pixel.
    let inner = RwSignal::new(None::<(i32, i32)>);
    let on_scroll = move |_| {
        if let Some(el) = area.get() {
            let size = Some((el.client_width(), el.client_height()));
            if inner.get_untracked() != size {
                inner.set(size);
            }
            if let Some(g) = gutter.get() {
                g.set_scroll_top(el.scroll_top());
            }
            if let Some(p) = shade.get() {
                p.set_scroll_top(el.scroll_top());
                p.set_scroll_left(el.scroll_left());
            }
        }
    };
    // The text in colour, under a textarea whose own text is transparent (#1295).
    let coloured = move || {
        text.with(|t| {
            let mut runs = highlight(t)
                .into_iter()
                .map(|(tok, run)| match tok.class() {
                    Some(class) => view! { <span class=class>{run.to_owned()}</span> }.into_any(),
                    None => run.to_owned().into_any(),
                })
                .collect::<Vec<_>>();
            // A last empty line still takes its height, as in the textarea.
            runs.push(" ".into_any());
            runs
        })
    };
    let bad_line = Memo::new(move |_| match status.get() {
        Status::Problem { line, .. } => line,
        _ => None,
    });
    let numbers = move || {
        let lines = text.with(|t| t.split('\n').count().max(1));
        let bad = bad_line.get();
        (1..=lines)
            .map(|n| {
                view! { <div class="shader-line" class:bad=bad == Some(n)>{n}</div> }
            })
            .collect_view()
    };
    let problem = move || matches!(status.get(), Status::Problem { .. });
    // A GPU hang quarantines the kind (ADR-0087), and a new version doesn't lift it.
    let held = Memo::new(move |_| {
        let kind = kind_of(&pack.get_value());
        studio.kinds.with(|k| {
            k.as_deref()
                .is_some_and(|k| k.iter().any(|k| k.kind_id == kind && k.quarantined))
        })
    });
    let reenable = move |_| {
        if let Some(s) = session.get() {
            studio.enable_effect(&s, kind_of(&pack.get_value()));
        }
    };
    // Save as pack…: the shader written again under a pack ID of the person's choosing,
    // and this filter moved to it. The old pack stays for any other filter of it.
    let naming = RwSignal::new(false);
    let new_id = RwSignal::new(String::new());
    let save_problem = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save = move || {
        let Some(s) = session.get() else {
            return;
        };
        let id = new_id.get_untracked().trim().to_owned();
        let wgsl = text.get_untracked();
        let found = pack_files(&id, &wgsl).and_then(|files| Ok((files, declared(&wgsl)?.renames)));
        let (files, renames) = match found {
            Ok(found) => found,
            Err(error) => {
                save_problem.set(Some(format!("The shader’s {error}.")));
                return;
            }
        };
        saving.set(true);
        save_problem.set(None);
        spawn_local(async move {
            let result = async {
                let packs = match query(&s, Query::PackList).await {
                    Ok(QueryResult::PackList { packs }) => packs,
                    Ok(_) => Vec::new(),
                    Err(error) => return Err(error.to_string()),
                };
                if let Some(problem) = save_as_problem(&id, &packs) {
                    return Err(problem);
                }
                let action = Action::PackWrite {
                    pack: id.clone(),
                    files,
                };
                s.control
                    .call(Call::Action { action })
                    .await
                    .map_err(|error| error.to_string())?;
                studio.relist_kinds(&s).await;
                Ok(renames)
            }
            .await;
            _ = saving.try_set(false);
            match result {
                Ok(renames) => {
                    save_as(id, renames);
                    close();
                }
                Err(error) => _ = save_problem.try_set(Some(error)),
            }
        });
    };
    // The library (ADR-0302): browsing holds the text from before, which Cancel puts
    // back; each card picked is compiled at once, so the canvas shows it.
    // A shader still the template, as a new one from Add filter or Add source is, opens
    // on the library: start from one there, or Start from the template to write.
    let fresh = opened.made_here && text.with_untracked(|t| is_template(t));
    let browsing = RwSignal::new(fresh.then(|| text.get_untracked()));
    let shelving = RwSignal::new(false);
    let picked = RwSignal::new(None::<Picked>);
    let open_library = move |_| {
        if browsing.get_untracked().is_none() {
            shelving.set(false);
            naming.set(false);
            picked.set(None);
            browsing.set(Some(text.get_untracked()));
        }
    };
    let pick = move |next: String| changed(next);
    let keep_pick = move |_| browsing.set(None);
    let cancel_pick = move |_| {
        if let Some(before) = browsing.get_untracked() {
            browsing.set(None);
            if text.get_untracked() != before {
                changed(before);
            }
        }
    };
    // Save to library…: the text written as a `library-<slug>` pack of its own, named as
    // the person says. Its `// @name` line follows the name.
    let shelf_name = RwSignal::new(String::new());
    let shelf_problem = RwSignal::new(None::<String>);
    let shelf_saved = RwSignal::new(None::<String>);
    let replacing = RwSignal::new(None::<String>);
    let open_shelf = move |_| {
        let name = declared_as(&text.get_untracked(), mode)
            .map(|d| d.name)
            .unwrap_or_default();
        shelf_name.set(name);
        shelf_problem.set(None);
        shelf_saved.set(None);
        replacing.set(None);
        shelving.set(true);
    };
    let shelve = move || {
        let Some(s) = session.get() else {
            return;
        };
        let name = shelf_name.get_untracked().trim().to_owned();
        if name.is_empty() {
            shelf_problem.set(Some("Give it a name.".into()));
            return;
        }
        let target = shader_library::user_pack(&name);
        let named = shader_library::with_name(&text.get_untracked(), &name);
        let files = match pack_files_as(mode, &target, &named) {
            Ok(files) => files,
            Err(error) => {
                shelf_problem.set(Some(format!("The shader’s {error}.")));
                return;
            }
        };
        let confirmed = replacing.get_untracked().as_deref() == Some(target.as_str());
        saving.set(true);
        shelf_problem.set(None);
        spawn_local(async move {
            let result = async {
                let packs = match query(&s, Query::PackList).await {
                    Ok(QueryResult::PackList { packs }) => packs,
                    Ok(_) => Vec::new(),
                    Err(error) => return Err(error.to_string()),
                };
                if !confirmed && packs.iter().any(|p| p.id == target || p.folder == target) {
                    return Ok(false);
                }
                let action = Action::PackWrite {
                    pack: target.clone(),
                    files,
                };
                s.control
                    .call(Call::Action { action })
                    .await
                    .map_err(|error| error.to_string())?;
                studio.relist_kinds(&s).await;
                Ok(true)
            }
            .await;
            _ = saving.try_set(false);
            match result {
                Ok(true) => {
                    _ = replacing.try_set(None);
                    _ = shelf_saved.try_set(Some(name));
                }
                Ok(false) => _ = replacing.try_set(Some(target)),
                Err(error) => _ = shelf_problem.try_set(Some(error)),
            }
        });
    };
    let hears = Memo::new(move |_| text.with(|t| t.lines().any(|l| l.trim() == "// @audio")));
    let source = StoredValue::new(source);
    let hears_picker = move || {
        let id = source.get_value()?;
        (mode == Mode::Source && hears.get()).then(|| view! { <HearsPicker source_id=id /> })
    };
    let sub = format!("Effect pack “{}”", pack.get_value());
    view! {
        <Modal label="Custom shader" class="shader-editor" cancel=finish undimmed=true>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">"Custom shader"</h2>
                    <span class="modal-sub">{sub}</span>
                </div>
                <button
                    type="button"
                    class="secondary shader-lib-open"
                    aria-pressed=move || browsing.get().is_some().to_string()
                    disabled=move || browsing.get().is_some()
                    on:click=open_library
                >
                    "Library…"
                </button>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| finish()>
                    "×"
                </button>
            </div>
            <div class="shader-body">
                {(!opened.made_here).then(|| view! {
                    <p class="add-note">
                        "This pack’s effect.toml wasn’t made by this editor. Your first change \
                         replaces it with one made from the shader’s // @name and // @param lines."
                    </p>
                })}
                {move || browsing.get().is_some().then(|| view! {
                    <LibraryPanel mode=mode picked=picked pick=pick />
                })}
                <div class="shader-code" class:hidden=move || browsing.get().is_some()>
                    <div class="shader-gutter" node_ref=gutter aria-hidden="true">{numbers}</div>
                    <div class="shader-stack">
                    <pre
                        class="shader-text shader-shade"
                        node_ref=shade
                        aria-hidden="true"
                        style:width=move || inner.get().map(|(w, _)| format!("{w}px"))
                        style:height=move || inner.get().map(|(_, h)| format!("{h}px"))
                    >{coloured}</pre>
                    <textarea
                        node_ref=area
                        class="shader-text shader-input"
                        aria-label="Shader (WGSL)"
                        spellcheck="false"
                        autocomplete="off"
                        wrap="off"
                        prop:value=move || text.get()
                        on:input=on_input
                        on:keydown=on_key
                        on:scroll=on_scroll
                    ></textarea>
                    </div>
                </div>
                <p class="shader-status" class:problem=problem role="status">
                    {move || status.with(status_text)}
                </p>
                {hears_picker}
                {move || held.get().then(|| view! {
                    <p class="shader-status problem">
                        "A GPU hang was blamed on this shader, so its filters are bypassed until it is \
                         re-enabled. "
                        <button type="button" class="secondary" on:click=reenable>"Re-enable"</button>
                    </p>
                })}
                <p class="add-note" class:hidden=move || browsing.get().is_some()>
                    {match mode {
                        Mode::Filter => {
                            "The // @name line names this shader in Add filter, where any item can use it."
                        }
                        Mode::Source => {
                            "The // @name line names this shader in Add source, where any scene can \
                             add another."
                        }
                    }}
                </p>
            </div>
            {move || naming.get().then(|| view! {
                <form
                    class="shader-save-as"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        save();
                    }
                >
                    <label class="shader-save-as-row">
                        <span>"Pack ID"</span>
                        <input
                            type="text"
                            aria-label="Pack ID"
                            spellcheck="false"
                            autocomplete="off"
                            placeholder="my-look"
                            prop:value=move || new_id.get()
                            on:input=move |ev| new_id.set(event_target_value(&ev))
                        />
                        <button type="submit" class="primary" disabled=move || saving.get()>
                            {move || if saving.get() { "Saving…" } else { "Save" }}
                        </button>
                        <button type="button" class="secondary" on:click=move |_| naming.set(false)>
                            "Cancel"
                        </button>
                    </label>
                    <p class="add-note">
                        "Writes this shader as a new pack and moves this filter to it. The \
                         current pack stays, for any other filter that uses it."
                    </p>
                    {move || save_problem.get().map(|p| view! {
                        <p class="shader-status problem" role="alert">{p}</p>
                    })}
                </form>
            })}
            {move || (shelving.get() && browsing.get().is_none()).then(|| view! {
                <form
                    class="shader-save-as"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        shelve();
                    }
                >
                    <label class="shader-save-as-row">
                        <span>"Name"</span>
                        <input
                            type="text"
                            aria-label="Library name"
                            spellcheck="false"
                            autocomplete="off"
                            maxlength="64"
                            prop:value=move || shelf_name.get()
                            on:input=move |ev| {
                                replacing.set(None);
                                shelf_saved.set(None);
                                shelf_name.set(event_target_value(&ev));
                            }
                        />
                        <button type="submit" class="primary" disabled=move || saving.get()>
                            {move || match (saving.get(), replacing.get().is_some()) {
                                (true, _) => "Saving…",
                                (false, true) => "Replace",
                                (false, false) => "Save",
                            }}
                        </button>
                        <button type="button" class="secondary" on:click=move |_| shelving.set(false)>
                            "Close"
                        </button>
                    </label>
                    <p class="add-note">
                        {move || match replacing.get() {
                            Some(_) => format!(
                                "Your library already has a shader called “{}”. Replace replaces it.",
                                shelf_name.get().trim()
                            ),
                            None => "Keeps a copy of this shader under User in the library, on this \
                                     engine, for any custom shader to start from. It is also listed \
                                     in Add filter or Add source by its name."
                                .to_owned(),
                        }}
                    </p>
                    {move || shelf_saved.get().map(|n| view! {
                        <p class="shader-status" role="status">{format!("Saved to the library as “{n}”.")}</p>
                    })}
                    {move || shelf_problem.get().map(|p| view! {
                        <p class="shader-status problem" role="alert">{p}</p>
                    })}
                </form>
            })}
            <div class="modal-footer">
                {move || browsing.get().is_some().then(|| view! {
                    <span class="shader-lib-hint">
                        "Pick a shader to try it on the canvas. Settings with the same name keep their values."
                    </span>
                    <button type="button" class="secondary" on:click=cancel_pick>
                        {move || if browsing.get().is_some_and(|b| is_template(&b)) {
                            "Start from the template"
                        } else {
                            "Cancel"
                        }}
                    </button>
                    <button type="button" class="primary" on:click=keep_pick>"Use this shader"</button>
                })}
                {move || (browsing.get().is_none() && !shelving.get() && !naming.get() && !unsaved.get()).then(|| view! {
                    <button type="button" class="secondary shader-save-as-open" on:click=open_shelf>
                        "Save to library…"
                    </button>
                })}
                // A source can't move to another kind, so it has no Save as pack… yet.
                {move || (browsing.get().is_none() && mode == Mode::Filter && !naming.get() && !unsaved.get()).then(|| view! {
                    <button
                        type="button"
                        class="secondary shader-save-as-open"
                        on:click=move |_| {
                            save_problem.set(None);
                            naming.set(true);
                        }
                    >
                        "Save as pack…"
                    </button>
                })}
                {move || unsaved.get().then(|| view! {
                    <span class="shader-unsaved">
                        "This text hasn’t compiled, so the filter keeps the last version that did."
                    </span>
                    <button type="button" class="secondary" on:click=move |_| close()>
                        "Close anyway"
                    </button>
                })}
                {move || browsing.get().is_none().then(|| view! {
                <button
                    type="button"
                    class="primary"
                    disabled=move || flushing.get()
                    on:click=move |_| finish()
                >
                    {move || if flushing.get() { "Saving…" } else { "Done" }}
                </button>
                })}
            </div>
        </Modal>
    }
}

#[cfg(test)]
mod tests {

    /// The runs of `text` that have a colour, as `(tok, run)`.
    fn coloured(text: &str) -> Vec<(Tok, &str)> {
        highlight(text)
            .into_iter()
            .filter(|(tok, _)| *tok != Tok::Plain)
            .collect()
    }

    #[test]
    fn highlighting_keeps_every_character_of_the_text() {
        for text in [TEMPLATE, "", "a", "/* open", "é → ü\n", "1e-3f + 0x1Fu"] {
            let joined: String = highlight(text).into_iter().map(|(_, run)| run).collect();
            assert_eq!(joined, text);
        }
    }

    #[test]
    fn highlighting_colours_wgsl_by_what_it_is() {
        let text = "// @param amount float 0..1 = 0.5 \"Amount\"\n// a note\n\
                    @fragment fn main(uv: vec2<f32>, m: mat4x4f) -> vec4f {\n\
                    \x20 let x = mix(1.5e-2, 0x1Fu, .5); /* a /* nested */ one */ return vec4f(x);\n}";
        assert_eq!(
            coloured(text),
            vec![
                (
                    Tok::Annotation,
                    "// @param amount float 0..1 = 0.5 \"Amount\""
                ),
                (Tok::Comment, "// a note"),
                (Tok::Attribute, "@fragment"),
                (Tok::Keyword, "fn"),
                (Tok::Call, "main"),
                (Tok::Type, "vec2"),
                (Tok::Type, "f32"),
                (Tok::Type, "mat4x4f"),
                (Tok::Type, "vec4f"),
                (Tok::Keyword, "let"),
                (Tok::Call, "mix"),
                (Tok::Number, "1.5e-2"),
                (Tok::Number, "0x1Fu"),
                (Tok::Number, ".5"),
                (Tok::Comment, "/* a /* nested */ one */"),
                (Tok::Keyword, "return"),
                (Tok::Type, "vec4f"),
            ]
        );
    }

    #[test]
    fn names_that_only_look_like_types_are_plain() {
        assert!(coloured("vec5 vec mat2x5 matrix vec4x").is_empty());
        assert_eq!(coloured("vec3h"), vec![(Tok::Type, "vec3h")]);
    }

    use super::*;

    fn line(message: &str, wgsl: &str) {
        let error = declared(wgsl).expect_err(message);
        assert!(
            error.message.contains(message),
            "`{}` should say `{message}`",
            error.message
        );
    }

    /// The template declares its name and two settings, which make a manifest of one
    /// effect with a float and a colour.
    #[test]
    fn the_template_declares_a_tint() {
        let d = declared(TEMPLATE).expect("the template parses");
        assert_eq!(d.name, "Custom shader");
        assert_eq!(
            d.params,
            vec![
                Param {
                    id: "amount".into(),
                    label: "Amount".into(),
                    kind: ParamKind::Float {
                        default: 0.5,
                        range: Some((0.0, 1.0)),
                    },
                },
                Param {
                    id: "tint".into(),
                    label: "Tint".into(),
                    kind: ParamKind::Color {
                        default: "#ff9a3cff".into(),
                    },
                },
            ]
        );
        let toml = effect_toml("custom-1", &d);
        assert!(toml.contains("[pack]\nid = \"custom-1\"\nname = \"Custom shader\""));
        assert!(toml.contains("[[effect]]\nid = \"shader\""));
        assert!(toml.contains("shader = \"shader.wgsl\""));
        assert!(toml.contains(
            "id = \"amount\"\nlabel = \"Amount\"\ntype = \"float\"\ndefault = 0.5\nmin = 0.0\nmax = 1.0\n"
        ));
        assert!(toml.contains("type = \"color\"\ndefault = \"#ff9a3cff\"\nalpha = true\n"));
    }

    /// The usage lines in the template's header are examples, not settings: only a
    /// comment that starts with `@param` declares one.
    #[test]
    fn only_a_comment_that_starts_with_param_declares_one() {
        let d =
            declared("// see `// @param x float = 1`\n//@paramx\nlet a = 1; // @param b").unwrap();
        assert!(d.params.is_empty());
    }

    /// Every type parses, with and without a range or a label.
    #[test]
    fn each_type_parses() {
        let d = declared(
            "// @name Wobble\n\
             // @param edge_width int 0..64 = 8 \"Edge (px)\"\n\
             // @param speed float = -1.5\n\
             // @param on bool = false\n\
             // @param ink color = #FF0000\n\
             // @param mode enum soft|hard_edge = hard_edge \"Mode\"\n",
        )
        .unwrap();
        assert_eq!(d.name, "Wobble");
        let kinds: Vec<_> = d
            .params
            .iter()
            .map(|p| (p.id.as_str(), p.label.as_str(), &p.kind))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (
                    "edge_width",
                    "Edge (px)",
                    &ParamKind::Int {
                        default: 8,
                        range: Some((0, 64))
                    }
                ),
                (
                    "speed",
                    "Speed",
                    &ParamKind::Float {
                        default: -1.5,
                        range: None
                    }
                ),
                ("on", "On", &ParamKind::Bool { default: false }),
                (
                    "ink",
                    "Ink",
                    &ParamKind::Color {
                        default: "#ff0000".into()
                    }
                ),
                (
                    "mode",
                    "Mode",
                    &ParamKind::Enum {
                        options: vec!["soft".into(), "hard_edge".into()],
                        default: "hard_edge".into(),
                    }
                ),
            ]
        );
        let toml = effect_toml("custom-2", &d);
        assert!(toml.contains("type = \"int\"\ndefault = 8\nmin = 0\nmax = 64\n"));
        assert!(toml.contains("type = \"float\"\ndefault = -1.5\n\n[[effect.param]]"));
        assert!(toml.contains("type = \"color\"\ndefault = \"#ff0000\"\nalpha = false\n"));
        assert!(
            toml.contains(
                "[[effect.param.options]]\nvalue = \"hard_edge\"\nlabel = \"Hard edge\"\n"
            )
        );
    }

    /// Each `@renamed` line raises the version by one and lands in `renames`, so saved
    /// filters keep their values (ADR-0025 › Versioning a kind).
    #[test]
    fn a_rename_bumps_the_version_and_carries_the_value() {
        let plain = declared("// @param amount float = 0.5").unwrap();
        assert_eq!(plain.version(), 1);
        assert!(effect_toml("custom-1", &plain).contains("version = 1\n"));
        assert!(!effect_toml("custom-1", &plain).contains("renames"));

        let d = declared(
            "// @renamed amount strength\n\
             // @param strength float = 0.5\n\
             // @param tint color = #ffffff\n\
             // @renamed color tint\n",
        )
        .unwrap();
        assert_eq!(
            d.renames,
            vec![
                ("amount".to_owned(), "strength".to_owned()),
                ("color".to_owned(), "tint".to_owned())
            ]
        );
        assert_eq!(d.version(), 3);
        let toml = effect_toml("custom-1", &d);
        assert!(toml.contains(
            "version = 3\nshader = \"shader.wgsl\"\nrenames = { amount = \"strength\", color = \"tint\" }\n"
        ));
    }

    /// A rename's problem names its line: one that still declares the old ID, names no
    /// setting, or repeats an old ID.
    #[test]
    fn a_bad_rename_names_its_line() {
        let cases = [
            (
                "// @param a float = 1\n// @renamed a b",
                2,
                "`a` is still a setting",
            ),
            (
                "// @param b float = 1\n// @renamed a c",
                2,
                "`c` is not a setting",
            ),
            (
                "// @param b float = 1\n// @renamed a b\n// @renamed a b",
                3,
                "`a` is already renamed",
            ),
            ("// @renamed a", 1, "a rename is"),
            ("// @renamed a a", 1, "two different"),
            ("// @renamed A b", 1, "two different"),
        ];
        for (text, line, says) in cases {
            let error = declared(text).unwrap_err();
            assert_eq!(error.line, line, "{text}");
            assert!(error.message.contains(says), "{text}: {}", error.message);
        }
        // `@renamedx` isn't an annotation.
        assert!(declared("// @renamedx a b").unwrap().renames.is_empty());
    }

    #[test]
    fn save_as_takes_a_new_pack_id() {
        let packs = [PackInfo {
            id: "glow".into(),
            folder: "my-glow".into(),
            kinds: vec![],
            loaded: true,
            written_by: None,
            error: None,
        }];
        assert_eq!(save_as_problem("warm-look", &packs), None);
        assert_eq!(save_as_problem("2x", &packs), None);
        for (id, says) in [
            ("glow", "already exists"),
            ("my-glow", "already exists"),
            ("clap", "reserved"),
            ("", "1 to 32"),
            ("Warm", "1 to 32"),
            ("-warm", "1 to 32"),
            ("warm_look", "1 to 32"),
            (&"a".repeat(33), "1 to 32"),
        ] {
            let problem = save_as_problem(id, &packs).unwrap_or_default();
            assert!(problem.contains(says), "{id}: {problem}");
        }
    }

    /// A problem names its line and what is wrong, before anything is sent.
    #[test]
    fn a_bad_annotation_names_its_line() {
        let error = declared("fn a() {}\n\n// @param Big float = 1").unwrap_err();
        assert_eq!(error.line, 3);
        assert!(
            error
                .to_string()
                .starts_with("line 3: `Big` is not a setting ID")
        );
        line("has a default", "// @param a float 0..1");
        line("is not a type", "// @param a vec3 = 1");
        line(
            "the default is inside the range",
            "// @param a float 0..1 = 2",
        );
        line("min is below its max", "// @param a int 4..2 = 3");
        line("inside an i32", "// @param a int 0..99999999999 = 3");
        line("`true` or `false`", "// @param a bool = yes");
        line("`#rrggbb` or `#rrggbbaa`", "// @param a color = red");
        line("not one of the options", "// @param a enum x|y = z");
        line("listed twice", "// @param a enum x|x = x");
        line(
            "another setting is called `a`",
            "// @param a bool = true\n// @param a bool = false",
        );
        line("one `@name` line", "// @name A\n// @name B");
        line("double quotes", "// @param a bool = true Label\"");
        line("too many words", "// @param a float 0..1 extra = 0");
    }

    /// A name and labels with quotes or backslashes stay valid TOML strings.
    #[test]
    fn names_are_escaped_in_the_manifest() {
        let d = declared("// @name Say \"hi\" \\ there\n// @param a bool = true \"A\\B\"").unwrap();
        let toml = effect_toml("custom-1", &d);
        assert!(toml.contains(r#"name = "Say \"hi\" \\ there""#));
        assert!(toml.contains(r#"label = "A\\B""#));
    }

    /// Floats are always written as TOML floats.
    #[test]
    fn floats_keep_their_point() {
        assert_eq!(toml_float(1.0), "1.0");
        assert_eq!(toml_float(-2.0), "-2.0");
        assert_eq!(toml_float(0.25), "0.25");
        assert_eq!(toml_float(1e-7), "1e-7");
    }

    /// A write sends the manifest and the shader; a bad annotation sends nothing.
    #[test]
    fn a_write_holds_the_manifest_and_the_shader() {
        let files = pack_files("custom-3", TEMPLATE).unwrap();
        let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["effect.toml", "shader.wgsl"]);
        assert_eq!(files[1].content, PackContent::Text(TEMPLATE.into()));
        assert!(pack_files("custom-3", "// @param a").is_err());
    }

    /// A custom shader's kind and pack go both ways, and other kinds aren't one.
    #[test]
    fn kinds_name_their_pack() {
        assert_eq!(kind_of("custom-4"), "custom-4/shader");
        assert_eq!(pack_of("custom-4/shader"), Some("custom-4"));
        assert_eq!(pack_of("crt/shader"), Some("crt"));
        assert_eq!(pack_of("crt/scanlines"), None);
        assert_eq!(pack_of("shader"), None);
        assert_eq!(pack_of("/shader"), None);
        assert_eq!(pack_of("clap/shader"), None);
    }

    fn info(id: &str, folder: &str) -> PackInfo {
        PackInfo {
            id: id.into(),
            folder: folder.into(),
            kinds: Vec::new(),
            loaded: false,
            written_by: None,
            error: None,
        }
    }

    /// A new shader takes the first number no pack or folder has, so it never replaces
    /// a pack, even one that doesn't load.
    #[test]
    fn a_new_shader_never_takes_a_packs_id() {
        assert_eq!(fresh_pack(&[]), "custom-1");
        assert_eq!(
            fresh_pack(&[
                info("custom-1", "custom-1"),
                info("x", "custom-2"),
                info("custom-3", "c")
            ]),
            "custom-4"
        );
    }

    fn file(path: &str, text: &str) -> PackFileInfo {
        PackFileInfo {
            path: path.into(),
            size: text.len() as u64,
            digest: String::new(),
            text: Some(text.into()),
            base64: None,
        }
    }

    /// A pack this editor wrote opens as made here; one with another manifest opens
    /// with a warning; one with other files doesn't open.
    #[test]
    fn a_pack_opens_when_it_is_a_manifest_and_a_shader() {
        let made = effect_toml("custom-1", &declared(TEMPLATE).unwrap());
        let opened = open(
            "custom-1",
            &[file("effect.toml", &made), file("shader.wgsl", TEMPLATE)],
        )
        .unwrap();
        assert_eq!(
            opened,
            Opened {
                wgsl: TEMPLATE.into(),
                made_here: true,
                mode: Mode::Filter,
            }
        );
        let by_hand = open(
            "custom-1",
            &[
                file("effect.toml", "[pack]\n"),
                file("shader.wgsl", TEMPLATE),
            ],
        )
        .unwrap();
        assert!(!by_hand.made_here);
        assert!(open("crt", &[file("effect.toml", ""), file("crt.wgsl", "")]).is_err());
        assert!(
            open(
                "crt",
                &[
                    file("effect.toml", ""),
                    file("shader.wgsl", ""),
                    file("a.png", "")
                ]
            )
            .is_err()
        );
    }

    /// The source template (ADR-0135) declares a name, a size and three settings, and
    /// makes one source of one pass that reads nothing.
    #[test]
    fn the_source_template_makes_one_source_of_one_pass() {
        let d = declared_as(SOURCE_TEMPLATE, Mode::Source).expect("the template parses");
        assert_eq!(d.name, "Shader source");
        assert_eq!(d.size, Some((1920, 1080)));
        assert!(!d.feedback && !d.audio);
        let ids: Vec<_> = d.params.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["speed", "color_a", "color_b"]);
        let toml = source_toml("custom-2", &d);
        assert!(toml.contains(
            "[pack]\nid = \"custom-2\"\nname = \"Shader source\"\n\n[[source]]\nid = \"shader\"\n\
             name = \"Shader source\"\nversion = 1\nwidth = 1920\nheight = 1080\n"
        ));
        assert!(toml.contains("\n[[source.param]]\nid = \"speed\"\n"));
        assert!(toml.ends_with(
            "\n[[source.pass]]\nid = \"previous\"\nshader = \"shader.wgsl\"\ninputs = []\n"
        ));
        assert!(!toml.contains("[[effect"));
        // A filter refuses the source's lines.
        let error = declared(SOURCE_TEMPLATE).unwrap_err();
        assert_eq!(error.line, 2);
        assert!(error.message.contains("@size"), "{error}");
    }

    /// `@feedback`, `@audio` and `scene` settings become the pass's inputs, in that order.
    #[test]
    fn a_source_reads_its_last_frame_its_audio_and_its_scenes() {
        let wgsl = "// @feedback\n// @audio\n// @size 64x32\n// @param sky scene \"Sky\"\n\
                    // @param glow float = 1\n";
        let d = declared_as(wgsl, Mode::Source).expect("parses");
        assert!(d.feedback && d.audio);
        assert_eq!(d.size, Some((64, 32)));
        assert_eq!(d.params[0].kind, ParamKind::Scene);
        assert_eq!(d.params[0].label, "Sky");
        let toml = source_toml("custom-3", &d);
        assert!(toml.contains("width = 64\nheight = 32\naudio = true\n"));
        assert!(toml.contains("id = \"sky\"\nlabel = \"Sky\"\ntype = \"scene\"\n"));
        assert!(toml.contains("inputs = [\"previous\", \"audio\", \"sky\"]\n"));
        // Without a size, a source starts at 1920 x 1080.
        let d = declared_as("", Mode::Source).unwrap();
        assert_eq!(d.name, "Shader source");
        assert!(source_toml("custom-3", &d).contains("width = 1920\nheight = 1080\n"));
    }

    /// `// @daw` reads the DAW data image after the audio (ADR-0304), and a filter
    /// refuses it, as it refuses every source line.
    #[test]
    fn a_source_reads_the_daw_data() {
        let d = declared_as("// @audio\n// @daw\n", Mode::Source).expect("parses");
        assert!(d.audio && d.daw);
        let toml = source_toml("custom-4", &d);
        assert!(toml.contains("audio = true\ndaw = true\n"), "{toml}");
        assert!(toml.contains("inputs = [\"audio\", \"daw\"]\n"), "{toml}");
        assert!(declared_as("// @daw", Mode::Filter).is_err());
        assert!(declared_as("// @daw now", Mode::Source).is_err());
        // A Shadertoy shader's channel on `daw` reads it as well.
        let toy = "// @iChannel1 daw\nvoid mainImage(out vec4 o, in vec2 c) {}\n";
        let d = declared_as(toy, Mode::Source).expect("parses");
        assert!(d.daw);
        let toml = source_toml_of("custom-4", &d, GLSL_FILE);
        assert!(toml.contains("inputs = [\"\", \"daw\"]\n"), "{toml}");
    }

    /// A source line or setting the engine would refuse names its line.
    #[test]
    fn a_bad_source_line_names_its_line() {
        let bad = |wgsl: &str| declared_as(wgsl, Mode::Source).unwrap_err();
        assert!(bad("// @size 8x8").message.contains("16 to 4096"));
        assert!(bad("// @size 1920").message.contains("<width>x<height>"));
        assert_eq!(bad("\n// @size 64x64\n// @size 64x64").line, 3);
        assert!(bad("// @feedback yes").message.contains("nothing after it"));
        assert!(
            bad("// @param width float = 1")
                .message
                .contains("`width` setting")
        );
        assert!(
            bad("// @param previous scene")
                .message
                .contains("last frame")
        );
        assert!(
            bad("// @param sky scene = a")
                .message
                .contains("no default")
        );
        let filter = declared("// @param sky scene").unwrap_err();
        assert!(filter.message.contains("scene setting"), "{filter}");
        // Only the word itself: `@sizes` is a comment like any other.
        assert!(declared("// @sizes are free text").is_ok());
    }

    /// A source pack written here opens as a source, made here.
    #[test]
    fn a_source_pack_opens_as_a_source() {
        let made = source_toml(
            "custom-2",
            &declared_as(SOURCE_TEMPLATE, Mode::Source).unwrap(),
        );
        let opened = open(
            "custom-2",
            &[
                file("effect.toml", &made),
                file("shader.wgsl", SOURCE_TEMPLATE),
            ],
        )
        .unwrap();
        assert_eq!(opened.mode, Mode::Source);
        assert!(opened.made_here);
        let files = pack_files_as(Mode::Source, "custom-2", SOURCE_TEMPLATE).unwrap();
        assert_eq!(files.len(), 2);
        assert!(matches!(&files[0].content, PackContent::Text(t) if *t == made));
    }

    /// Tab's spaces go in at the selection, counted in UTF-16 as the text box counts.
    #[test]
    fn tab_replaces_the_selection() {
        assert_eq!(splice_utf16("ab", 1, 1, "  "), ("a  b".into(), 3));
        assert_eq!(splice_utf16("abcd", 1, 3, "-"), ("a-d".into(), 2));
        // "é" and "😀" are one and two UTF-16 units.
        assert_eq!(splice_utf16("é😀x", 3, 3, "_"), ("é😀_x".into(), 4));
        assert_eq!(splice_utf16("ab", 9, 9, "!"), ("ab!".into(), 3));
    }

    /// Closing sends a change still waiting, asks before leaving text that doesn't
    /// compile, and otherwise just closes (#1289 review B2).
    #[test]
    fn closing_never_drops_a_change_unsaid() {
        assert_eq!(closing(&Status::Opened), Closing::Close);
        assert_eq!(closing(&Status::Compiled), Closing::Close);
        assert_eq!(closing(&Status::Compiling), Closing::Flush);
        assert_eq!(
            closing(&Status::Problem {
                line: None,
                message: String::new()
            }),
            Closing::Ask
        );
    }

    /// A problem keeps the picture's last good version, and says so.
    #[test]
    fn a_problem_says_the_picture_keeps_the_last_version() {
        let text = status_text(&Status::Problem {
            line: Some(3),
            message: "line 3: bad.".into(),
        });
        assert_eq!(
            text,
            "line 3: bad. The picture keeps the last version that compiled."
        );
    }

    /// The line of a shader error, as the engine words it.
    #[test]
    fn a_shader_error_names_its_line() {
        assert_eq!(
            error_line("invalid argument at `files`: shader.wgsl: line 14: expected `;`"),
            Some(14)
        );
        assert_eq!(error_line("effect.toml: pack.id: bad"), None);
        assert_eq!(error_line("shader.wgsl: no entry point `fs`"), None);
    }

    const TOY: &str = "// @name Toy\n// @param sky scene \"Sky\"\n// @param gain float 0..1 = 0.5\n\
                       // @iChannel0 previous\n// @iChannel2 sky\n\
                       void mainImage(out vec4 o, in vec2 c) { o = texture(iChannel2, c / iResolution.xy) * gain; }\n";

    #[test]
    fn a_shadertoy_shader_is_written_as_glsl_with_its_channels() {
        assert!(is_shadertoy(TOY));
        assert!(is_shadertoy("void  mainImage( out vec4 o, in vec2 c ) {}"));
        assert!(!is_shadertoy(SOURCE_TEMPLATE));
        assert!(!is_shadertoy("// void mainImage\nvoid mainImager() {}"));
        let files = pack_files_as(Mode::Source, "custom-2", TOY).expect("files");
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["effect.toml", "shader.glsl"]);
        let PackContent::Text(toml) = &files[0].content else {
            panic!("text");
        };
        assert!(
            toml.ends_with(
                "\n[[source.pass]]\nid = \"previous\"\nshader = \"shader.glsl\"\ninputs = [\"previous\", \"\", \"sky\"]\n"
            ),
            "{toml}"
        );
        assert!(!toml.contains("audio = true"), "{toml}");
        // A channel on the audio gives the source its Audio settings.
        let audio = TOY.replace("// @iChannel0 previous", "// @iChannel0 audio");
        let declared = declared_as(&audio, Mode::Source).expect("declared");
        assert!(declared.audio);
        assert_eq!(
            declared.channels,
            [Some("audio".to_owned()), None, Some("sky".to_owned())]
        );
        // Without channel lines a Shadertoy shader reads what a WGSL one would.
        let plain = "// @feedback\nvoid mainImage(out vec4 o, in vec2 c) { o = vec4(1.0); }\n";
        let toml = source_toml_of(
            "custom-2",
            &declared_as(plain, Mode::Source).expect("ok"),
            GLSL_FILE,
        );
        assert!(toml.ends_with("inputs = [\"previous\"]\n"), "{toml}");
    }

    #[test]
    fn channel_lines_name_their_problems() {
        let bad = |text: &str, mode: Mode| declared_as(text, mode).unwrap_err();
        let main = "void mainImage(out vec4 o, in vec2 c) {}\n";
        let e = bad(&format!("// @iChannel4 previous\n{main}"), Mode::Source);
        assert_eq!(e.line, 1);
        assert!(e.message.contains("@iChannel<0 to 3>"), "{e}");
        let e = bad("// @iChannel0 previous\n@fragment fn fs() {}", Mode::Source);
        assert!(e.message.contains("is for a Shadertoy shader"), "{e}");
        let e = bad(&format!("// @iChannel0 sky\n{main}"), Mode::Source);
        assert!(
            e.message
                .contains("`sky` is not previous, audio, daw, keyboard or a `scene` setting"),
            "{e}"
        );
        let e = bad(
            &format!("// @iChannel0 previous\n// @iChannel0 audio\n{main}"),
            Mode::Source,
        );
        assert_eq!(e.line, 2);
        let e = bad(
            &format!("// @iChannel0 previous\n// @iChannel1 previous\n{main}"),
            Mode::Source,
        );
        assert!(
            e.message.contains("another channel reads `previous`"),
            "{e}"
        );
        let e = bad(&format!("// @iChannel0\n{main}"), Mode::Source);
        assert!(e.message.contains("names what it reads"), "{e}");
        // A filter takes no Shadertoy shader: it is a source's.
        let e = bad(main, Mode::Filter);
        assert!(e.message.contains("Add source › Shader"), "{e}");
    }

    #[test]
    fn a_shadertoy_pack_opens_and_its_errors_name_their_line() {
        let files = pack_files_as(Mode::Source, "custom-2", TOY).expect("files");
        let info: Vec<PackFileInfo> = files
            .iter()
            .map(|f| {
                let PackContent::Text(text) = &f.content else {
                    panic!("text");
                };
                file(&f.path, text)
            })
            .collect();
        let opened = open("custom-2", &info).expect("opens");
        assert_eq!(opened.mode, Mode::Source);
        assert!(opened.made_here);
        assert_eq!(opened.wgsl, TOY);
        assert_eq!(
            error_line("invalid argument at `files`: shader.glsl: line 6: Unknown variable: x"),
            Some(6)
        );
    }

    #[test]
    fn mouse_and_key_lines_add_their_settings_and_the_keyboard_channel() {
        let toy = "// @mouse\n// @key 32 \"Boost\"\n// @key 65\n// @iChannel1 keyboard\n\
                   void mainImage(out vec4 o, in vec2 c) { o = iMouse; }\n";
        let declared = declared_as(toy, Mode::Source).expect("declared");
        assert!(declared.mouse);
        assert_eq!(
            declared.keys,
            [(32, "Boost".to_owned()), (65, "Key 65".to_owned())]
        );
        let toml = source_toml_of("custom-2", &declared, GLSL_FILE);
        assert!(toml.contains("\nmouse = true\n"), "{toml}");
        assert!(
            toml.contains("\nkeys = { \"32\" = \"Boost\", \"65\" = \"Key 65\" }\n"),
            "{toml}"
        );
        assert!(toml.ends_with("inputs = [\"\", \"keyboard\"]\n"), "{toml}");
        let main = "void mainImage(out vec4 o, in vec2 c) { o = vec4(1.0); }\n";
        let bad = |text: &str, mode: Mode| declared_as(text, mode).unwrap_err();
        for (text, want) in [
            (format!("// @key 256\n{main}"), "0 to 255"),
            (format!("// @key 032\n{main}"), "0 to 255"),
            (
                format!("// @key 32\n// @key 32 \"Again\"\n{main}"),
                "reads key 32",
            ),
            (format!("// @mouse on\n{main}"), "a line of its own"),
            (format!("// @iChannel0 keyboard\n{main}"), "has none"),
            (
                format!("// @mouse\n// @param mouse_x float = 0 \"X\"\n{main}"),
                "another ID",
            ),
            (
                format!("// @key 32\n// @param key_32 bool = true\n{main}"),
                "another ID",
            ),
        ] {
            let e = bad(&text, Mode::Source);
            assert!(e.message.contains(want), "{text}: {e}");
        }
        let e = bad("// @mouse\n@fragment fn fs() {}", Mode::Filter);
        assert!(e.message.contains("for a shader source"), "{e}");
    }
}
