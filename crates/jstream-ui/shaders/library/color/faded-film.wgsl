// @name Faded film
//
// Lifted blacks, softened whites, a warm cast and a little less colour: a print left
// in the sun.
//
// @param fade float 0..0.5 = 0.15 "Fade"
// @param warmth float -1..1 = 0.3 "Warmth"
// @param saturation float 0..1.5 = 0.75 "Saturation"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    var g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    g = mix(vec3<f32>(p.fade), vec3<f32>(1.0 - p.fade * 0.5), g);
    g = g + vec3<f32>(0.04, 0.0, -0.04) * p.warmth;
    let y = dot(g, vec3<f32>(0.2126, 0.7152, 0.0722));
    g = mix(vec3<f32>(y), g, p.saturation);
    return premul(vec4<f32>(srgb_to_linear(clamp(g, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
