// @name Zoom blur
//
// Streaks every pixel toward a centre point, as with a lens zoomed during the
// exposure.
//
// @param strength float 0..0.5 = 0.12 "Strength"
// @param center_x float 0..1 = 0.5 "Centre X"
// @param center_y float 0..1 = 0.5 "Centre Y"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let center = vec2<f32>(p.center_x, p.center_y);
    let d = in.uv - center;
    var sum = vec4<f32>(0.0);
    let n = 32;
    for (var i = 0; i < n; i++) {
        let t = f32(i) / f32(n - 1);
        sum = sum + src(center + d * (1.0 - p.strength * t));
    }
    return sum / f32(n);
}
