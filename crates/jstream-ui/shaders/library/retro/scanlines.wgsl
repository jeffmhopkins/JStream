// @name Scanlines
//
// Plain dark horizontal lines over the picture, optionally rolling.
//
// @param amount float 0..1 = 0.4 "Amount"
// @param spacing float 2..16 = 4 "Spacing (px)"
// @param roll float 0..60 = 0 "Roll (px a second)"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = src(in.uv);
    let y = in.pos.y + frame.time * p.roll;
    let s = 0.5 + 0.5 * cos(y / p.spacing * 6.2831853);
    return c * (1.0 - p.amount * s);
}
