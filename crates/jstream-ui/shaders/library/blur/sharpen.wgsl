// @name Sharpen
//
// An unsharp mask: the picture minus a blur of itself, added back, with a threshold
// so flat areas and noise stay calm.
//
// @param amount float 0..3 = 0.8 "Amount"
// @param radius float 0.5..4 = 1.2 "Radius (px)"
// @param threshold float 0..0.2 = 0.01 "Threshold"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = p.radius / frame.in_size;
    let c = src(in.uv);
    var blur = c * 4.0;
    blur = blur + (src(in.uv + vec2<f32>(px.x, 0.0)) + src(in.uv - vec2<f32>(px.x, 0.0))
        + src(in.uv + vec2<f32>(0.0, px.y)) + src(in.uv - vec2<f32>(0.0, px.y))) * 2.0;
    blur = blur + src(in.uv + px) + src(in.uv - px)
        + src(in.uv + vec2<f32>(px.x, -px.y)) + src(in.uv + vec2<f32>(-px.x, px.y));
    blur = blur / 16.0;
    let detail = c.rgb - blur.rgb;
    let gate = smoothstep(p.threshold, p.threshold * 2.0 + 0.001, abs(luma(detail)));
    let rgb = max(c.rgb + detail * p.amount * gate, vec3<f32>(0.0));
    return vec4<f32>(min(rgb, vec3<f32>(c.a * 4.0)), c.a);
}
