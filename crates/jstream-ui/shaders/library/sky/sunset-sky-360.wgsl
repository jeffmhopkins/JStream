// @name Sunset sky 360
//
// A sunset all around a 3D scene: the sun low on the horizon, the sky warm around it
// and streaks of cloud lit from below.
//
// A 360 degree panorama for a 3D scene's sky: pick it as an environment light's Image,
// with Backdrop on. It turns as the camera looks around and lights the scene's models.
//
// @size 2048x1024
// @param sun_turn float -180..180 = 0 "Sun direction"
// @param sun_height float -5..30 = 3 "Sun height"
// @param clouds float 0..1 = 0.5 "Clouds"
// @param wind float 0..4 = 0.3 "Wind"
// @param glow_color color = #ff7a2eff "Glow"
// @param sky_color color = #1d2a5cff "Sky"
// @param cloud_color color = #ff8a6aff "Cloud light"
// @param ground_color color = #120c10ff "Ground"
// @param brightness float 0..4 = 1 "Brightness"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = sky_dir(in.uv);
    let s = sky_dir(vec2<f32>(0.5 + p.sun_turn / 360.0, 0.5 - p.sun_height / 180.0));
    let toward = max(dot(d, s), 0.0);
    // How near the sun's side of the sky this is, around the horizon.
    let side = 0.5 + 0.5 * dot(normalize(d.xz + vec2<f32>(1e-4, 0.0)), normalize(s.xz + vec2<f32>(1e-4, 0.0)));
    let up = max(d.y, 0.0);
    // Warm low down on the sun's side, cooling and deepening overhead and away from it.
    let warm = p.glow_color.rgb * (0.35 + 0.9 * pow(side, 3.0));
    let high = p.sky_color.rgb * (0.6 + 0.4 * side);
    var c = mix(warm, high, smoothstep(0.0, 0.55, pow(up, 0.6)));
    c += vec3<f32>(1.0, 0.85, 0.6) * pow(toward, 3.0) * 0.25;
    c += vec3<f32>(1.0, 0.7, 0.4) * pow(toward, 40.0) * 0.8;
    let sun_disc = smoothstep(0.99975, 0.99985, toward);
    if d.y > 0.0 {
        // Long thin clouds, stretched along the wind, lit from below by the sun.
        let q = d.xz / (d.y + 0.08) * vec2<f32>(0.35, 1.2) + vec2<f32>(sys.time * p.wind * 0.03, 0.0);
        let n = fbm(q + fbm(q * 0.7, 3) * 0.8, 6);
        let edge = mix(0.78, 0.42, p.clouds);
        let density = smoothstep(edge, edge + 0.2, n) * smoothstep(0.0, 0.08, d.y);
        let lit = mix(p.sky_color.rgb * 0.7, p.cloud_color.rgb * 1.4, pow(side, 2.0))
            + vec3<f32>(1.0, 0.75, 0.45) * pow(toward, 8.0) * 1.5;
        c = mix(c, lit, density * 0.9);
        c += vec3<f32>(1.0, 0.9, 0.75) * sun_disc * 8.0 * (1.0 - density);
    } else {
        // The land in silhouette, a little of the glow on it near the horizon.
        let below = min(-d.y * 30.0, 1.0);
        c = mix(warm * 0.5, p.ground_color.rgb, below);
    }
    return vec4<f32>(c * p.brightness, 1.0);
}
