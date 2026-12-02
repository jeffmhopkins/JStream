//! Shadertoy GLSL passes (ADR-0301): manifests, translation errors, and drawing on the
//! test adapter the right way up and in the right colours.

use std::sync::Arc;

use serde_json::json;

use crate::tests::{Temp, compositor, near, read, settings, write};
use crate::{Pack, PackError};

const PRELUDE: &str = jstream_render::FILTER_PRELUDE;

/// A pack of one source, `st/toy`, 16 × 16 pixels, whose passes are `passes` (each an
/// `[[source.pass]]` table's lines) after `extra` lines of the `[[source]]` table.
fn manifest(extra: &str, passes: &[&str]) -> String {
    let mut out = format!(
        "[pack]\nid = \"st\"\nname = \"Shadertoy\"\n\n[[source]]\nid = \"toy\"\nname = \"Toy\"\n\
         version = 1\nwidth = 16\nheight = 16\n{extra}\n"
    );
    for pass in passes {
        out.push_str("\n[[source.pass]]\n");
        out.push_str(pass);
        out.push('\n');
    }
    out
}

/// Writes `files` (path, text) into a fresh pack folder and loads it.
fn load(name: &str, files: &[(&str, &str)]) -> (Temp, Result<Pack, PackError>) {
    let temp = Temp::new(name);
    for (path, text) in files {
        write(&temp.0.join(path), text);
    }
    let pack = Pack::load(&temp.0, PRELUDE);
    (temp, pack)
}

fn error(name: &str, files: &[(&str, &str)]) -> String {
    match load(name, files).1 {
        Ok(_) => panic!("{name}: the pack loaded"),
        Err(e) => e.to_string(),
    }
}

/// An RGBA8 PNG of `width` × `height` straight-alpha sRGB pixels, top row first.
fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(rgba).expect("data");
    }
    bytes
}

/// Draws source `st/toy` of `pack` at its 16 × 16 size, `frames` times, and reads the
/// last frame back as sRGB RGBA8, top row first.
fn draw(pack: &Pack, frames: usize, scene: Option<(u32, u32, &[u8])>) -> Option<Vec<u8>> {
    draw_set(pack, frames, scene, &[])
}

/// [`draw`] with `values` set as well as the size.
fn draw_set(
    pack: &Pack,
    frames: usize,
    scene: Option<(u32, u32, &[u8])>,
    values: &[(&str, serde_json::Value)],
) -> Option<Vec<u8>> {
    let mut opened = compositor()?;
    let compositor = &mut opened.compositor;
    let source = pack.source("st/toy").expect("the source");
    let mut all = vec![("width", json!(16)), ("height", json!(16))];
    all.extend(values.iter().cloned());
    let mut filter = source.video_filter(&settings(&all));
    if let Some((w, h, rgba)) = scene {
        let image = compositor.upload_rgba8(w, h, rgba).expect("upload");
        filter.set_input(0, Some(Arc::new(image)));
    }
    let stand_in = compositor.upload_rgba8(1, 1, &[0; 4]).expect("upload");
    let mut last = None;
    for frame in 0..frames {
        let clock = jstream_render::FilterClock {
            seconds: frame as f64 / 60.0,
            beat: 0.0,
            ..jstream_render::FilterClock::default()
        };
        let out = compositor
            .apply_filter(&mut filter, &stand_in, clock)
            .expect("draws");
        assert_eq!((out.width(), out.height()), (16, 16));
        last = Some(read(compositor, &out));
    }
    last
}

/// The 16 × 16 picture of one colour per half: `top` on the top 8 rows, `bottom` below.
fn rows(top: [u8; 4], bottom: [u8; 4]) -> Vec<u8> {
    let mut out = top.repeat(16 * 8);
    out.extend(bottom.repeat(16 * 8));
    out
}

/// Bottom half green, top half red, through `fragCoord`, which counts rows up from the
/// bottom; blue 0.5 as an sRGB code value is 128 out.
const ROWS: &str = r#"
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / iResolution.xy;
    fragColor = uv.y < 0.5 ? vec4(0.0, 1.0, 0.5, 0.25) : vec4(1.0, 0.0, 0.5, 0.25);
}
"#;

