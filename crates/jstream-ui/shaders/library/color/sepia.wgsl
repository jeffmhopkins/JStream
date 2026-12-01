// @name Sepia
//
// An old photograph's warm brown tone, mixed over the picture.
//
// @param amount float 0..1 = 1 "Amount"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let s = vec3<f32>(
        dot(g, vec3<f32>(0.393, 0.769, 0.189)),
        dot(g, vec3<f32>(0.349, 0.686, 0.168)),
        dot(g, vec3<f32>(0.272, 0.534, 0.131)),
    );
    let out = mix(g, min(s, vec3<f32>(1.0)), p.amount);
    return premul(vec4<f32>(srgb_to_linear(out), c.a));
}
