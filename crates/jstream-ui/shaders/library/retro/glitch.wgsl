// @name Digital glitch
//
// Blocks of the picture jump sideways, colour channels split apart and lines tear,
// in short bursts.
//
// @param intensity float 0..1 = 0.5 "Intensity"
// @param rate float 0..20 = 6 "Bursts a second"
// @param blocks float 4..64 = 16 "Block rows"
// @param split float 0..0.05 = 0.01 "Channel split"

fn rnd(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let step_ = floor(frame.time * p.rate);
    // Only some moments glitch, more often with more intensity.
    let on = step(1.0 - p.intensity * 0.8, rnd(vec2<f32>(step_, 3.1)));
    let row = floor(in.uv.y * p.blocks);
    let col = floor(in.uv.x * p.blocks * 0.25);
    let r = rnd(vec2<f32>(row, step_));
    var uv = in.uv;
    if (r > 0.75) {
        uv.x = uv.x + (rnd(vec2<f32>(row, step_ + 1.0)) - 0.5) * 0.2 * on * p.intensity;
    }
    if (rnd(vec2<f32>(col + row * 7.0, step_)) > 0.97) {
        uv = uv + (vec2<f32>(rnd(vec2<f32>(row, col)), rnd(vec2<f32>(col, row))) - 0.5) * 0.1 * on;
    }
    let s = p.split * (0.3 + on * 2.0 * p.intensity);
    let red = src(uv + vec2<f32>(s, 0.0));
    let mid = src(uv);
    let blue = src(uv - vec2<f32>(s, 0.0));
    var c = vec4<f32>(red.r, mid.g, blue.b, max(max(red.a, mid.a), blue.a));
    // A torn bright line now and then.
    let tear = step(0.995, rnd(vec2<f32>(floor(in.uv.y * 300.0), step_))) * on;
    c = vec4<f32>(mix(c.rgb, vec3<f32>(1.0) * c.a, tear * 0.6), c.a);
    return c;
}
