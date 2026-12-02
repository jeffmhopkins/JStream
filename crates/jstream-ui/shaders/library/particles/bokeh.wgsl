// @name Bokeh lights
//
// Big soft out-of-focus circles of light drifting slowly: the blurred city lights
// behind a shallow-focus shot.
//
// @param count int 8..80 = 30 "Lights"
// @param speed float 0..1 = 0.1 "Speed"
// @param size float 0.02..0.2 = 0.08 "Size"
// @param color_a color = #ff9f1cff "Colour 1"
// @param color_b color = #2ec4b6ff "Colour 2"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = in.uv * vec2<f32>(aspect, 1.0);
    var c = vec3<f32>(0.01, 0.01, 0.02);
    for (var i = 0; i < p.count; i++) {
        let h = hash22(vec2<f32>(f32(i), 1.3));
        let h2 = hash22(vec2<f32>(f32(i), 4.9));
        let pos = vec2<f32>(fract(h.x + sys.time * p.speed * (h2.x - 0.5) * 0.2) * aspect, fract(h.y + sys.time * p.speed * 0.05 * h2.y));
        let r = p.size * (0.5 + h2.x);
        let d = length(uv - pos);
        // A disc with a slightly brighter rim, like a real lens's bokeh.
        let disc = smoothstep(r, r * 0.92, d);
        let rim = smoothstep(r * 0.75, r * 0.95, d) * disc;
        let tone = mix(p.color_a.rgb, p.color_b.rgb, h2.y);
        c = c + tone * (disc * 0.15 + rim * 0.1) * (0.5 + h.y);
    }
    return vec4<f32>(c, 1.0);
}
