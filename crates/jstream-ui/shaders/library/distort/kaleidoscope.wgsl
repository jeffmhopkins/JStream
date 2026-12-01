// @name Kaleidoscope
//
// Folds the picture into mirrored wedges around the centre, turning slowly.
//
// @param segments int 2..24 = 8 "Segments"
// @param spin float -2..2 = 0.1 "Spin"
// @param zoom float 0.2..3 = 1 "Zoom"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = frame.in_size.x / frame.in_size.y;
    var d = in.uv - 0.5;
    d.x = d.x * aspect;
    let r = length(d) / p.zoom;
    var a = atan2(d.y, d.x) + frame.time * p.spin;
    let wedge = 6.2831853 / f32(p.segments);
    a = abs((a % wedge + wedge) % wedge - wedge * 0.5);
    let q = vec2<f32>(cos(a), sin(a)) * r;
    return src(vec2<f32>(q.x / aspect, q.y) + 0.5);
}
