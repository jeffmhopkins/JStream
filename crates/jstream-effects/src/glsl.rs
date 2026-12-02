//! Shadertoy GLSL passes: a shader source's pass written as a Shadertoy
//! shader, `void mainImage(out vec4 fragColor, in vec2 fragCoord)`, translated to the
//! WGSL pass every other pass is.
//!
//! The pass's text (after the source's GLSL `common` file, when it has one) goes after a
//! generated GLSL prelude that declares Shadertoy's inputs (`iResolution`, `iTime`,
//! `iTimeDelta`, `iFrameRate`, `iFrame`, `iMouse`, `iDate`, `iSampleRate`,
//! `iChannelTime`, `iChannelResolution`), the source's parameters by their IDs, and
//! `iChannel0` to `iChannel3`. naga's GLSL front end reads it, and its WGSL back end
//! writes the module out again. A generated `fs` then sets the inputs from `sys`, `p`
//! and the pass's textures, calls `mainImage`, and returns what it wrote.
//!
//! What a Shadertoy shader expects, and how it is met:
//! - **Rows count up.** `fragCoord` is in pixels from the bottom left, at pixel centres,
//!   so a pass draws the right way up; a channel's `uv` and `texelFetch` rows count up
//!   too, from the image's bottom row, so every pass, image and scene reads the right
//!   way up. The audio image is read as Shadertoy's sound texture is: spectrum on the
//!   first row (`y` 0.25), waveform on the second (`y` 0.75).
//! - **Colour.** The last pass, the source's picture, writes sRGB code values and is
//!   opaque, as Shadertoy's canvas is: the generated `fs` decodes them to linear light
//!   and sets alpha to 1. An earlier pass is a buffer: it keeps exactly what it writes.
//!   An image or a scene reads as straight-alpha sRGB code values, as a Shadertoy
//!   texture does; a buffer reads what it wrote.
//! - **Channels are names.** `iChannel<n>` is the pass's `n`th input (a pass, an image,
//!   a scene parameter or `audio`); an empty name leaves that channel unbound, reading
//!   transparent black. `sampler2D` is the channel's number, so a function taking a
//!   `sampler2D` takes a channel. `texture`, `textureLod`, `textureGrad`, `texelFetch`
//!   and `textureSize` take one. Every read is at the image's full size: a source's
//!   images and passes have no mip levels, so bias, level and gradients are ignored.
//!   An image repeats, as a Shadertoy texture does; a pass, a scene and the audio clamp
//!   to the edge, as a Shadertoy buffer does.
//! - **Cube maps, mouse and keys.** A source's `cubes` (six square faces each, +X, −X,
//!   +Y, −Y, +Z, −Z, laid out by `cube_atlas` three across and two down and counted with
//!   its `images`) are read on a channel with a direction: vec3 overloads of `texture`,
//!   `textureLod` and `textureGrad`, through `jstream_cube_uv`. `mouse = true` adds the
//!   mouse settings that become `iMouse` (0 without them). Each `keys` entry is a switch
//!   setting `key_<code>`, read on the `keyboard` channel, which has no texture:
//!   `jstream_key` returns the switch for rows 0 and 2 and 0 for row 1.
//! - **Not there:** `iDate` is 0 but for its seconds (`w`), which are the media clock's
//!   (`sys.clock`), `iTimeDelta` is 1/60 and `iFrameRate` 60, and 3D textures have no
//!   channel. Buffers hold 16-bit floats, not Shadertoy's 32-bit ones.
//!
//! Every function, global and constant of the GLSL is renamed with a `glsl_` prefix in
//! the WGSL, so a Shadertoy shader's own `noise` or `hash` never meets the prelude's.
//! A GLSL `common` file goes into the GLSL passes only, and a WGSL one into the WGSL
//! passes only. An error in the GLSL names the `.glsl` file (the pass's or the
//! `common`'s) and its line; one in the translation says so.

use naga::front::glsl::{Frontend, Options};
use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{AddressSpace, ShaderStage, TypeInner};

