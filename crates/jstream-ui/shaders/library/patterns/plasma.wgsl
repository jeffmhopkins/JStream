// @name Plasma
//
// The demoscene classic: sine waves summed into flowing bands of colour.
//
// @param speed float 0..4 = 1 "Speed"
// @param scale float 1..20 = 6 "Scale"
// @param palette float 0..1 = 0 "Palette shift"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * p.scale;
    let t = sys.time * p.speed;
    var v = sin(uv.x + t);
    v = v + sin((uv.y + t) * 0.5);
    v = v + sin((uv.x + uv.y + t) * 0.5);
    let c = uv + vec2<f32>(sin(t / 3.0), cos(t / 2.0)) * p.scale * 0.5;
    v = v + sin(sqrt(dot(c, c) + 1.0) + t);
    v = v * 0.5;
    let col = 0.5 + 0.5 * cos(6.2831853 * (v * 0.5 + p.palette + vec3<f32>(0.0, 0.33, 0.67)));
    return vec4<f32>(srgb_to_linear(col), 1.0);
}
