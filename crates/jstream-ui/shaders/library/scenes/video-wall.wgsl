// @name Video wall
//
// A scene repeated across a wall of screens with bezels between them, each screen
// flickering on in turn.
//
// @param scene scene "Scene"
// @param columns int 1..8 = 3 "Columns"
// @param rows int 1..8 = 3 "Rows"
// @param bezel float 0..0.1 = 0.02 "Bezel"
// @param stagger float 0..1 = 0.3 "Stagger"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let grid = vec2<f32>(f32(p.columns), f32(p.rows));
    let g = in.uv * grid;
    let cell = floor(g);
    let f = fract(g);
    let b = vec2<f32>(p.bezel) * grid.yx / max(grid.x, grid.y);
    let inside = step(b, f) * step(f, 1.0 - b);
    let uv = (f - b) / (1.0 - 2.0 * b);
    // Each screen lags its neighbour a little in brightness, like a wall warming up.
    let h = hash12(cell);
    let wake = smoothstep(0.0, 0.5, sys.time - h * p.stagger * 2.0);
    let c = scene(uv) * wake * inside.x * inside.y;
    let frame_ = vec3<f32>(0.02) * (1.0 - inside.x * inside.y);
    return vec4<f32>(c.rgb + frame_, 1.0);
}
