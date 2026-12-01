// @name Black and white
//
// A channel mixer to grey, as with coloured filters on black-and-white film, with
// contrast and an optional tone.
//
// @param red float -1..2 = 0.35 "Red"
// @param green float -1..2 = 0.5 "Green"
// @param blue float -1..2 = 0.15 "Blue"
// @param contrast float 0..2 = 1.1 "Contrast"
// @param toning color = #ffffffff "Tone"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    var y = dot(g, vec3<f32>(p.red, p.green, p.blue));
    y = clamp((y - 0.5) * p.contrast + 0.5, 0.0, 1.0);
    let rgb = srgb_to_linear(vec3<f32>(y)) * p.toning.rgb;
    return premul(vec4<f32>(rgb, c.a));
}
