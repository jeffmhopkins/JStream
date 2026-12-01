// @name Posterize
//
// Cuts each channel to a few levels, for flat screen-printed colour.
//
// @param levels int 2..16 = 5 "Levels"
// @param amount float 0..1 = 1 "Amount"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let n = f32(p.levels - 1);
    let q = floor(g * n + 0.5) / n;
    let out = mix(g, q, p.amount);
    return premul(vec4<f32>(srgb_to_linear(out), c.a));
}
