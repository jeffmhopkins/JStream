// @name Wood planks
//
// A floor of staggered wooden planks with grain, knots and dark seams. It tiles
// seamlessly: put it on a plane model or a card lying flat and repeat it.
//
// @size 1024x1024
// @param planks float 2..16 = 6 "Planks across"
// @param lengths float 1..4 = 2 "Planks along"
// @param grain float 0..1 = 0.6 "Grain"
// @param light color = #b07a4aff "Light wood"
// @param dark color = #6e4426ff "Dark wood"

fn wrap(q: vec2<f32>, period: vec2<f32>) -> vec2<f32> {
    return q - floor(q / period) * period;
}

// Value noise that repeats every `period` cells along each axis.
fn tiled_noise(q: vec2<f32>, period: vec2<f32>) -> f32 {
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
    let across = max(round(p.planks), 1.0);
    let along = max(round(p.lengths), 1.0);
    // Planks run down the picture; each column is shifted half a plank from the last.
    let column = floor(in.uv.x * across);
    let shift = fract(column * 0.5);
    let v = fract(in.uv.y + shift / along);
    let row = floor(v * along);
    let plank = vec2<f32>(column, row);
    let local = vec2<f32>(fract(in.uv.x * across), fract(v * along));
    let id = hash12(wrap(plank, vec2<f32>(across, along)));
    // Grain: long streaks along the plank, bent by a slow noise, repeating with it.
    let g = vec2<f32>(local.x * 4.0 + id * 37.0, v * along * 1.0);
    let bend = tiled_noise(vec2<f32>(in.uv.x * across * 2.0, v * 6.0), vec2<f32>(across * 2.0, 6.0));
    let streak = sin((g.x + bend * 3.0) * 6.2831853) * 0.5 + 0.5;
    let fine = tiled_noise(vec2<f32>(in.uv.x * across * 24.0, v * 3.0), vec2<f32>(across * 24.0, 3.0));
    var c = mix(p.dark.rgb, p.light.rgb, mix(0.55, streak * 0.6 + fine * 0.4, p.grain));
    c = c * (0.85 + 0.3 * id);
    // A knot now and then.
    let knot_at = vec2<f32>(0.3 + 0.4 * hash12(plank + 3.1), 0.2 + 0.6 * hash12(plank + 7.7));
    let k = length((local - knot_at) * vec2<f32>(1.0, along * 3.0 / across));
    let knot = step(0.75, hash12(plank + 1.3)) * (1.0 - smoothstep(0.03, 0.09, k));
    c = mix(c, p.dark.rgb * 0.6, knot * p.grain);
    // Dark seams between planks, one pixel wide or so.
    let px = vec2<f32>(across, along) / sys.size;
    let seam = min(
        smoothstep(0.0, px.x * 1.5, min(local.x, 1.0 - local.x) / 1.0),
        smoothstep(0.0, px.y * 1.5, min(local.y, 1.0 - local.y)),
    );
    c = mix(p.dark.rgb * 0.35, c, seam);
    return vec4<f32>(c, 1.0);
}