#[test]
fn a_shadertoy_pass_draws_the_right_way_up_in_srgb_and_opaque() {
    let (_temp, pack) = load(
        "glsl-rows",
        &[
            (
                "effect.toml",
                &manifest("", &["id = \"image\"\nshader = \"image.glsl\""]),
            ),
            ("image.glsl", ROWS),
        ],
    );
    let pack = pack.expect("loads");
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    // Shadertoy's canvas ignores alpha: the picture is opaque.
    near(&pixels, &rows([255, 0, 128, 255], [0, 255, 128, 255]), 2);
}

/// Buffer A keeps its last frame and adds one to red each frame from black, so it
/// counts frames; it reads itself, and the image pass reads it, each by
/// `texelFetch` and `texture` at the pixel's own place.
const COUNT: &str = r#"
void mainImage(out vec4 o, in vec2 fragCoord) {
    vec4 last = texelFetch(iChannel0, ivec2(fragCoord), 0);
    o = iFrame == 0 ? vec4(0.0) : last + vec4(1.0 / 255.0, 0.0, 0.0, 0.0);
    // A row marker, to show the buffer is read the right way up.
    o.g = fragCoord.y < 8.0 ? 1.0 : 0.0;
}
"#;

const SHOW: &str = r#"
void mainImage(out vec4 o, in vec2 fragCoord) {
    o = vec4(texture(iChannel0, fragCoord / iResolution.xy).rg, 0.0, 1.0);
}
"#;

#[test]
fn a_buffer_reads_its_last_frame_and_the_next_pass_reads_it_up_the_right_way() {
    let (_temp, pack) = load(
        "glsl-buffer",
        &[
            (
                "effect.toml",
                &manifest(
                    "",
                    &[
                        "id = \"buffer_a\"\nshader = \"a.glsl\"\ninputs = [\"buffer_a\"]",
                        "id = \"image\"\nshader = \"image.glsl\"\ninputs = [\"buffer_a\"]",
                    ],
                ),
            ),
            ("a.glsl", COUNT),
            ("image.glsl", SHOW),
        ],
    );
    let pack = pack.expect("loads");
    let Some(pixels) = draw(&pack, 4, None) else {
        return;
    };
    // Frames 1 to 3 added 3/255 to red, which the image pass writes as code values: the
    // sRGB decode and encode of the picture cancel. Green marks the bottom half.
    near(&pixels, &rows([3, 0, 0, 255], [3, 255, 0, 255]), 1);
}

/// Reads its image and its scene at the bottom left and the top left, by `texture`
/// and by `texelFetch`, and a setting by its ID.
const READS: &str = r#"
vec4 at(sampler2D s, vec2 uv) { return texture(s, uv); }
void mainImage(out vec4 o, in vec2 fragCoord) {
    bool bottom = fragCoord.y < 8.0;
    if (fragCoord.x < 4.0) {
        o = at(iChannel0, vec2(0.5, bottom ? 0.25 : 0.75));
    } else if (fragCoord.x < 8.0) {
        o = texelFetch(iChannel0, ivec2(0, bottom ? 0 : 1), 0);
    } else if (fragCoord.x < 12.0) {
        o = texture(iChannel2, vec2(0.5, bottom ? 0.25 : 0.75));
    } else {
        o = vec4(vec3(level), 1.0) + texture(iChannel1, vec2(0.5)) * 0.0;
    }
}
"#;

