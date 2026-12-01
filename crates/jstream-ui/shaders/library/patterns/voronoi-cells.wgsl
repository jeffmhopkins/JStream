// @name Voronoi cells
//
// Wandering cells like stained glass or living tissue, each a colour of its own with
// glowing borders.
//
// @param cells float 2..30 = 8 "Cells across"
// @param speed float 0..2 = 0.5 "Speed"
// @param border float 0..0.2 = 0.05 "Border"
// @param glow color = #ffffffff "Border colour"
// @param saturation float 0..1 = 0.6 "Saturation"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let g = in.uv * vec2<f32>(aspect, 1.0) * p.cells / aspect;
    let id = floor(g);
    let f = fract(g);
    var best = 8.0;
    var second = 8.0;
    var best_id = vec2<f32>(0.0);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let o = vec2<f32>(f32(i), f32(j));
            let h = hash22(id + o);
            let point = o + 0.5 + 0.4 * sin(sys.time * p.speed + 6.2831853 * h);
            let d = length(point - f);
            if (d < best) {
                second = best;
                best = d;
                best_id = id + o;
            } else if (d < second) {
                second = d;
            }
        }
    }
    let hue = hash12(best_id);
    let tone = 0.5 + 0.5 * cos(6.2831853 * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    let base = mix(vec3<f32>(0.5), tone, p.saturation) * (0.6 + 0.4 * (1.0 - best));
    let edge = 1.0 - smoothstep(0.0, p.border + 0.002, second - best);
    let c = mix(srgb_to_linear(base), p.glow.rgb, edge);
    return vec4<f32>(c, 1.0);
}
