// @name Gradient
//
// A plain two-colour gradient at any angle, optionally drifting: the simplest
// backdrop.
//
// @param color_a color = #1e3c72ff "Colour 1"
// @param color_b color = #e96443ff "Colour 2"
// @param angle float 0..360 = 90 "Angle"
// @param drift float 0..60 = 0 "Turn (degrees a second)"
// @param radial bool = false "Radial"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let a = radians(p.angle + sys.time * p.drift);
    let d = in.uv - 0.5;
    var t = dot(d, vec2<f32>(cos(a), sin(a))) + 0.5;
    if (p.radial == 1u) {
        t = length(d * vec2<f32>(sys.size.x / sys.size.y, 1.0)) * 1.4;
    }
    let c = mix(p.color_a, p.color_b, clamp(t, 0.0, 1.0));
    return vec4<f32>(c.rgb * c.a, c.a);
}
