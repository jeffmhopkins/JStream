// @name Stone pavers
//
// Rounded paving stones of uneven size in a bed of sand or mortar, each a slightly
// different grey. It tiles seamlessly: put it on a plane model or a flat card.
//
// @size 1024x1024
// @param stones float 2..16 = 6 "Stones across"
// @param gap float 0..0.3 = 0.08 "Gap"
// @param wander float 0..1 = 0.5 "Stone variation"
// @param stone color = #8f8a82ff "Stone"
// @param bed color = #4f4a42ff "Bed"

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
    let n = max(round(p.stones), 1.0);
    let q = in.uv * n;
    let cell = floor(q);
    // Voronoi with the cells wrapped, so stones carry across the edges: the nearest and
    // second-nearest jittered points give the gap between two stones.
    var near = 9.0;
    var second = 9.0;
    var id = vec2<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let o = cell + vec2<f32>(f32(x), f32(y));
            let at = o + 0.15 + 0.7 * hash22(wrap(o, n));
            let d = length(q - at);
            if d < near {
                second = near;
                near = d;
                id = wrap(o, n);
            } else if d < second {
                second = d;
            }
        }
    }
    let edge = (second - near) * 0.5;
    let px = n / sys.size.x;
    let on_stone = smoothstep(p.gap * 0.5, p.gap * 0.5 + px * 2.0, edge);
    // Rounded tops: darker toward a stone's edge, with weathering across it.
    let dome = smoothstep(0.0, 0.25, edge - p.gap * 0.5);
    let shade = 1.0 + (hash12(id) - 0.5) * 0.35 * p.wander;
    let weather = tiled_noise(in.uv * n * 5.0, n * 5.0) * 0.25 + tiled_noise(in.uv * n * 17.0, n * 17.0) * 0.1;
    let stone = p.stone.rgb * shade * (0.75 + 0.25 * dome) * (0.9 + weather);
    let grit = 0.85 + 0.3 * tiled_noise(in.uv * n * 40.0, n * 40.0);
    let c = mix(p.bed.rgb * grit, stone, on_stone);
    return vec4<f32>(c, 1.0);
}
