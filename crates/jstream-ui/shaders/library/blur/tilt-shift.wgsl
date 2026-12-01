// @name Tilt shift
//
// Sharp in a band, blurred above and below, with a little extra colour: the
// miniature-model look.
//
// @param focus float 0..1 = 0.55 "Focus line"
// @param width float 0..0.5 = 0.12 "Sharp band"
// @param radius float 0..32 = 10 "Blur (px)"
// @param saturation float 0..2 = 1.3 "Saturation"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = max(abs(in.uv.y - p.focus) - p.width, 0.0);
    let r = clamp(d * 4.0, 0.0, 1.0) * p.radius;
    let px = 1.0 / frame.in_size;
    var sum = src(in.uv);
    var weight = 1.0;
    let golden = 2.39996323;
    for (var i = 1; i <= 32; i++) {
        let f = f32(i) / 32.0;
        let a = f32(i) * golden;
        let w = exp(-2.0 * f);
        sum = sum + src(in.uv + vec2<f32>(cos(a), sin(a)) * sqrt(f) * r * px) * w;
        weight = weight + w;
    }
    let c = unpremul(sum / weight);
    let y = luma(c.rgb);
    return premul(vec4<f32>(max(mix(vec3<f32>(y), c.rgb, p.saturation), vec3<f32>(0.0)), c.a));
}
