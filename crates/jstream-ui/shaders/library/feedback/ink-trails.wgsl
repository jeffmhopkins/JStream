// @name Ink trails
//
// Glowing pens wander the frame, their trails swirling and fading like ink in water.
//
// @feedback
// @param pens int 1..12 = 5 "Pens"
// @param fade float 0.8..0.999 = 0.97 "Trail length"
// @param swirl float 0..0.01 = 0.002 "Swirl"
// @param size float 0.002..0.05 = 0.012 "Pen size"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    // The last frame, pulled along a slowly turning flow field.
    let n = noise(in.uv * 3.0 + sys.time * 0.1) * 6.2831853;
    let flow = vec2<f32>(cos(n), sin(n)) * p.swirl;
    var c = previous(in.uv - flow).rgb * p.fade;
    let uv = in.uv * vec2<f32>(aspect, 1.0);
    for (var i = 0; i < p.pens; i++) {
        let fi = f32(i);
        let t = sys.time * (0.3 + 0.1 * fi);
        let pos = vec2<f32>(
            (0.5 + 0.4 * sin(t * 1.3 + fi * 2.1) * cos(t * 0.4 + fi)) * aspect,
            0.5 + 0.4 * cos(t * 0.9 + fi * 1.7),
        );
        let tone = 0.5 + 0.5 * cos(6.2831853 * (fi / f32(p.pens) + vec3<f32>(0.0, 0.33, 0.67)));
        c = c + srgb_to_linear(tone) * smoothstep(p.size, 0.0, length(uv - pos));
    }
    return vec4<f32>(min(c, vec3<f32>(4.0)), 1.0);
}
