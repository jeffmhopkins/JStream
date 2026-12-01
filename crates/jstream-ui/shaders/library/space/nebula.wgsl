// @name Nebula
//
// Slowly turning clouds of coloured gas with stars glowing through.
//
// @param speed float 0..1 = 0.05 "Speed"
// @param color_a color = #7b2cbfff "Gas colour 1"
// @param color_b color = #ff6d00ff "Gas colour 2"
// @param density float 0..2 = 1 "Density"
// @param stars float 0..1 = 0.5 "Stars"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * 3.0;
    let t = sys.time * p.speed;
    let a = t * 0.3;
    let r = mat2x2<f32>(cos(a), sin(a), -sin(a), cos(a));
    let q = r * uv;
    let w = vec2<f32>(fbm(q + t, 5), fbm(q + vec2<f32>(5.2, 1.3) - t, 5));
    let n = fbm(q + 2.5 * w, 6);
    let gas = smoothstep(0.3, 1.0, n * p.density + 0.2);
    var c = mix(p.color_a.rgb, p.color_b.rgb, clamp(w.x * 1.5, 0.0, 1.0)) * gas * gas * 1.5;
    c = c + p.color_a.rgb * 0.05;
    // Stars: sparse hashed points, twinkling.
    let g = in.uv * sys.size / 3.0;
    let h = hash12(floor(g));
    let tw = 0.6 + 0.4 * sin(sys.time * 3.0 + h * 50.0);
    let star = step(1.0 - 0.004 * p.stars, h) * tw * (1.0 - gas * 0.7);
    return vec4<f32>(c + vec3<f32>(star), 1.0);
}
