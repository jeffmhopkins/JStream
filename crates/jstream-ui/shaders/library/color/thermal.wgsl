// @name Thermal camera
//
// False colour by brightness, as a thermal camera shows heat: black through blue,
// magenta and orange to white.
//
// @param amount float 0..1 = 1 "Amount"
// @param offset float -0.5..0.5 = 0 "Offset"

fn ramp(t: f32) -> vec3<f32> {
    let c0 = vec3<f32>(0.0, 0.0, 0.0);
    let c1 = vec3<f32>(0.1, 0.0, 0.6);
    let c2 = vec3<f32>(0.8, 0.0, 0.6);
    let c3 = vec3<f32>(1.0, 0.5, 0.0);
    let c4 = vec3<f32>(1.0, 1.0, 0.6);
    let x = clamp(t, 0.0, 1.0) * 4.0;
    if (x < 1.0) { return mix(c0, c1, x); }
    if (x < 2.0) { return mix(c1, c2, x - 1.0); }
    if (x < 3.0) { return mix(c2, c3, x - 2.0); }
    return mix(c3, c4, x - 3.0);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let y = dot(g, vec3<f32>(0.2126, 0.7152, 0.0722)) + p.offset;
    let out = mix(g, ramp(y), p.amount);
    return premul(vec4<f32>(srgb_to_linear(out), c.a));
}
