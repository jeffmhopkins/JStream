// @name Scene kaleidoscope
//
// A scene you choose, folded into turning mirrored wedges like a kaleidoscope.
//
// @param scene scene "Scene"
// @param segments int 2..24 = 6 "Segments"
// @param spin float -1..1 = 0.1 "Spin"
// @param zoom float 0.2..3 = 1 "Zoom"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var d = in.uv - 0.5;
    d.x = d.x * aspect;
    let r = length(d) / p.zoom;
    var a = atan2(d.y, d.x) + sys.time * p.spin;
    let wedge = 6.2831853 / f32(p.segments);
    a = abs((a % wedge + wedge) % wedge - wedge * 0.5);
    let q = vec2<f32>(cos(a), sin(a)) * r;
    return scene(vec2<f32>(q.x / aspect, q.y) + 0.5);
}
