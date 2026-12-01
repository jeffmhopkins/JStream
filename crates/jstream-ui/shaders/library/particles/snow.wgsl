// @name Snowfall
//
// Layers of snowflakes falling and swaying, near ones big and soft, far ones small.
// Transparent between flakes, so it falls over whatever is below it.
//
// @param speed float 0..3 = 1 "Speed"
// @param density float 0.2..3 = 1 "Density"
// @param wind float -1..1 = 0.2 "Wind"
// @param size float 0.3..3 = 1 "Flake size"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var a = 0.0;
    for (var l = 0; l < 5; l++) {
        let fl = f32(l);
        let depth = 1.0 + fl * 0.6;
        let scale = 8.0 * depth * p.density;
        var uv = in.uv * vec2<f32>(aspect, 1.0);
        uv.y = uv.y - sys.time * p.speed * 0.15 / depth * 2.0;
        uv.x = uv.x - sys.time * p.wind * 0.1 / depth + sin(uv.y * 3.0 + fl) * 0.05;
        let g = uv * scale + fl * 7.13;
        let id = floor(g);
        let f = fract(g) - 0.5;
        let h = hash22(id);
        let pos = (h - 0.5) * 0.6;
        let r = 0.08 * p.size / sqrt(depth) * (0.5 + h.x);
        let flake = smoothstep(r, r * 0.3, length(f - pos)) * step(0.3, h.y);
        a = max(a, flake * (1.0 - fl * 0.12));
    }
    return vec4<f32>(vec3<f32>(a), a);
}
