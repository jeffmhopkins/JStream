// @name Sunset sky
//
// A sky at golden hour: a warm horizon fading up to deep blue, a low sun with a halo
// and thin clouds drifting across.
//
// @param sun_height float -0.2..0.6 = 0.08 "Sun height"
// @param clouds float 0..1 = 0.5 "Clouds"
// @param speed float 0..1 = 0.05 "Cloud speed"
// @param horizon color = #ff7b39ff "Horizon"
// @param zenith color = #1b2a6bff "Overhead"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let y = 1.0 - in.uv.y;
    var c = mix(p.horizon.rgb, p.zenith.rgb, smoothstep(0.0, 0.8, y));
    let sun = vec2<f32>(0.5 * aspect, 0.25 + p.sun_height);
    let uv = vec2<f32>(in.uv.x * aspect, y);
    let d = length(uv - sun);
    c = c + vec3<f32>(1.0, 0.85, 0.6) * (smoothstep(0.045, 0.04, d) * 4.0 + exp(-d * 8.0) * 0.6);
    // Long thin clouds, lit from below by the sun.
    let st = vec2<f32>(uv.x * 1.5 + sys.time * p.speed, uv.y * 6.0);
    let n = fbm(st * vec2<f32>(1.0, 1.5), 5);
    let cloud = smoothstep(0.55, 0.8, n) * p.clouds * smoothstep(0.05, 0.3, y);
    let lit = mix(vec3<f32>(0.25, 0.12, 0.2), vec3<f32>(1.0, 0.55, 0.35), exp(-d * 2.0));
    c = mix(c, lit, cloud);
    // Ground below the horizon line.
    c = select(c, vec3<f32>(0.02, 0.01, 0.02), y < 0.15);
    return vec4<f32>(c, 1.0);
}
