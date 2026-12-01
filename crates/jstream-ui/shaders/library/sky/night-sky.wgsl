// @name Night sky
//
// A clear night: thousands of twinkling stars of different colours, a faint milky band
// across the sky and the odd shooting star.
//
// @param stars float 0.2..3 = 1 "Stars"
// @param milky float 0..1 = 0.5 "Milky Way"
// @param drift float 0..0.05 = 0.005 "Turn"
// @param sky color = #050816ff "Sky"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var uv = in.uv * vec2<f32>(aspect, 1.0);
    uv.x = uv.x + sys.time * p.drift;
    var c = p.sky.rgb * (1.0 + (1.0 - in.uv.y) * 0.8);
    // The band: noise along a tilted line.
    let band_d = abs((uv.y - 0.5) + (uv.x - aspect * 0.5) * 0.35);
    let band = exp(-band_d * band_d * 18.0) * fbm(uv * 4.0, 6) * p.milky;
    c = c + vec3<f32>(0.35, 0.3, 0.45) * band * 0.4;
    for (var l = 0; l < 3; l++) {
        let scale = 120.0 * (1.0 + f32(l)) * sqrt(p.stars);
        let g = uv * scale / aspect * vec2<f32>(aspect, 1.0);
        let id = floor(g);
        let f = fract(g) - 0.5;
        let h = hash22(id + f32(l) * 31.0);
        let on = step(0.92 - band * 0.1, h.x);
        let tw = 0.6 + 0.4 * sin(sys.time * (2.0 + h.y * 5.0) + h.x * 40.0);
        let tone = mix(vec3<f32>(0.7, 0.8, 1.0), vec3<f32>(1.0, 0.85, 0.7), h.y);
        let s = smoothstep(0.12, 0.0, length(f - (h - 0.5) * 0.6)) * on * tw / (1.0 + f32(l));
        c = c + tone * s;
    }
    // A shooting star every few seconds.
    let k = floor(sys.time / 5.0);
    let ph = fract(sys.time / 5.0) * 4.0;
    let h = hash22(vec2<f32>(k, 2.0));
    let start = vec2<f32>(h.x * aspect, 0.1 + h.y * 0.3);
    let dir = normalize(vec2<f32>(-0.8, 0.35));
    let head = start + dir * ph * 0.5;
    let rel = in.uv * vec2<f32>(aspect, 1.0) - head;
    let along = dot(rel, -dir);
    let across = length(rel + dir * along);
    let trail = smoothstep(0.003, 0.0, across) * smoothstep(0.25, 0.0, along) * step(0.0, along) * step(ph, 1.0);
    c = c + vec3<f32>(trail);
    return vec4<f32>(c, 1.0);
}
