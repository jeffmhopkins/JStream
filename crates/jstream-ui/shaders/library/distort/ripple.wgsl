// @name Ripple
//
// Rings of waves spreading from a point, as on a pond.
//
// @param amplitude float 0..0.05 = 0.01 "Amplitude"
// @param frequency float 1..80 = 30 "Rings"
// @param speed float -10..10 = 3 "Speed"
// @param center_x float 0..1 = 0.5 "Centre X"
// @param center_y float 0..1 = 0.5 "Centre Y"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = frame.in_size.x / frame.in_size.y;
    var d = in.uv - vec2<f32>(p.center_x, p.center_y);
    d.x = d.x * aspect;
    let r = length(d);
    let wave = sin(r * p.frequency - frame.time * p.speed) * p.amplitude / (1.0 + r * 4.0);
    var off = select(vec2<f32>(0.0), d / r * wave, r > 1e-4);
    off.x = off.x / aspect;
    return src(in.uv + off);
}
