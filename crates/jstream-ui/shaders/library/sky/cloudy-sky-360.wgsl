// @name Cloudy sky 360
//
// A daytime sky all around a 3D scene, with a sun and drifting clouds lit from its
// side.
//
// A 360 degree panorama for a 3D scene's sky: pick it as an environment light's Image,
// with Backdrop on. It turns as the camera looks around and lights the scene's models.
//
// @size 2048x1024
// @param cover float 0..1 = 0.5 "Cloud cover"
// @param wind float 0..4 = 0.6 "Wind"
// @param sun_turn float -180..180 = 35 "Sun direction"
// @param sun_height float 0..90 = 40 "Sun height"
// @param sky_color color = #2f6fd8ff "Sky"
// @param horizon_color color = #b9d4f0ff "Horizon"
// @param ground_color color = #4a4f46ff "Ground"
// @param brightness float 0..4 = 1 "Brightness"

// The direction toward the sun.
fn sun() -> vec3<f32> {
    return sky_dir(vec2<f32>(0.5 + p.sun_turn / 360.0, 0.5 - p.sun_height / 180.0));
}

// How much cloud there is at `q` on the cloud layer, 0 to 1.
fn cloud(q: vec2<f32>) -> f32 {
    let warp = vec2<f32>(fbm(q * 0.6, 4), fbm(q * 0.6 + vec2<f32>(5.2, 1.3), 4));
    let n = fbm(q + warp * 1.1, 6);
    let edge = mix(0.72, 0.36, p.cover);
    return smoothstep(edge, edge + 0.18, n);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = sky_dir(in.uv);
    let s = sun();
    let up = max(d.y, 0.0);
    // The sky, deeper overhead, pale at the horizon, brighter toward the sun.
    var c = mix(p.horizon_color.rgb, p.sky_color.rgb, pow(up, 0.45));
    let toward = max(dot(d, s), 0.0);
    c += vec3<f32>(1.0, 0.92, 0.75) * pow(toward, 8.0) * 0.35;
    // The sun's disc, hidden where a cloud covers it.
    var sun_disc = smoothstep(0.99985, 0.9999, toward) * 6.0 + pow(toward, 900.0) * 1.5;
    if d.y > 0.0 {
        // The cloud layer: a plane overhead, seen along d, drifting with the wind.
        let q = d.xz / (d.y + 0.2) * 1.6 + vec2<f32>(sys.time * p.wind * 0.05, sys.time * p.wind * 0.02);
        let density = cloud(q);
        if density > 0.0 {
            // Lit from the sun: thinner toward it, so the far side of each cloud is shaded.
            let toward_sun = normalize(s.xz + vec2<f32>(1e-4, 0.0)) * 0.18;
            let shade = cloud(q + toward_sun);
            let lit = mix(vec3<f32>(1.0, 0.98, 0.94), vec3<f32>(0.52, 0.56, 0.64), shade * 0.85);
            let glow = 1.0 + pow(toward, 6.0) * 0.6;
            // Clouds fade into the haze toward the horizon.
            let fade = smoothstep(0.0, 0.18, d.y);
            c = mix(c, lit * glow, density * fade * 0.95);
            sun_disc *= 1.0 - density * fade;
        }
    } else {
        let below = min(-d.y * 6.0, 1.0);
        c = mix(p.horizon_color.rgb * 0.8, p.ground_color.rgb, below);
        sun_disc = 0.0;
    }
    c += vec3<f32>(1.0, 0.95, 0.85) * sun_disc;
    return vec4<f32>(c * p.brightness, 1.0);
}