#[test]
fn images_scenes_and_settings_read_as_shadertoy_reads_them() {
    // Top row red, bottom row green, as a PNG and as a scene.
    let image = [255, 0, 0, 255, 0, 255, 0, 255];
    let extra = "images = { tile = \"tile.png\" }\n\n[[source.param]]\nid = \"sky\"\n\
                 label = \"Sky\"\ntype = \"scene\"\n\n[[source.param]]\nid = \"level\"\n\
                 label = \"Level\"\ntype = \"float\"\nmin = 0.0\nmax = 1.0\ndefault = 0.5\n";
    let temp = Temp::new("glsl-reads");
    write(
        &temp.0.join("effect.toml"),
        &manifest(
            extra,
            &["id = \"image\"\nshader = \"image.glsl\"\ninputs = [\"tile\", \"\", \"sky\"]"],
        ),
    );
    write(&temp.0.join("image.glsl"), READS);
    std::fs::write(temp.0.join("tile.png"), png(1, 2, &image)).expect("png");
    let pack = Pack::load(&temp.0, PRELUDE).expect("loads");
    let Some(pixels) = draw(&pack, 1, Some((1, 2, &image))) else {
        return;
    };
    let (red, green) = ([255, 0, 0, 255], [0, 255, 0, 255]);
    let grey = [128, 128, 128, 255];
    let mut want = Vec::new();
    for row in [red, green] {
        let line = [row.repeat(12), grey.repeat(4)].concat();
        want.extend(line.repeat(8));
    }
    near(&pixels, &want, 2);
}

#[test]
fn a_shadertoy_shader_keeps_its_own_noise_and_reads_settings_and_common() {
    let common = "float noise(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }\n\
                  float hash12(vec2 p) { return noise(p); }\n#define ONE 1.0\n";
    let code = "void mainImage(out vec4 o, in vec2 c) { o = vec4(hash12(c) * 0.0 + ONE * gain, 0.0, 0.0, 1.0); }\n";
    let extra = "common = \"common.glsl\"\n\n[[source.param]]\nid = \"gain\"\nlabel = \"Gain\"\n\
                 type = \"float\"\nmin = 0.0\nmax = 1.0\ndefault = 1.0\n";
    let (_temp, pack) = load(
        "glsl-common",
        &[
            (
                "effect.toml",
                &manifest(extra, &["id = \"image\"\nshader = \"image.glsl\""]),
            ),
            ("common.glsl", common),
            ("image.glsl", code),
        ],
    );
    let pack = pack.expect("loads");
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    near(&pixels, &[255, 0, 0, 255].repeat(256), 2);
}

#[test]
fn glsl_errors_name_the_file_and_line() {
    let one = manifest("", &["id = \"image\"\nshader = \"image.glsl\""]);
    let message = error(
        "glsl-bad-line",
        &[
            ("effect.toml", &one),
            (
                "image.glsl",
                "void mainImage(out vec4 o, in vec2 c) {\n    o = vec4(nope);\n}\n",
            ),
        ],
    );
    assert!(message.contains("image.glsl: line 2:"), "{message}");
    assert!(message.contains("nope"), "{message}");

    let message = error(
        "glsl-no-main",
        &[("effect.toml", &one), ("image.glsl", "void main2() {}\n")],
    );
    assert!(message.contains("defines no `void mainImage"), "{message}");

    let message = error(
        "glsl-bad-common",
        &[
            (
                "effect.toml",
                &manifest(
                    "common = \"common.glsl\"",
                    &["id = \"image\"\nshader = \"image.glsl\""],
                ),
            ),
            ("common.glsl", "float f() {\n  return nope;\n}\n"),
            ("image.glsl", ROWS),
        ],
    );
    assert!(message.contains("common.glsl: line 2:"), "{message}");
}

#[test]
fn glsl_manifest_rules() {
    let code = [("image.glsl", ROWS), ("a.wgsl", ""), ("x.glsl", ROWS)];
    let check = |name: &str, toml: String, want: &str| {
        let mut files = vec![("effect.toml", toml.as_str())];
        files.extend(code);
        let message = error(name, &files);
        assert!(message.contains(want), "{name}: {message}");
    };
    // An effect is WGSL only.
    check(
        "glsl-effect",
        "[pack]\nid = \"st\"\nname = \"S\"\n[[effect]]\nid = \"e\"\nname = \"E\"\nversion = 1\nshader = \"x.glsl\"\n".into(),
        "must name a `.wgsl` file",
    );
    // Four channels at most.
    check(
        "glsl-five",
        manifest(
            "images = { a = \"a.png\", b = \"b.png\", c = \"c.png\", d = \"d.png\", e = \"e.png\" }",
            &[
                "id = \"image\"\nshader = \"image.glsl\"\ninputs = [\"a\", \"b\", \"c\", \"d\", \"e\"]",
            ],
        ),
        "at most 4 names",
    );
    // An empty channel is a GLSL pass's only.
    check(
        "glsl-empty-wgsl",
        manifest(
            "",
            &["id = \"image\"\nshader = \"a.wgsl\"\ninputs = [\"\"]"],
        ),
        "names no pass",
    );
    // Neither WGSL nor GLSL.
    check(
        "glsl-hlsl",
        manifest("", &["id = \"image\"\nshader = \"image.hlsl\""]),
        "must name a `.wgsl` or a `.glsl` file",
    );
}

