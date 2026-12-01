// @name Color grade
//
// Lift, gamma and gain on the shadows, midtones and highlights, then exposure,
// temperature, tint and saturation, the controls a colourist reaches for first.
//
// @param exposure float -3..3 = 0 "Exposure (stops)"
// @param temperature float -1..1 = 0 "Temperature"
// @param tint float -1..1 = 0 "Tint"
// @param saturation float 0..2 = 1 "Saturation"
// @param contrast float 0..2 = 1 "Contrast"
// @param lift color = #000000ff "Lift (shadows)"
// @param gamma color = #808080ff "Gamma (midtones)"
// @param gain color = #ffffffff "Gain (highlights)"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    var rgb = c.rgb * exp2(p.exposure);
    // Warm pushes red up and blue down; tint trades green against magenta.
    rgb = rgb * vec3<f32>(1.0 + 0.3 * p.temperature, 1.0 - 0.3 * p.tint, 1.0 - 0.3 * p.temperature);
    // Grade in sRGB-like code values, where the wheels feel even.
    var g = linear_to_srgb(max(rgb, vec3<f32>(0.0)));
    g = (g - 0.5) * p.contrast + 0.5;
    let lift = linear_to_srgb(p.lift.rgb);
    let gain = linear_to_srgb(p.gain.rgb);
    let gamma = linear_to_srgb(p.gamma.rgb) * 2.0;
    g = g * gain + lift * (1.0 - g);
    g = pow(max(g, vec3<f32>(0.0)), 1.0 / max(gamma, vec3<f32>(0.05)));
    rgb = srgb_to_linear(max(g, vec3<f32>(0.0)));
    let y = luma(rgb);
    rgb = mix(vec3<f32>(y), rgb, p.saturation);
    return premul(vec4<f32>(max(rgb, vec3<f32>(0.0)), c.a));
}
