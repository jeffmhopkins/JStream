// @name Fireflies
//
// Warm points of light drifting and pulsing over a dark background.
//
// @param count int 8..200 = 80 "Fireflies"
// @param speed float 0..2 = 0.3 "Speed"
// @param size float 0.002..0.03 = 0.008 "Size"
// @param color color = #ffd166ff "Colour"
// @param background color = #04150fff "Background"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = in.uv * vec2<f32>(aspect, 1.0);
    var c = p.background.rgb * (1.2 - in.uv.y * 0.5);
    let t = sys.time * p.speed;
    for (var i = 0; i < p.count; i++) {
        let h = hash22(vec2<f32>(f32(i), 3.7));
        let h2 = hash22(vec2<f32>(f32(i), 9.1));
        let pos = vec2<f32>(
            fract(h.x + 0.05 * sin(t * (0.6 + h2.x) + h.y * 6.28)) * aspect,
            fract(h.y + 0.05 * cos(t * (0.5 + h2.y) + h.x * 6.28)),
        );
        let pulse = pow(0.5 + 0.5 * sin(sys.time * (1.0 + 2.0 * h2.x) + h2.y * 20.0), 4.0);
        let d = length(uv - pos);
        let glow = p.size * p.size / (d * d + p.size * p.size * 0.2);
        c = c + p.color.rgb * glow * pulse * 0.4;
    }
    return vec4<f32>(c, 1.0);
}
