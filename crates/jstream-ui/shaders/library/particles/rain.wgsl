// @name Rain
//
// Falling rain streaks at a slant, in layers, over a transparent background.
//
// @param speed float 0..4 = 1.5 "Speed"
// @param density float 0.2..3 = 1 "Density"
// @param angle float -0.5..0.5 = 0.15 "Slant"
// @param color color = #b8c6dbff "Colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var a = 0.0;
    for (var l = 0; l < 4; l++) {
        let fl = f32(l);
        var uv = in.uv * vec2<f32>(aspect, 1.0);
        uv.x = uv.x + uv.y * p.angle;
        let cols = 60.0 * p.density * (1.0 + fl * 0.5);
        let x = uv.x * cols + fl * 13.7;
        let id = floor(x);
        let h = hash12(vec2<f32>(id, fl));
        let fall = sys.time * p.speed * (1.5 + h) / (1.0 + fl * 0.3);
        let y = fract(uv.y * 0.6 - fall + h * 10.0);
        let streak = smoothstep(0.0, 0.05, y) * smoothstep(0.25, 0.05, y);
        let thin = smoothstep(0.5, 0.0, abs(fract(x) - 0.5) * 2.0 * (2.0 + fl));
        a = max(a, streak * thin * step(0.5, h) * (0.8 - fl * 0.15));
    }
    return vec4<f32>(p.color.rgb * a, a);
}
