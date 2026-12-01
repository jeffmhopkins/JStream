// @name Sci-fi floor panels
//
// Metal floor panels with seams, bolts and glowing light strips that pulse slowly. It
// tiles seamlessly: put it on a plane model or a flat card for a sci-fi set.
//
// @size 1024x1024
// @param panels float 1..8 = 2 "Panels across"
// @param glow float 0..4 = 1.5 "Strip glow"
// @param pulse float 0..2 = 0.3 "Pulse speed"
// @param metal color = #3a4048ff "Metal"
// @param light color = #3fd0ffff "Strip light"

fn wrap(q: vec2<f32>, period: f32) -> vec2<f32> {
    return q - floor(q / period) * period;
}

fn tiled_noise(q: vec2<f32>, period: f32) -> f32 {
    let i = floor(q);
    let f = fract(q);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash12(wrap(i, period));
    let b = hash12(wrap(i + vec2<f32>(1.0, 0.0), period));
    let c = hash12(wrap(i + vec2<f32>(0.0, 1.0), period));
    let d = hash12(wrap(i + vec2<f32>(1.0, 1.0), period));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let n = max(round(p.panels), 1.0);
    let q = in.uv * n;
    let cell = floor(q);
    let f = fract(q);
    let px = n / sys.size.x;
    let edge = min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y));
    // Brushed metal: fine streaks one way, a panel's own shade.
    let brushed = tiled_noise(vec2<f32>(in.uv.x * n * 2.0, in.uv.y * n * 160.0), n * 2.0);
    let shade = 0.9 + 0.2 * hash12(wrap(cell, n));
    var c = p.metal.rgb * shade * (0.9 + 0.2 * brushed);
    // A raised inner plate with a bevelled rim.
    let inner = smoothstep(0.08, 0.08 + px, edge);
    let rim = smoothstep(0.08 + px, 0.11, edge);
    c = c * mix(0.7, mix(1.25, 1.0, rim), inner);
    // Seams between panels.
    c = c * smoothstep(0.0, px * 1.5, edge);
    // Bolts in each corner.
    let corner = min(f, 1.0 - f);
    let bolt = 1.0 - smoothstep(0.012, 0.012 + px, length(corner - vec2<f32>(0.045)));
    c = mix(c, p.metal.rgb * 1.6, bolt);
    // A light strip across the middle of every other panel, pulsing along it.
    let strip = select(0.0, 1.0, (i32(cell.x) + i32(cell.y)) % 2 == 0);
    let band = 1.0 - smoothstep(0.012, 0.012 + px, abs(f.y - 0.5));
    let wave = 0.65 + 0.35 * sin((f.x + cell.x) / n * 6.2831853 - sys.time * p.pulse * 6.2831853);
    c = c + p.light.rgb * band * strip * p.glow * wave;
    return vec4<f32>(c, 1.0);
}
