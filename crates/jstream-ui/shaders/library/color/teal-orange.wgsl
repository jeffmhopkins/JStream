// @name Teal and orange
//
// The blockbuster look: shadows pushed toward teal, skin tones and highlights toward
// orange, with a gentle S-curve.
//
// @param amount float 0..1 = 0.7 "Amount"
// @param shadows color = #0f6f7aff "Shadow colour"
// @param highlights color = #ff9a4aff "Highlight colour"
// @param contrast float 0..1 = 0.35 "Contrast"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    var g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let y = dot(g, vec3<f32>(0.2126, 0.7152, 0.0722));
    // An S-curve on the luma.
    let s = smoothstep(0.0, 1.0, y);
    let curved = mix(y, s, p.contrast);
    let tone = mix(linear_to_srgb(p.shadows.rgb), linear_to_srgb(p.highlights.rgb), smoothstep(0.15, 0.85, curved));
    // Overlay the tone colour onto the image, keeping its luma.
    var graded = mix(g, tone * curved * 2.0, 0.5);
    graded = graded + (curved - dot(graded, vec3<f32>(0.2126, 0.7152, 0.0722)));
    g = mix(g, graded, p.amount);
    return premul(vec4<f32>(srgb_to_linear(clamp(g, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