/// A WGSL pass and a GLSL pass mix in one source, each with its own `common` language:
/// a GLSL common is not read by the WGSL pass.
#[test]
fn a_wgsl_pass_reads_a_glsl_buffer_the_right_way_up() {
    let wgsl =
        "@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> { return buffer_a(in.uv); }\n";
    let (_temp, pack) = load(
        "glsl-mixed",
        &[
            (
                "effect.toml",
                &manifest(
                    "common = \"common.glsl\"",
                    &[
                        "id = \"buffer_a\"\nshader = \"a.glsl\"",
                        "id = \"image\"\nshader = \"image.wgsl\"\ninputs = [\"buffer_a\"]",
                    ],
                ),
            ),
            ("common.glsl", "#define GREEN vec4(0.0, 1.0, 0.0, 1.0)\n"),
            (
                "a.glsl",
                "void mainImage(out vec4 o, in vec2 c) { o = c.y < 8.0 ? GREEN : vec4(1.0, 0.0, 0.0, 1.0); }\n",
            ),
            ("image.wgsl", wgsl),
        ],
    );
    let pack = pack.expect("loads");
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    near(&pixels, &rows([255, 0, 0, 255], [0, 255, 0, 255]), 2);
}

/// The WGSL error for a name the prelude defines says it is built in.
#[test]
fn a_wgsl_shader_redefining_a_built_in_is_told_so() {
    let message = error(
        "wgsl-noise",
        &[
            (
                "effect.toml",
                &manifest("", &["id = \"image\"\nshader = \"image.wgsl\""]),
            ),
            (
                "image.wgsl",
                "fn noise(p: vec2<f32>) -> f32 { return 0.0; }\n@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> { return vec4<f32>(noise(in.uv)); }\n",
            ),
        ],
    );
    assert!(message.contains("redefinition of `noise`"), "{message}");
    assert!(message.contains("`noise` is built in"), "{message}");
}

#[test]
fn a_shadertoy_pass_reads_the_daw_data_on_a_channel() {
    let (_temp, pack) = load(
        "glsl-daw",
        &[
            (
                "effect.toml",
                &manifest(
                    "daw = true",
                    &["id = \"image\"\nshader = \"image.glsl\"\ninputs = [\"daw\"]"],
                ),
            ),
            (
                "image.glsl",
                "void mainImage(out vec4 o, in vec2 c) {\n    \
                 o = vec4(texelFetch(iChannel0, ivec2(0, 0), 0).rgb, 1.0);\n}\n",
            ),
        ],
    );
    let pack = pack.expect("loads");
    // With nothing playing the data reads 0, so the picture is black.
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    near(&pixels, &[0, 0, 0, 255].repeat(256), 2);
}

/// Eight cells of 4 × 8 pixels, each reading the cube map one way: across the bottom
/// +X, −X, +Y, −Y; across the top +Z above and below its middle, −Z, and white when a
/// face is 2 pixels across.
const CUBE: &str = r#"
void mainImage(out vec4 o, in vec2 fragCoord) {
    int cell = int(fragCoord.x) / 4 + (fragCoord.y < 8.0 ? 0 : 4);
    vec3 d[7] = vec3[7](vec3(1, 0, 0), vec3(-1, 0, 0), vec3(0, 1, 0), vec3(0, -1, 0),
                        vec3(0, 0.5, 1), vec3(0, -0.5, 1), vec3(0, 0, -1));
    o = cell == 7 ? vec4(iChannelResolution[0].x == 2.0 ? 1.0 : 0.0)
                  : texture(iChannel0, d[cell]);
    o.a = 1.0;
}
"#;

