// @name Scene echo
//
// A scene with ghostly trails: each frame leaves a fading, slightly zoomed and tinted
// copy behind it, for dreamy motion.
//
// @feedback
// @param scene scene "Scene"
// @param decay float 0.5..0.98 = 0.85 "Trail"
// @param zoom float -0.02..0.02 = 0.005 "Trail zoom"
// @param tint color = #a0c4ffff "Trail tint"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let now = scene(in.uv);
    let back = (in.uv - 0.5) * (1.0 - p.zoom) + 0.5;
    let trail = previous(back) * p.decay * vec4<f32>(p.tint.rgb, 1.0);
    // The scene over its own trail.
    return now + trail * (1.0 - now.a);
}
