// @name Starfield
//
// Flying through stars: layers of points streaming out from the centre, from a gentle
// drift to full warp streaks.
//
// @param speed float 0..10 = 1 "Speed"
// @param density float 0.2..3 = 1 "Density"
// @param streak float 0..1 = 0.2 "Streaks"
// @param tint color = #cfe3ffff "Star colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    var c = vec3<f32>(0.0);
    let layers = 6;
    for (var l = 0; l < layers; l++) {
        // Each layer moves toward the viewer and wraps, so stars keep coming.
        let depth = fract(f32(l) / f32(layers) + sys.time * p.speed * 0.05);
        let scale = mix(20.0, 0.5, depth) * p.density;
        let fade = smoothstep(0.0, 0.3, depth) * smoothstep(1.0, 0.85, depth);
        let g = uv * scale + f32(l) * 17.3;
        let id = floor(g);
        let f = fract(g) - 0.5;
        let h = hash22(id);
        let star = (h - 0.5) * 0.7;
        var d = f - star;
        // Streaks stretch each star along its line from the centre.
        let dir = normalize(uv + 1e-4);
        let along = dot(d, dir);
        let across = d - dir * along;
        d = across + dir * along / (1.0 + p.streak * p.speed * 4.0 * depth);
        let size = 0.02 + 0.03 * h.x;
        let b = smoothstep(size, 0.0, length(d)) * fade * step(0.4, h.y);
        c = c + p.tint.rgb * b * (0.5 + h.x);
    }
    return vec4<f32>(c, 1.0);
}
