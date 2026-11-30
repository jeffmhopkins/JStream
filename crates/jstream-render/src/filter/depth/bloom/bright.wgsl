// Depth bloom's bright pass (ADR-0151 decision 8): the input's light above a threshold
// of linear luma of its straight colour, fading in over a soft knee, premultiplied so a
// transparent pixel gives none. It is drawn at half the input's size: each texel the
// 1 / (1 + luma) weighted mean of the 2 x 2 it covers, its distance the first's. `aux` is the scene's view depth (red: 1 / w = f / D, 0
// where nothing was drawn) when `focal` is above 0: then light at distance D fades
// linearly to nothing at `far` when that is above 0.
//
// Alpha carries the texel's 1 / w (0 without a view depth) to the blur, which needs
// each tap's distance: nothing reads the glow's own alpha, and a tap's colour and
// distance then come from one load, not one of this image and one of the full-size depth.

// Whether every channel of `c` is a finite number, tested on the bits (WGSL lets a
// compiler fold `c != c` away). A texel that isn't gives no light: blurred, it would
// spread into a black square.
fn finite4(c: vec4<f32>) -> bool {
    let e = bitcast<vec4<u32>>(c) & vec4<u32>(0x7f800000u);
    return all(e != vec4<u32>(0x7f800000u));
}

struct Params {
    threshold: f32,
    knee: f32,
    focal: f32,
    far: f32,
}

@group(0) @binding(4) var<uniform> p: Params;

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.pos.xy) * 2;
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var k = 0; k < 4; k++) {
        let c = texel(px + vec2<i32>(k % 2, k / 2));
        if !finite4(c) {
            continue;
        }
        let s = unpremul(c);
        let bright = c.rgb * smoothstep(p.threshold - p.knee, p.threshold + p.knee, luma(s.rgb));
        // Each texel weighs 1 / (1 + its luma) (Karis's average): an even area keeps its
        // mean, and a lone texel far brighter than its neighbours (a highlight that one
        // frame lands on a pixel and the next misses) gives about one texel's worth
        // rather than flashing the whole glow.
        let w = 1.0 / (1.0 + luma(bright));
        sum += bright * w;
        weights += w;
    }
    let c = select(vec3<f32>(0.0), sum / weights, weights > 0.0);
    var w = 1.0;
    var inverse_w = 0.0;
    if p.focal > 0.0 {
        inverse_w = textureLoad(aux_tex, min(px, vec2<i32>(frame.aux_size) - 1), 0).r;
        if p.far > 0.0 && inverse_w > 0.0 {
            w = w * clamp(1.0 - p.focal / inverse_w / p.far, 0.0, 1.0);
        }
    }
    return vec4<f32>(c * w, inverse_w);
}
