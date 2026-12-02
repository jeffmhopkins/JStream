// @name Truchet tiles
//
// A maze of quarter-circle arcs on randomly turned tiles, flowing as the tiles flip.
//
// @param tiles float 4..40 = 12 "Tiles across"
// @param thickness float 0.02..0.3 = 0.1 "Line width"
// @param flip float 0..2 = 0.25 "Flips a second"
// @param line color = #f2e9e4ff "Line"
// @param background color = #22223bff "Background"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let g = in.uv * vec2<f32>(aspect, 1.0) * p.tiles / aspect;
    let id = floor(g);
    var f = fract(g) - 0.5;
    let epoch = floor(sys.time * p.flip + hash12(id) * 4.0);
    if (hash12(id + epoch * 1.37) > 0.5) {
        f.x = -f.x;
    }
    // Two arcs centred on opposite corners.
    let s = select(-1.0, 1.0, f.x > -f.y);
    let d = abs(length(f - s * 0.5) - 0.5);
    let px = p.tiles / sys.size.y;
    let m = 1.0 - smoothstep(p.thickness - px, p.thickness + px, d);
    return vec4<f32>(mix(p.background.rgb, p.line.rgb, m), 1.0);
}
