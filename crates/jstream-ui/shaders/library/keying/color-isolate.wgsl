// @name Colour isolate
//
// Keeps one colour and turns the rest of the picture grey: the red coat in a black
// and white film.
//
// @param keep color = #d62828ff "Colour to keep"
// @param range float 0..1 = 0.15 "Range"
// @param softness float 0..0.5 = 0.08 "Softness"

fn hue(c: vec3<f32>) -> f32 {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    let d = mx - mn;
    if (d < 1e-5) { return 0.0; }
    var h = 0.0;
    if (mx == c.r) {
        h = (c.g - c.b) / d;
    } else if (mx == c.g) {
        h = 2.0 + (c.b - c.r) / d;
    } else {
        h = 4.0 + (c.r - c.g) / d;
    }
    return fract(h / 6.0);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let dh = abs(hue(g) - hue(linear_to_srgb(p.keep.rgb)));
    let dist = min(dh, 1.0 - dh);
    let sat = max(max(g.r, g.g), g.b) - min(min(g.r, g.g), g.b);
    let keep = (1.0 - smoothstep(p.range, p.range + p.softness, dist)) * smoothstep(0.05, 0.2, sat);
    let grey = vec3<f32>(luma(c.rgb));
    return premul(vec4<f32>(mix(grey, c.rgb, keep), c.a));
}
