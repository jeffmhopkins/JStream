// @name Glow
//
// A soft bloom around the bright parts of the picture, added on top.
//
// @param threshold float 0..2 = 0.7 "Threshold"
// @param strength float 0..4 = 1 "Strength"
// @param radius float 1..64 = 16 "Radius (px)"
// @param tint color = #ffffffff "Tint"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.0 / frame.in_size;
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    let golden = 2.39996323;
    for (var i = 1; i <= 48; i++) {
        let f = f32(i) / 48.0;
        let a = f32(i) * golden;
        let s = src(in.uv + vec2<f32>(cos(a), sin(a)) * sqrt(f) * p.radius * px);
        let bright = max(s.rgb - vec3<f32>(p.threshold), vec3<f32>(0.0));
        let w = exp(-3.0 * f);
        sum = sum + bright * w;
        weight = weight + w;
    }
    let c = src(in.uv);
    let glow = sum / weight * p.strength * p.tint.rgb;
    return vec4<f32>(c.rgb + glow, max(c.a, min(luma(glow), 1.0)));
}
