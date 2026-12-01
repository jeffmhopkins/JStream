// @name Wave
//
// The picture waves like a flag, horizontally, vertically or both.
//
// @param amplitude float 0..0.1 = 0.02 "Amplitude"
// @param waves float 0..20 = 3 "Waves"
// @param speed float -10..10 = 2 "Speed"
// @param direction enum horizontal|vertical|both = horizontal "Direction"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let t = frame.time * p.speed;
    var off = vec2<f32>(0.0);
    if (p.direction != 1u) {
        off.x = sin(in.uv.y * 6.2831853 * p.waves + t) * p.amplitude;
    }
    if (p.direction != 0u) {
        off.y = sin(in.uv.x * 6.2831853 * p.waves + t) * p.amplitude;
    }
    return src(in.uv + off);
}
