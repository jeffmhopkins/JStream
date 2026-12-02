// @name VHS tape
//
// A worn videotape: colour bleeding sideways, wobbling lines, tracking noise rolling
// through and soft, low-resolution chroma.
//
// @param wobble float 0..1 = 0.4 "Wobble"
// @param bleed float 0..1 = 0.5 "Colour bleed"
// @param noise float 0..1 = 0.35 "Noise"
// @param tracking float 0..1 = 0.3 "Tracking errors"

fn rnd(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

fn ycc(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(c, vec3<f32>(0.299, 0.587, 0.114)),
        dot(c, vec3<f32>(-0.169, -0.331, 0.5)),
        dot(c, vec3<f32>(0.5, -0.419, -0.081)),
    );
}

fn rgb_of(y: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(y.x + 1.402 * y.z, y.x - 0.344 * y.y - 0.714 * y.z, y.x + 1.772 * y.y);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let t = frame.time;
    var uv = in.uv;
    let line = floor(uv.y * 240.0);
    // Each line slides a little, more in a tracking band rolling down the frame.
    let band = smoothstep(0.06, 0.0, abs(fract(uv.y - t * 0.11) - 0.5)) * p.tracking;
    uv.x = uv.x + (rnd(vec2<f32>(line, floor(t * 30.0))) - 0.5) * 0.004 * p.wobble;
    uv.x = uv.x + sin(uv.y * 30.0 + t * 2.0) * 0.0015 * p.wobble + band * 0.03 * rnd(vec2<f32>(line, t));
    let luma_ = ycc(linear_to_srgb(max(unpremul(src(uv)).rgb, vec3<f32>(0.0)))).x;
    // Chroma is blurred and shifted sideways.
    var chroma = vec2<f32>(0.0);
    let spread = 0.012 * p.bleed;
    for (var i = 0; i < 8; i++) {
        let o = (f32(i) / 7.0) * spread;
        chroma = chroma + ycc(linear_to_srgb(max(unpremul(src(uv + vec2<f32>(o + spread * 0.3, 0.0))).rgb, vec3<f32>(0.0)))).yz;
    }
    chroma = chroma / 8.0;
    var g = rgb_of(vec3<f32>(luma_, chroma));
    let n = rnd(vec2<f32>(in.pos.x * 0.37 + t * 91.0, in.pos.y * 1.7 + t * 47.0));
    g = g + (n - 0.5) * 0.15 * p.noise + band * n * 0.5;
    return vec4<f32>(srgb_to_linear(clamp(g, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
