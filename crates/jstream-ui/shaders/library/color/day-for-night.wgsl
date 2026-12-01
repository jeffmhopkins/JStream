// @name Day for night
//
// The old cinema trick of shooting night in daylight: darker, cooler, with less
// colour and the highlights kept.
//
// @param amount float 0..1 = 1 "Amount"
// @param night color = #3a5a9aff "Night colour"
// @param exposure float -4..0 = -1.5 "Exposure (stops)"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let y = luma(c.rgb);
    var rgb = mix(vec3<f32>(y), c.rgb, 0.35) * p.night.rgb * 1.6;
    rgb = rgb * exp2(p.exposure);
    // Bright lights stay bright: streetlamps, windows.
    rgb = mix(rgb, c.rgb, smoothstep(0.6, 1.0, y));
    return premul(vec4<f32>(mix(c.rgb, rgb, p.amount), c.a));
}
