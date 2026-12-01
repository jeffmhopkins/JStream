// @name Duotone
//
// Maps the picture's brightness onto a ramp between two colours, a poster and
// album-cover classic.
//
// @param dark color = #1d1147ff "Dark colour"
// @param light color = #ffd166ff "Light colour"
// @param amount float 0..1 = 1 "Amount"
// @param contrast float 0..3 = 1.2 "Contrast"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let y = clamp((dot(g, vec3<f32>(0.2126, 0.7152, 0.0722)) - 0.5) * p.contrast + 0.5, 0.0, 1.0);
    let tone = mix(p.dark.rgb, p.light.rgb, y);
    return premul(vec4<f32>(mix(c.rgb, tone, p.amount), c.a));
}