use crate::shader::FieldType;

/// The most channels a GLSL pass reads, `iChannel0` to `iChannel3`.
pub const MAX_CHANNELS: usize = 4;

/// The prefix every GLSL name takes in the translated WGSL.
const PREFIX: &str = "glsl_";

/// Shadertoy's inputs, as the generated GLSL declares them.
const INPUTS: &str = "\
vec3 iResolution;
float iTime;
float iTimeDelta;
float iFrameRate;
int iFrame;
vec4 iMouse;
vec4 iDate;
float iSampleRate;
float iChannelTime[4];
vec3 iChannelResolution[4];
float jstream_mode[4];
";

/// The colour helpers an image or scene channel reads through: a texel as the host
/// stores it (`colour.wgsl`'s alpha modes), as straight-alpha sRGB code values.
const COLOUR: &str = "\
vec3 jstream_encode(vec3 c) {
    return mix(1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055, c * 12.92, lessThanEqual(c, vec3(0.0031308)));
}
vec3 jstream_decode(vec3 c) {
    return mix(pow(max((c + 0.055) / 1.055, vec3(0.0)), vec3(2.4)), c / 12.92, lessThanEqual(c, vec3(0.04045)));
}
vec4 jstream_texture_colour(vec4 c, float mode) {
    vec4 pm = c;
    if (mode > 2.5) {
        pm = vec4(c.rgb, 1.0);
    } else if (mode > 1.5) {
        vec3 s = c.a > 0.0 ? min(c.rgb / c.a, vec3(1.0)) : vec3(0.0);
        pm = vec4(jstream_decode(s) * c.a, c.a);
    } else if (mode > 0.5) {
        pm = vec4(c.rgb * c.a, c.a);
    }
    vec3 straight = pm.a > 0.0 ? pm.rgb / pm.a : vec3(0.0);
    return vec4(jstream_encode(straight), pm.a);
}
";

/// Where direction `d` falls in a cube map's atlas of `size` (three faces across, two
/// down, `+X −X +Y` then `−Y +Z −Z`), each face read as a cube map's is, kept half a
/// texel inside its face.
const CUBE: &str = "\
vec2 jstream_cube_uv(vec3 d, ivec2 size) {
    vec3 a = abs(d);
    float face;
    vec2 st;
    float m;
    if (a.x >= a.y && a.x >= a.z) {
        m = a.x; face = d.x > 0.0 ? 0.0 : 1.0; st = vec2(d.x > 0.0 ? -d.z : d.z, -d.y);
    } else if (a.y >= a.z) {
        m = a.y; face = d.y > 0.0 ? 2.0 : 3.0; st = vec2(d.x, d.y > 0.0 ? d.z : -d.z);
    } else {
        m = a.z; face = d.z > 0.0 ? 4.0 : 5.0; st = vec2(d.z > 0.0 ? d.x : -d.x, -d.y);
    }
    float half_texel = 1.0 / float(size.y);
    vec2 uv = clamp(st / max(m, 1e-6) * 0.5 + 0.5, vec2(half_texel), vec2(1.0 - half_texel));
    return (vec2(mod(face, 3.0), floor(face / 3.0)) + uv) / vec2(3.0, 2.0);
}
";

/// What a channel reads, which decides how it is sampled and what colour it returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelKind {
    /// A pass's picture: what it wrote, clamped to the edge.
    Pass,
    /// One of the pack's images: sRGB code values, repeating.
    Image,
    /// A scene parameter's composite: sRGB code values, clamped to the edge.
    Scene,
    /// The audio image: its values, clamped, rows as Shadertoy's sound texture.
    Audio,
    /// A cube map: its atlas of six faces, read with a direction.
    Cube,
    /// Shadertoy's keyboard, read from the `key_<code>` settings: no texture.
    Keyboard,
}

