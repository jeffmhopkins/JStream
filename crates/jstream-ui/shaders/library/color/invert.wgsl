// @name Invert
//
// A negative of the picture, optionally of its brightness only, keeping the hues.
//
// @param amount float 0..1 = 1 "Amount"
// @param mode enum colour|brightness = colour "Invert"

fn rgb_to_hsl_l(c: vec3<f32>) -> f32 {
    return 0.5 * (max(max(c.r, c.g), c.b) + min(min(c.r, c.g), c.b));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    var out = vec3<f32>(1.0) - g;
    if (p.mode == 1u) {
        // Flip the lightness, keep the colour: shift by the change in lightness.
        let l = rgb_to_hsl_l(g);
        out = clamp(g + (1.0 - 2.0 * l), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return premul(vec4<f32>(srgb_to_linear(mix(g, out, p.amount)), c.a));
}
