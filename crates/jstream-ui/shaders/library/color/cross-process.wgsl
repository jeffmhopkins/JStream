// @name Cross process
//
// Slide film developed as negative: green-yellow highlights, blue shadows, punchy
// contrast.
//
// @param amount float 0..1 = 0.8 "Amount"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let r = smoothstep(0.05, 0.95, g.r);
    let gr = pow(g.g, 0.85);
    let b = g.b * 0.75 + 0.12;
    let out = mix(g, vec3<f32>(r, gr, b), p.amount);
    return premul(vec4<f32>(srgb_to_linear(clamp(out, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
