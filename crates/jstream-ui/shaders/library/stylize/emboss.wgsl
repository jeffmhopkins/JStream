// @name Emboss
//
// Raises the picture's edges as if pressed into metal or paper, lit from one side.
//
// @param strength float 0..8 = 2 "Strength"
// @param angle float 0..360 = 135 "Light angle"
// @param color float 0..1 = 0 "Keep colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let a = radians(p.angle);
    let d = vec2<f32>(cos(a), sin(a)) / frame.in_size;
    let c = src(in.uv);
    let e = luma(src(in.uv - d).rgb) - luma(src(in.uv + d).rgb);
    let grey = vec3<f32>(0.5 + e * p.strength);
    let tinted = grey * mix(vec3<f32>(1.0), unpremul(c).rgb * 2.0, p.color);
    return vec4<f32>(srgb_to_linear(clamp(tinted, vec3<f32>(0.0), vec3<f32>(1.0))) * c.a, c.a);
}