/// One bound channel.
#[derive(Clone, Debug)]
pub(crate) struct Channel {
    /// The input's name: its texture is `<name>_tex` in the generated header.
    pub name: String,
    /// Its index among the pass's bound inputs, for `input_alpha`.
    pub input: u32,
    /// What it reads.
    pub kind: ChannelKind,
}

/// A translation problem: in which text, at which line of it (from 1), and what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GlslError {
    /// Whether the problem is in the source's `common` file rather than the pass's.
    pub in_common: bool,
    /// The line, from 1, or `None` when the problem has no place in the text.
    pub line: Option<usize>,
    /// What is wrong.
    pub message: String,
}

impl GlslError {
    /// The message as a pack error writes it: `line <n>: <message>`.
    pub fn text(&self) -> String {
        match self.line {
            Some(line) => format!("line {line}: {}", self.message),
            None => self.message.clone(),
        }
    }
}

/// A Shadertoy pass to translate.
pub(crate) struct GlslPass<'a> {
    /// The source's GLSL `common` file, when it has one.
    pub common: Option<&'a str>,
    /// The pass's own file.
    pub code: &'a str,
    /// `iChannel0` to `iChannel3`: each bound channel, or `None`.
    pub channels: &'a [Option<Channel>],
    /// Whether this is the source's last pass, its picture.
    pub last: bool,
    /// The parameters with a uniform form, by ID, as `p` holds them.
    pub params: &'a [(String, FieldType)],
    /// Whether the source has the mouse settings `iMouse` reads.
    pub mouse: bool,
    /// The key codes the source reads, each a `key_<code>` setting.
    pub keys: &'a [u32],
}

/// The GLSL type of a `Params` field.
fn glsl_type(ty: FieldType) -> &'static str {
    match ty {
        FieldType::U32 => "uint",
        FieldType::I32 => "int",
        FieldType::F32 => "float",
        FieldType::Vec4 => "vec4",
    }
}

/// One function over every channel: `body(channel)` for each bound one, `fallback`
/// for any other number.
fn by_channel(
    signature: &str,
    channels: &[Option<Channel>],
    fallback: &str,
    body: impl Fn(usize, &Channel) -> String,
) -> String {
    let mut out = format!("{signature} {{\n");
    for (n, channel) in channels.iter().enumerate() {
        if let Some(channel) = channel {
            out.push_str(&format!("    if (c == {n}) {{ {} }}\n", body(n, channel)));
        }
    }
    out.push_str(&format!("    return {fallback};\n}}\n"));
    out
}