/// The faces of [`CUBE`]'s cube map: one colour each, but +Z red on its top row and
/// green below.
fn cube_faces() -> [Vec<u8>; 6] {
    let solid = |c: [u8; 4]| png(2, 2, &c.repeat(4));
    [
        solid([255, 255, 0, 255]),
        solid([0, 255, 255, 255]),
        solid([255, 0, 255, 255]),
        solid([0, 0, 255, 255]),
        png(
            2,
            2,
            &[[255, 0, 0, 255].repeat(2), [0, 255, 0, 255].repeat(2)].concat(),
        ),
        solid([128, 128, 128, 255]),
    ]
}

#[test]
fn a_cube_map_reads_each_face_the_right_way_up() {
    let temp = Temp::new("glsl-cube");
    let names = ["px", "nx", "py", "ny", "pz", "nz"];
    let list = names.map(|n| format!("\"{n}.png\"")).join(", ");
    write(
        &temp.0.join("effect.toml"),
        &manifest(
            &format!("cubes = {{ sky = [{list}] }}"),
            &["id = \"image\"\nshader = \"image.glsl\"\ninputs = [\"sky\"]"],
        ),
    );
    write(&temp.0.join("image.glsl"), CUBE);
    for (name, face) in names.iter().zip(cube_faces()) {
        std::fs::write(temp.0.join(format!("{name}.png")), face).expect("png");
    }
    let pack = Pack::load(&temp.0, PRELUDE).expect("loads");
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    let bottom = [
        [255, 255, 0, 255],
        [0, 255, 255, 255],
        [255, 0, 255, 255],
        [0, 0, 255, 255],
    ];
    let top = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [128, 128, 128, 255],
        [255, 255, 255, 255],
    ];
    let line = |cells: [[u8; 4]; 4]| cells.iter().flat_map(|c| c.repeat(4)).collect::<Vec<_>>();
    let want = [line(top).repeat(8), line(bottom).repeat(8)].concat();
    near(&pixels, &want, 2);
}

/// Red is `iMouse.x`, green `iMouse.y` over the size; blue is 1 when `iMouse.z` is
/// positive (the button is down) and the space key is held, and 0.5 when only one is.
const POINTER: &str = r#"
void mainImage(out vec4 o, in vec2 fragCoord) {
    float down = iMouse.z > 0.0 ? 0.5 : 0.0;
    float key = texelFetch(iChannel1, ivec2(32, 0), 0).x * 0.5;
    float toggled = texelFetch(iChannel1, ivec2(32, 2), 0).x;
    float pressed = texelFetch(iChannel1, ivec2(32, 1), 0).x;
    float other = texture(iChannel1, vec2(65.5 / 256.0, 0.5 / 3.0)).x;
    o = vec4(iMouse.xy / iResolution.xy, down + key, 1.0);
    // Held is toggled; nothing is "pressed this frame", and a key not declared is up.
    if (toggled != key * 2.0 || pressed != 0.0 || other != 0.0) { o = vec4(0.0); }
}
"#;

#[test]
fn the_mouse_and_keys_are_settings_imouse_and_the_keyboard_read() {
    let (_temp, pack) = load(
        "glsl-pointer",
        &[
            (
                "effect.toml",
                &manifest(
                    "mouse = true\nkeys = { 32 = \"Boost\" }",
                    &["id = \"image\"\nshader = \"image.glsl\"\ninputs = [\"\", \"keyboard\"]"],
                ),
            ),
            ("image.glsl", POINTER),
        ],
    );
    let pack = pack.expect("loads");
    let params = &pack
        .source("st/toy")
        .expect("the source")
        .descriptor()
        .params;
    let ids: Vec<&str> = params.iter().map(|p| p.id.as_str()).collect();
    for id in [
        "mouse_x",
        "mouse_y",
        "mouse_down",
        "click_x",
        "click_y",
        "key_32",
    ] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    let Some(up) = draw(&pack, 1, None) else {
        return;
    };
    // The pointer starts in the middle, the button and key up.
    near(&up, &[128, 128, 0, 255].repeat(256), 2);
    let down = draw_set(
        &pack,
        1,
        None,
        &[
            ("mouse_x", json!(0.25)),
            ("mouse_y", json!(1.0)),
            ("mouse_down", json!(true)),
            ("click_x", json!(0.5)),
            ("key_32", json!(true)),
        ],
    )
    .expect("draws");
    near(&down, &[64, 255, 255, 255].repeat(256), 2);
}

