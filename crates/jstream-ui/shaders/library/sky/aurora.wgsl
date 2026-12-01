// @name Aurora
//
// Northern lights: green and violet curtains rippling slowly over a starry sky.
//
// @param speed float 0..1 = 0.15 "Speed"
// @param intensity float 0..3 = 1 "Intensity"
// @param low color = #2bff88ff "Lower colour"
// @param high color = #9d4eddff "Upper colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let y = 1.0 - in.uv.y;
    let x = in.uv.x * aspect;
    let t = sys.time * p.speed;
    var c = mix(vec3<f32>(0.0, 0.01, 0.03), vec3<f32>(0.01, 0.02, 0.06), y);
    c = c + vec3<f32>(step(0.997, hash12(floor(in.uv * sys.size / 2.0)))) * 0.6;
    // A few curtains, each a wavy line with light hanging above it.
    for (var i = 0; i < 4; i++) {
        let fi = f32(i);
        let base = 0.35 + fi * 0.08 + 0.08 * fbm(vec2<f32>(x * 0.6 + t + fi * 3.0, fi), 4);
        let above = y - base;
        let curtain = exp(-max(above, 0.0) * 6.0) * smoothstep(-0.01, 0.02, above);
        let rays = 0.5 + 0.5 * noise(vec2<f32>(x * 18.0 + fi * 7.0, t * 4.0));
        let tone = mix(p.low.rgb, p.high.rgb, clamp(above * 3.0, 0.0, 1.0));
        c = c + tone * curtain * rays * 0.35 * p.intensity;
    }
    return vec4<f32>(c, 1.0);
}
