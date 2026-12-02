// @name Floor tiles
//
// Square floor tiles with grout lines and a little colour wander from tile to tile. It
// tiles seamlessly: put it on a plane model or a card lying flat and repeat it.
//
// @size 1024x1024
// @param tiles float 1..16 = 4 "Tiles across"
// @param grout float 0..0.2 = 0.04 "Grout width"
// @param wander float 0..1 = 0.35 "Tile variation"
// @param tile color = #d9d4c8ff "Tile"
// @param grout_color color = #6b655cff "Grout"

// `q` wrapped into `0..period`, so a pattern repeats across the picture's edges.
fn wrap(q: vec2<f32>, period: f32) -> vec2<f32> {
    return q - floor(q / period) * period;
}

// Value noise that repeats every `period` cells.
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
    let n = max(round(p.tiles), 1.0);
    let q = in.uv * n;
    let cell = floor(q);
    let f = fract(q);
    // Grout: the distance to the tile's nearest edge, softened over a pixel.
    let edge = min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y));
    let px = n / sys.size.x;
    let in_tile = smoothstep(p.grout * 0.5, p.grout * 0.5 + px, edge);
    // Each tile a shade lighter or darker, with a faint mottle across it.
    let shade = (hash12(wrap(cell, n)) - 0.5) * 0.25 * p.wander;
    let mottle = (tiled_noise(in.uv * n * 6.0, n * 6.0) - 0.5) * 0.12 * p.wander;
    let tile = p.tile.rgb * (1.0 + shade + mottle);
    // A slight bevel darkens each tile toward its edge.
    let bevel = 1.0 - 0.12 * (1.0 - smoothstep(0.0, 0.08, edge - p.grout * 0.5));
    let c = mix(p.grout_color.rgb, tile * bevel, in_tile);
    return vec4<f32>(c, 1.0);
}
