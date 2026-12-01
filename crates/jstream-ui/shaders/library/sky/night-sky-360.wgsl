// @name Night sky 360
//
// A clear night all around a 3D scene: stars, a faint band of light, a moon and a glow
// along the horizon.
//
// A 360 degree panorama for a 3D scene's sky: pick it as an environment light's Image,
// with Backdrop on. It turns as the camera looks around and lights the scene's models.
// For pin-sharp stars, set Stars here to 0 and turn up the light's own Stars.
//
// @size 4096x2048
// @param stars float 0..1 = 0.6 "Stars"
// @param twinkle float 0..1 = 0.4 "Twinkle"
// @param band float 0..1 = 0.5 "Star band"
// @param moon_size float 0..10 = 2.5 "Moon size"
// @param moon_turn float -180..180 = -40 "Moon direction"
// @param moon_height float 0..90 = 32 "Moon height"
// @param clouds float 0..1 = 0.2 "Clouds"
// @param sky_color color = #02040cff "Sky"
// @param horizon_color color = #0d1a33ff "Horizon"
// @param ground_color color = #030405ff "Ground"
// @param brightness float 0..4 = 1 "Brightness"

// A hash of a 3D cell in 0..1, and three of them.
fn hash13(c: vec3<f32>) -> f32 {
    return hash12(c.xy + hash12(c.yz + c.x * 0.37) * 91.7);
}
fn hash33(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(hash13(c), hash13(c + 13.1), hash13(c + 27.7));
}

// One layer of stars: a lattice of `n` cells across, each holding a star with chance
// `chance`, as small soft points of about `size` radians.
fn star_layer(d: vec3<f32>, n: f32, chance: f32, size: f32) -> vec3<f32> {
    let cell = floor(d * n);
    let h = hash33(cell);
    if h.x > chance {
        return vec3<f32>(0.0);
    }
    // The star sits in the middle of its cell, so its glow never reaches past it.
    let at = normalize((cell + 0.25 + 0.5 * h) / n);
    let far = length(d - at);
    let bright = pow(h.y, 8.0) * 4.0 + 0.12;
    let blink = 1.0 - p.twinkle * 0.5 * (1.0 + sin(sys.time * (2.0 + h.z * 5.0) + h.y * 40.0));
    let tint = mix(vec3<f32>(0.75, 0.85, 1.0), vec3<f32>(1.0, 0.85, 0.7), h.z);
    return tint * bright * blink * exp(-far * far / (size * size));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = sky_dir(in.uv);
    let up = max(d.y, 0.0);
    var c = mix(p.horizon_color.rgb, p.sky_color.rgb, pow(up, 0.35));
    // A band of faint light: a great circle tilted across the sky, mottled.
    let axis = normalize(vec3<f32>(0.45, 0.6, 0.66));
    let off = dot(d, axis);
    let mottle = fbm(d.xy * 7.0 + vec2<f32>(d.z * 4.3, d.z * -2.9), 5);
    let band = exp(-off * off * 18.0) * (0.4 + mottle) * p.band;
    c += vec3<f32>(0.05, 0.055, 0.08) * band;
    // Stars: faint and many, then fewer and brighter, thinning toward the horizon.
    let pixel = 6.2832 / sys.size.x;
    var s = star_layer(d, 220.0, 0.12, pixel * 0.8) * 0.4 + star_layer(d, 90.0, 0.14, pixel);
    s *= p.stars * (1.0 + band * 1.5) * smoothstep(-0.02, 0.15, d.y);
    c += s;
    // The moon, a soft halo around it, and moonlight on the clouds.
    let moon = sky_dir(vec2<f32>(0.5 + p.moon_turn / 360.0, 0.5 - p.moon_height / 180.0));
    let toward = max(dot(d, moon), 0.0);
    let radius = radians(max(p.moon_size, 0.01)) * 0.5;
    let from_centre = acos(min(toward, 1.0));
    let disc = (1.0 - smoothstep(radius * 0.92, radius, from_centre)) * step(0.01, p.moon_size);
    let face = 0.82 + 0.18 * fbm((d - moon).xy * 500.0, 3);
    c += vec3<f32>(0.03, 0.04, 0.07) * pow(toward, 60.0) * step(0.01, p.moon_size);
    if d.y > 0.0 && p.clouds > 0.0 {
        let q = d.xz / (d.y + 0.12) * 1.2 + vec2<f32>(sys.time * 0.01, 0.0);
        let n = fbm(q + fbm(q * 0.5, 3), 5);
        let edge = mix(0.75, 0.4, p.clouds);
        let density = smoothstep(edge, edge + 0.25, n) * smoothstep(0.0, 0.2, d.y);
        let lit = vec3<f32>(0.03, 0.035, 0.05) + vec3<f32>(0.12, 0.13, 0.16) * pow(toward, 12.0);
        c = mix(c, lit, density * 0.9);
    }
    c = mix(c, vec3<f32>(1.0, 0.97, 0.9) * face * 1.6, disc);
    if d.y < 0.0 {
        c = mix(p.horizon_color.rgb * 0.6, p.ground_color.rgb, min(-d.y * 8.0, 1.0));
    }
    return vec4<f32>(c * p.brightness, 1.0);
}
