// @name Hue shift
//
// Rotates every hue around the colour wheel, optionally cycling with time.
//
// @param hue float -180..180 = 0 "Hue (degrees)"
// @param cycle float 0..120 = 0 "Cycle (degrees a second)"
// @param saturation float 0..2 = 1 "Saturation"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let a = radians(p.hue + p.cycle * frame.time);
    // Rotation about the grey axis (1, 1, 1).
    let k = vec3<f32>(0.57735);
    let cs = cos(a);
    let rotated = g * cs + cross(k, g) * sin(a) + k * dot(k, g) * (1.0 - cs);
    let y = dot(rotated, vec3<f32>(0.2126, 0.7152, 0.0722));
    let out = mix(vec3<f32>(y), rotated, p.saturation);
    return premul(vec4<f32>(srgb_to_linear(clamp(out, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
