// @name Motion blur
//
// Smears the picture along one direction, as a fast pan does.
//
// @param length float 0..100 = 24 "Length (px)"
// @param angle float 0..360 = 0 "Angle (degrees)"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let a = radians(p.angle);
    let step = vec2<f32>(cos(a), sin(a)) * p.length / frame.in_size;
    var sum = vec4<f32>(0.0);
    let n = 32;
    for (var i = 0; i < n; i++) {
        let t = f32(i) / f32(n - 1) - 0.5;
        sum = sum + src(in.uv + step * t);
    }
    return sum / f32(n);
}
