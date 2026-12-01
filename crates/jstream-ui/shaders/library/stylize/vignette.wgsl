// @name Vignette
//
// Darkens (or tints) the corners to draw the eye to the middle.
//
// @param amount float 0..1 = 0.5 "Amount"
// @param size float 0..1.5 = 0.75 "Size"
// @param softness float 0.01..1 = 0.45 "Softness"
// @param roundness float 0..1 = 1 "Roundness"
// @param color color = #000000ff "Colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = src(in.uv);
    var d = in.uv - 0.5;
    // Round follows the picture's aspect; 0 keeps the frame's shape.
    let aspect = frame.in_size.x / frame.in_size.y;
    d.x = d.x * mix(1.0, aspect, p.roundness);
    let r = length(d) * 2.0 / mix(1.0, aspect, p.roundness * 0.5);
    let v = smoothstep(p.size, p.size + p.softness, r) * p.amount;
    return vec4<f32>(mix(c.rgb, p.color.rgb * c.a, v), c.a);
}
