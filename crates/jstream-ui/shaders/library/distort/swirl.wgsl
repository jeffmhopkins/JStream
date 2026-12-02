// @name Swirl
//
// Twists the picture around a centre, most at the middle.
//
// @param angle float -720..720 = 180 "Twist (degrees)"
// @param radius float 0..1 = 0.4 "Radius"
// @param center_x float 0..1 = 0.5 "Centre X"
// @param center_y float 0..1 = 0.5 "Centre Y"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = frame.in_size.x / frame.in_size.y;
    let center = vec2<f32>(p.center_x, p.center_y);
    var d = in.uv - center;
    d.x = d.x * aspect;
    let r = length(d);
    let t = max(1.0 - r / max(p.radius, 1e-4), 0.0);
    let a = radians(p.angle) * t * t;
    let rot = vec2<f32>(d.x * cos(a) - d.y * sin(a), d.x * sin(a) + d.y * cos(a));
    return src(center + vec2<f32>(rot.x / aspect, rot.y));
}
