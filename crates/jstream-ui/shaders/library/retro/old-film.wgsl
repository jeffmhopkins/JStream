// @name Old film
//
// Silent-era footage: sepia, flicker, gate weave, dust and vertical scratches.
//
// @param sepia float 0..1 = 0.8 "Sepia"
// @param flicker float 0..0.5 = 0.12 "Flicker"
// @param dirt float 0..1 = 0.5 "Dust and scratches"
// @param weave float 0..0.01 = 0.002 "Gate weave"

fn rnd(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let f = floor(frame.time * 18.0);
    let uv = in.uv + vec2<f32>(rnd(vec2<f32>(f, 1.0)) - 0.5, rnd(vec2<f32>(f, 2.0)) - 0.5) * p.weave;
    var g = linear_to_srgb(max(unpremul(src(uv)).rgb, vec3<f32>(0.0)));
    let y = luma(g);
    let tone = vec3<f32>(y * 1.07, y * 0.9, y * 0.7) + vec3<f32>(0.05, 0.03, 0.0);
    g = mix(vec3<f32>(y), tone, p.sepia);
    g = g * (1.0 + (rnd(vec2<f32>(f, 3.0)) - 0.5) * p.flicker * 2.0);
    // Scratches: a few thin vertical lines that hop each frame.
    for (var i = 0; i < 3; i++) {
        let x = rnd(vec2<f32>(f, f32(i) + 10.0));
        let show = step(1.0 - p.dirt * 0.6, rnd(vec2<f32>(f, f32(i) + 20.0)));
        g = g * (1.0 - show * 0.6 * (1.0 - smoothstep(0.0, 0.0015, abs(in.uv.x - x))));
    }
    // Dust: dark specks.
    let speck = rnd(floor(in.uv * vec2<f32>(160.0, 90.0)) + f * 13.0);
    g = g * (1.0 - step(1.0 - 0.004 * p.dirt, speck) * 0.8);
    let v = 1.0 - 0.5 * smoothstep(0.3, 0.9, length(in.uv - 0.5));
    return vec4<f32>(srgb_to_linear(clamp(g * v, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
