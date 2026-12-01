// @name Luma key
//
// Makes the dark (or bright) parts of the picture transparent, for flames, smoke and
// titles shot on black.
//
// @param low float 0..1 = 0.1 "Low"
// @param high float 0..1 = 0.3 "High"
// @param invert bool = false "Key the bright parts"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let y = luma(linear_to_srgb(max(c.rgb, vec3<f32>(0.0))));
    var a = smoothstep(p.low, max(p.high, p.low + 0.001), y);
    if (p.invert == 1u) {
        a = 1.0 - a;
    }
    return premul(vec4<f32>(c.rgb, c.a * a));
}
