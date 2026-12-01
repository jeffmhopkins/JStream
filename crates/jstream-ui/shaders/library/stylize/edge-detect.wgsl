// @name Edge detect
//
// Outlines from a Sobel filter: bright lines on black, or ink lines over the
// picture.
//
// @param strength float 0..8 = 2 "Strength"
// @param mode enum neon|ink|overlay = neon "Style"
// @param color color = #00e5ffff "Line colour"

fn y_at(uv: vec2<f32>) -> f32 {
    return luma(src(uv).rgb);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.0 / frame.in_size;
    let tl = y_at(in.uv + vec2<f32>(-px.x, -px.y));
    let t = y_at(in.uv + vec2<f32>(0.0, -px.y));
    let tr = y_at(in.uv + vec2<f32>(px.x, -px.y));
    let l = y_at(in.uv + vec2<f32>(-px.x, 0.0));
    let r = y_at(in.uv + vec2<f32>(px.x, 0.0));
    let bl = y_at(in.uv + vec2<f32>(-px.x, px.y));
    let b = y_at(in.uv + vec2<f32>(0.0, px.y));
    let br = y_at(in.uv + vec2<f32>(px.x, px.y));
    let gx = (tr + 2.0 * r + br) - (tl + 2.0 * l + bl);
    let gy = (bl + 2.0 * b + br) - (tl + 2.0 * t + tr);
    let e = clamp(sqrt(gx * gx + gy * gy) * p.strength, 0.0, 1.0);
    let c = src(in.uv);
    if (p.mode == 0u) {
        return vec4<f32>(p.color.rgb * e, 1.0);
    }
    if (p.mode == 1u) {
        return vec4<f32>(vec3<f32>(1.0 - e), 1.0);
    }
    return vec4<f32>(mix(c.rgb, p.color.rgb * c.a, e), c.a);
}
