// @name CRT monitor
//
// An old tube screen: curved glass, scanlines, a phosphor mask, a soft bloom and dark
// corners.
//
// @param curvature float 0..0.5 = 0.12 "Curvature"
// @param scanlines float 0..1 = 0.45 "Scanlines"
// @param lines float 120..1080 = 360 "Lines"
// @param mask float 0..1 = 0.3 "Phosphor mask"
// @param glow float 0..1 = 0.25 "Glow"
// @param vignette float 0..1 = 0.35 "Vignette"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    var d = in.uv * 2.0 - 1.0;
    d = d * (1.0 + p.curvature * dot(d, d) * vec2<f32>(0.25, 0.35));
    let uv = d * 0.5 + 0.5;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    var c = src(uv).rgb;
    // A cheap glow from a few wider taps.
    let px = 2.0 / frame.in_size;
    let blur = (src(uv + vec2<f32>(px.x, 0.0)).rgb + src(uv - vec2<f32>(px.x, 0.0)).rgb
        + src(uv + vec2<f32>(0.0, px.y)).rgb + src(uv - vec2<f32>(0.0, px.y)).rgb) * 0.25;
    c = c + blur * p.glow;
    let scan = 0.5 + 0.5 * cos(uv.y * p.lines * 6.2831853);
    c = c * mix(1.0, 0.35 + 0.65 * scan, p.scanlines);
    // Aperture grille: red, green and blue stripes, three to a column of pixels.
    let column = u32(in.pos.x) % 3u;
    // A select per channel, as a dynamic index into a vector doesn't compile on every
    // Windows shader compiler.
    let lit = vec3<u32>(0u, 1u, 2u) == vec3<u32>(column);
    let m = select(vec3<f32>(1.0 - p.mask), vec3<f32>(1.0), lit);
    c = c * m * (1.0 + p.mask * 0.6);
    let v = 1.0 - p.vignette * smoothstep(0.4, 1.4, length(d));
    return vec4<f32>(c * v, 1.0);
}