/// The GLSL before the shader's own text: its inputs, its parameters, its channels and
/// the macros that make `sampler2D` a channel number.
fn prelude(pass: &GlslPass<'_>) -> String {
    let mut g = String::from("#version 450\n");
    g.push_str("layout(set = 0, binding = 1) uniform sampler lin;\n");
    g.push_str("layout(set = 0, binding = 2) uniform sampler rep;\n");
    for channel in pass
        .channels
        .iter()
        .flatten()
        .filter(|c| c.kind != ChannelKind::Keyboard)
    {
        g.push_str(&format!(
            "layout(set = 0, binding = {}) uniform texture2D {}_tex;\n",
            jstream_render::FIRST_INPUT_BINDING + channel.input,
            channel.name
        ));
    }
    g.push_str(INPUTS);
    for (id, ty) in pass.params {
        g.push_str(&format!("{} {id};\n", glsl_type(*ty)));
    }
    g.push_str(COLOUR);
    // Shadertoy's keyboard: row 0 held, row 1 pressed this frame (never: a setting has
    // no edge), row 2 toggled, which a switch setting is.
    g.push_str("float jstream_key(int code, int row) {\n    if (row == 1) { return 0.0; }\n");
    for code in pass.keys {
        g.push_str(&format!(
            "    if (code == {code}) {{ return float(key_{code}); }}\n"
        ));
    }
    g.push_str("    return 0.0;\n}\n");
    g.push_str(CUBE);
    let image = |c: &Channel| {
        let sampler = if c.kind == ChannelKind::Image {
            "rep"
        } else {
            "lin"
        };
        format!("sampler2D({}_tex, {sampler})", c.name)
    };
    // Rows count up: every image is stored top row first, so `v` reads from the bottom.
    // The audio image's rows are its data, read as Shadertoy's sound texture.
    let flip_uv = |c: &Channel| {
        if matches!(c.kind, ChannelKind::Audio | ChannelKind::Cube) {
            "uv"
        } else {
            "vec2(uv.x, 1.0 - uv.y)"
        }
    };
    let colour = |n: usize, c: &Channel, value: &str| match c.kind {
        ChannelKind::Image | ChannelKind::Scene | ChannelKind::Cube => {
            format!("return jstream_texture_colour({value}, jstream_mode[{n}]);")
        }
        ChannelKind::Pass | ChannelKind::Audio | ChannelKind::Keyboard => {
            format!("return {value};")
        }
    };
    let sample = |n: usize, c: &Channel| {
        if c.kind == ChannelKind::Keyboard {
            return "return vec4(jstream_key(int(uv.x * 256.0), int(uv.y * 3.0)));".to_owned();
        }
        let value = format!("textureLod({}, {}, 0.0)", image(c), flip_uv(c));
        colour(n, c, &value)
    };
    for signature in [
        "vec4 jstream_texture(int c, vec2 uv)",
        "vec4 jstream_texture(int c, vec2 uv, float bias)",
        "vec4 jstream_textureLod(int c, vec2 uv, float level)",
        "vec4 jstream_textureGrad(int c, vec2 uv, vec2 dx, vec2 dy)",
    ] {
        g.push_str(&by_channel(signature, pass.channels, "vec4(0.0)", sample));
    }
    g.push_str(&by_channel(
        "vec4 jstream_texelFetch(int c, ivec2 q, int level)",
        pass.channels,
        "vec4(0.0)",
        |n, c| {
            if c.kind == ChannelKind::Keyboard {
                return "return vec4(jstream_key(q.x, q.y));".to_owned();
            }
            let size = format!("textureSize({}, 0)", image(c));
            let at = if c.kind == ChannelKind::Audio {
                "q".to_owned()
            } else {
                format!("ivec2(q.x, {size}.y - 1 - q.y)")
            };
            let value = format!(
                "texelFetch({}, clamp({at}, ivec2(0), {size} - 1), 0)",
                image(c)
            );
            colour(n, c, &value)
        },
    ));
    g.push_str(&by_channel(
        "ivec2 jstream_textureSize(int c, int level)",
        pass.channels,
        "ivec2(1)",
        |_, c| match c.kind {
            ChannelKind::Keyboard => "return ivec2(256, 3);".to_owned(),
            ChannelKind::Cube => format!("return textureSize({}, 0) / ivec2(3, 2);", image(c)),
            _ => format!("return textureSize({}, 0);", image(c)),
        },
    ));
    // A direction reads a cube map; any other channel reads transparent black.
    let cube = |n: usize, c: &Channel| {
        if c.kind == ChannelKind::Cube {
            let value = format!(
                "textureLod({}, jstream_cube_uv(d, textureSize({}, 0)), 0.0)",
                image(c),
                image(c)
            );
            colour(n, c, &value)
        } else {
            "return vec4(0.0);".to_owned()
        }
    };
    for signature in [
        "vec4 jstream_texture(int c, vec3 d)",
        "vec4 jstream_texture(int c, vec3 d, float bias)",
        "vec4 jstream_textureLod(int c, vec3 d, float level)",
        "vec4 jstream_textureGrad(int c, vec3 d, vec3 dx, vec3 dy)",
    ] {
        g.push_str(&by_channel(signature, pass.channels, "vec4(0.0)", cube));
    }
    g.push_str(
        "#define sampler2D int\n\
         #define iChannel0 0\n\
         #define iChannel1 1\n\
         #define iChannel2 2\n\
         #define iChannel3 3\n\
         #define texture jstream_texture\n\
         #define textureLod jstream_textureLod\n\
         #define textureGrad jstream_textureGrad\n\
         #define texelFetch jstream_texelFetch\n\
         #define textureSize jstream_textureSize\n\
         #define HW_PERFORMANCE 1\n",
    );
    g
}

