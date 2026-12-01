// @name Fractal folds
//
// Space folded on itself again and again: glowing, ever-changing geometric lace.
//
// @param speed float 0..2 = 0.3 "Speed"
// @param folds int 3..12 = 7 "Folds"
// @param hue float 0..1 = 0.6 "Hue"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * 2.0;
    let t = sys.time * p.speed;
    var c = vec3<f32>(0.0);
    let start = uv;
    for (var i = 0; i < p.folds; i++) {
        uv = abs(uv) / dot(uv, uv) - vec2<f32>(0.9 + 0.1 * sin(t), 0.6 + 0.1 * cos(t * 1.3));
        let d = length(uv);
        let tone = 0.5 + 0.5 * cos(6.2831853 * (p.hue + f32(i) * 0.07 + d * 0.1 + vec3<f32>(0.0, 0.33, 0.67)));
        c = c + tone * exp(-d * 2.0) * 0.4;
    }
    c = c * smoothstep(2.5, 0.5, length(start));
    return vec4<f32>(srgb_to_linear(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
