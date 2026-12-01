// @name Cartoon
//
// Flat bands of colour with dark outlines, like a cel-shaded cartoon.
//
// @param levels int 2..10 = 4 "Colour bands"
// @param edges float 0..8 = 3 "Outline strength"
// @param saturation float 0..2 = 1.3 "Saturation"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.0 / frame.in_size;
    let c = unpremul(src(in.uv));
    var g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let y = luma(g);
    g = mix(vec3<f32>(y), g, p.saturation);
    let n = f32(p.levels);
    let band = floor(y * n + 0.5) / n;
    g = g * (band / max(y, 0.01));
    let gx = luma(src(in.uv + vec2<f32>(px.x, 0.0)).rgb) - luma(src(in.uv - vec2<f32>(px.x, 0.0)).rgb);
    let gy = luma(src(in.uv + vec2<f32>(0.0, px.y)).rgb) - luma(src(in.uv - vec2<f32>(0.0, px.y)).rgb);
    let e = clamp(length(vec2<f32>(gx, gy)) * p.edges, 0.0, 1.0);
    let rgb = srgb_to_linear(clamp(g, vec3<f32>(0.0), vec3<f32>(1.0))) * (1.0 - e);
    return premul(vec4<f32>(rgb, c.a));
}