/// The `fs` the translated module ends with: Shadertoy's inputs set, `mainImage`
/// called at this pixel, rows counting up, and its colour returned.
fn entry(pass: &GlslPass<'_>) -> String {
    let mut set = format!(
        "    {PREFIX}iResolution = vec3<f32>(sys.pass_size, 1.0);\n\
         \x20   {PREFIX}iTime = sys.time;\n\
         \x20   {PREFIX}iTimeDelta = 1.0 / 60.0;\n\
         \x20   {PREFIX}iFrameRate = 60.0;\n\
         \x20   {PREFIX}iFrame = i32(sys.frame);\n\
         \x20   {PREFIX}iMouse = {};\n\
         \x20   {PREFIX}iDate = vec4<f32>(0.0, 0.0, 0.0, sys.clock);\n\
         \x20   {PREFIX}iSampleRate = 48000.0;\n\
         \x20   {PREFIX}iChannelTime = array<f32, 4>(sys.time, sys.time, sys.time, sys.time);\n",
        if pass.mouse {
            // Shadertoy's sign convention: z is negative while the button is up, and w
            // is negative except on a click's first frame, which a setting has no
            // notion of.
            "vec4<f32>(vec2<f32>(p.mouse_x, p.mouse_y) * sys.pass_size, \
             select(-1.0, 1.0, p.mouse_down != 0u) * p.click_x * sys.pass_size.x, \
             -p.click_y * sys.pass_size.y)"
        } else {
            "vec4<f32>(0.0)"
        }
    );
    for (n, channel) in pass.channels.iter().enumerate() {
        if channel
            .as_ref()
            .is_some_and(|c| c.kind == ChannelKind::Keyboard)
        {
            set.push_str(&format!(
                "    {PREFIX}iChannelResolution[{n}] = vec3<f32>(256.0, 3.0, 1.0);\n"
            ));
        } else if let Some(c) = channel.as_ref().filter(|c| c.kind == ChannelKind::Cube) {
            set.push_str(&format!(
                "    {PREFIX}iChannelResolution[{n}] = vec3<f32>(vec2<f32>(textureDimensions({}_tex)) / vec2<f32>(3.0, 2.0), 1.0);\n\
                 \x20   {PREFIX}jstream_mode[{n}] = input_alpha({}u);\n",
                c.name, c.input
            ));
        } else if let Some(c) = channel {
            set.push_str(&format!(
                "    {PREFIX}iChannelResolution[{n}] = vec3<f32>(vec2<f32>(textureDimensions({}_tex)), 1.0);\n\
                 \x20   {PREFIX}jstream_mode[{n}] = input_alpha({}u);\n",
                c.name, c.input
            ));
        }
    }
    for (id, _) in pass.params {
        set.push_str(&format!("    {PREFIX}p_{id}_v = p.{id};\n"));
    }
    let out = if pass.last {
        "vec4<f32>(srgb_to_linear(clamp(colour.rgb, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0)"
    } else {
        "colour"
    };
    format!(
        "\n@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> {{\n{set}\
         \x20   var colour = vec4<f32>(0.0);\n\
         \x20   {PREFIX}mainImage(&colour, vec2<f32>(in.pos.x, sys.pass_size.y - in.pos.y));\n\
         \x20   return {out};\n}}\n"
    )
}

/// Line `line` (from 1) of the whole GLSL text as a line of the common file or the pass:
/// `starts` holds the first line of each.
fn place(
    line: usize,
    common_start: usize,
    code_start: usize,
    has_common: bool,
) -> (bool, Option<usize>) {
    if line >= code_start {
        (false, Some(line - code_start + 1))
    } else if has_common && line >= common_start {
        (true, Some(line - common_start + 1))
    } else {
        (false, None)
    }
}