#[test]
fn cube_mouse_and_key_manifest_rules() {
    let pass = "id = \"image\"\nshader = \"image.glsl\"";
    let cases: [(&str, &str, &str); 6] = [
        ("cubes = { sky = [\"a.png\"] }", pass, "six face images"),
        ("keys = { 300 = \"Big\" }", pass, "0 to 255"),
        ("keys = { 032 = \"Pad\" }", pass, "0 to 255"),
        (
            "mouse = true\n\n[[source.param]]\nid = \"mouse_x\"\nlabel = \"X\"\ntype = \"bool\"\ndefault = false\n",
            pass,
            "mouse_x",
        ),
        (
            "keys = { 32 = \"Space\" }",
            "id = \"image\"\nshader = \"image.wgsl\"\ninputs = [\"keyboard\"]",
            "only a GLSL pass reads `keyboard`",
        ),
        (
            "keys = { 32 = \"Space\" }\nimages = { keyboard = \"k.png\" }",
            pass,
            "keyboard",
        ),
    ];
    for (n, (extra, pass, want)) in cases.iter().enumerate() {
        let message = error(
            &format!("glsl-rules-{n}"),
            &[
                ("effect.toml", &manifest(extra, &[pass])),
                ("image.glsl", ROWS),
                (
                    "image.wgsl",
                    "@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> { return vec4<f32>(0.0); }\n",
                ),
            ],
        );
        assert!(message.contains(want), "case {n}: {message}");
    }
}

#[test]
fn a_wgsl_pass_reads_a_cube_map_by_direction() {
    let temp = Temp::new("wgsl-cube");
    let names = ["px", "nx", "py", "ny", "pz", "nz"];
    let list = names.map(|n| format!("\"{n}.png\"")).join(", ");
    write(
        &temp.0.join("effect.toml"),
        &manifest(
            &format!("cubes = {{ sky = [{list}] }}"),
            &["id = \"image\"\nshader = \"image.wgsl\"\ninputs = [\"sky\"]"],
        ),
    );
    // Top half looks along +Z above the middle, bottom half below it.
    write(
        &temp.0.join("image.wgsl"),
        "@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> {\n    \
         return sky_cube(vec3<f32>(0.0, select(-0.5, 0.5, in.uv.y < 0.5), 1.0));\n}\n",
    );
    for (name, face) in names.iter().zip(cube_faces()) {
        std::fs::write(temp.0.join(format!("{name}.png")), face).expect("png");
    }
    let pack = Pack::load(&temp.0, PRELUDE).expect("loads");
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    near(&pixels, &rows([255, 0, 0, 255], [0, 255, 0, 255]), 2);
}

/// Structs named as the prelude's are the shader's own.
const STRUCTS: &str = r#"
struct VsOut { vec3 colour; };
struct System { float gain; };
VsOut shade(System s) { return VsOut(vec3(s.gain, 0.0, 1.0)); }
void mainImage(out vec4 o, in vec2 fragCoord) {
    o = vec4(shade(System(1.0)).colour, 1.0);
}
"#;

#[test]
fn a_shadertoy_shader_names_its_structs_as_it_likes() {
    let (_temp, pack) = load(
        "glsl-structs",
        &[
            (
                "effect.toml",
                &manifest("", &["id = \"image\"\nshader = \"image.glsl\""]),
            ),
            ("image.glsl", STRUCTS),
        ],
    );
    let pack = pack.expect("loads");
    let Some(pixels) = draw(&pack, 1, None) else {
        return;
    };
    near(&pixels, &[255, 0, 255, 255].repeat(256), 2);
}
