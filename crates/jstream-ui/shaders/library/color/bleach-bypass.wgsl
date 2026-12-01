// @name Bleach bypass
//
// The film lab look of skipping the bleach: a silver black-and-white layer over the
// colour, so contrast goes up and saturation down.
//
// @param amount float 0..1 = 0.8 "Amount"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let y = dot(g, vec3<f32>(0.2126, 0.7152, 0.0722));
    let l = vec3<f32>(y);
    // Overlay blend of the grey layer on the colour.
    let lo = 2.0 * g * l;
    let hi = 1.0 - 2.0 * (1.0 - g) * (1.0 - l);
    let blend = select(hi, lo, l < vec3<f32>(0.5));
    let out = mix(g, blend, p.amount);
    return premul(vec4<f32>(srgb_to_linear(clamp(out, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