/// Translates `pass` to the WGSL of a shader-source pass: what goes after the generated
/// header, defining `fs`. The error names the line of the common file or the pass it is
/// at.
pub(crate) fn translate(pass: &GlslPass<'_>) -> Result<String, GlslError> {
    let mut text = prelude(pass);
    let common_start = text.matches('\n').count() + 1;
    if let Some(common) = pass.common {
        text.push_str(common);
        text.push('\n');
    }
    let code_start = text.matches('\n').count() + 1;
    text.push_str(pass.code);
    text.push_str(
        "\nlayout(location = 0) out vec4 jstream_out;\nvoid main() { jstream_out = vec4(0.0); }\n",
    );
    let at = |location: Option<naga::SourceLocation>| -> (bool, Option<usize>) {
        match location {
            Some(l) => place(
                l.line_number as usize,
                common_start,
                code_start,
                pass.common.is_some(),
            ),
            None => (false, None),
        }
    };
    let mut module = Frontend::default()
        .parse(&Options::from(ShaderStage::Fragment), &text)
        .map_err(|errors| {
            let first = errors.errors.first();
            let (in_common, line) = at(first.and_then(|e| e.location(&text)));
            let message = first.map_or_else(
                || "the GLSL does not parse".to_owned(),
                |e| e.kind.to_string(),
            );
            GlslError {
                in_common,
                line,
                message,
            }
        })?;
    if !module
        .functions
        .iter()
        .any(|(_, f)| f.name.as_deref() == Some("mainImage"))
    {
        return Err(GlslError {
            in_common: false,
            line: None,
            message: "defines no `void mainImage(out vec4 fragColor, in vec2 fragCoord)`".into(),
        });
    }
    module.entry_points.clear();
    // Every name of the GLSL's own gets the prefix; the textures and samplers keep the
    // names the generated header gives them, and their declarations are dropped below.
    let param_ids: Vec<&str> = pass.params.iter().map(|(id, _)| id.as_str()).collect();
    for (_, f) in module.functions.iter_mut() {
        if let Some(name) = &f.name {
            f.name = Some(format!("{PREFIX}{name}"));
        }
    }
    for (_, g) in module.global_variables.iter_mut() {
        if g.space == AddressSpace::Private
            && let Some(name) = &g.name
        {
            g.name = Some(if param_ids.contains(&name.as_str()) {
                format!("{PREFIX}p_{name}_v")
            } else {
                format!("{PREFIX}{name}")
            });
        }
    }
    for (_, c) in module.constants.iter_mut() {
        if let Some(name) = &c.name {
            c.name = Some(format!("{PREFIX}{name}"));
        }
    }
    // Its structs too, so one may be called `VsOut` or `System`. `replace` keeps each
    // handle, the renamed type taking the old one's place.
    let structs: Vec<_> = module
        .types
        .iter()
        .filter(|(_, t)| t.name.is_some() && matches!(t.inner, TypeInner::Struct { .. }))
        .map(|(h, t)| (h, t.clone()))
        .collect();
    for (handle, mut ty) in structs {
        ty.name = ty.name.map(|name| format!("{PREFIX}{name}"));
        module.types.replace(handle, ty);
    }
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| {
            let (in_common, line) = at(e.location(&text));
            GlslError {
                in_common,
                line,
                message: e.as_inner().to_string(),
            }
        })?;
    let wgsl =
        naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
            .map_err(|e| GlslError {
                in_common: false,
                line: None,
                message: format!("can't be written as WGSL: {e}"),
            })?;
    let mut out = drop_bindings(&wgsl);
    out.push_str(&entry(pass));
    Ok(out)
}

/// `wgsl` without its resource declarations (`@group(..) @binding(..) var ..;`, on one
/// line or two): the generated header declares the same textures and samplers.
fn drop_bindings(wgsl: &str) -> String {
    let mut out = String::with_capacity(wgsl.len());
    let mut lines = wgsl.lines();
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("@group(") {
            if !line.contains(';') {
                lines.next();
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}
