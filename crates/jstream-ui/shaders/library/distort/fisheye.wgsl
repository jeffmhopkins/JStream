// @name Fisheye
//
// Bulges the picture out from the middle like a wide lens, or pinches it in.
//
// @param amount float -1..1 = 0.5 "Amount"
// @param zoom float 0.5..2 = 1 "Zoom"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = frame.in_size.x / frame.in_size.y;
    var d = (in.uv - 0.5) * 2.0;
    d.x = d.x * aspect;
    let r = length(d);
    let k = 1.0 + p.amount * r * r * 0.25;
    var q = d / k / p.zoom;
    q.x = q.x / aspect;
    let uv = q * 0.5 + 0.5;
    let inside = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
    return select(vec4<f32>(0.0), src(uv), inside);
}
