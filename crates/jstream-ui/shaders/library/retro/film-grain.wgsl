// @name Film grain
//
// Moving grain, stronger in the midtones as on film, with a little flicker.
//
// @param amount float 0..0.5 = 0.12 "Amount"
// @param size float 1..4 = 1.5 "Grain size (px)"
// @param flicker float 0..0.2 = 0.03 "Flicker"
// @param colour bool = false "Colour grain"

fn rnd3(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q = q + dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    var g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let cell = floor(in.pos.xy / p.size);
    let f = floor(frame.time * 24.0);
    var n = vec3<f32>(rnd3(vec3<f32>(cell, f)));
    if (p.colour == 1u) {
        n = vec3<f32>(n.x, rnd3(vec3<f32>(cell, f + 17.0)), rnd3(vec3<f32>(cell, f + 31.0)));
    }
    let y = luma(g);
    let mid = 1.0 - abs(y * 2.0 - 1.0);
    g = g + (n - 0.5) * p.amount * (0.4 + mid);
    g = g * (1.0 + (rnd3(vec3<f32>(f, 1.0, 2.0)) - 0.5) * p.flicker);
    return premul(vec4<f32>(srgb_to_linear(clamp(g, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
