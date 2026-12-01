// @name Scene ripple
//
// Rings ripple out from the middle of a scene you choose, as if it were the surface of a
// pond.
//
// @size 640x360
// @param bg scene "Background"
// @param amp float 0..0.1 = 0.03 "Amount"
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = in.uv - 0.5;
    let r = length(d * vec2<f32>(sys.size.x / sys.size.y, 1.0));
    let w = sin(r * 40.0 - sys.time * 6.0) * p.amp * exp(-r * 3.0);
    return bg(in.uv + normalize(d + 1e-5) * w);
}
