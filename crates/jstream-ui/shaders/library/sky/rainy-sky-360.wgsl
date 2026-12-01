// @name Rainy sky 360
//
// Low grey cloud all around a 3D scene, curtains of rain in the distance, falling
// streaks and mist along the horizon.
//
// A 360 degree panorama for a 3D scene's sky: pick it as an environment light's Image,
// with Backdrop on. It turns as the camera looks around and lights the scene's models.
//
// @size 2048x1024
// @param rain float 0..1 = 0.6 "Rain"
// @param fall float 0..4 = 1 "Fall speed"
// @param slant float -1..1 = 0.2 "Slant"
// @param wind float 0..4 = 1 "Wind"
// @param mist float 0..1 = 0.5 "Mist"
// @param cloud_color color = #6b7380ff "Cloud"
// @param dark_color color = #3a404aff "Cloud shadow"
// @param ground_color color = #2a2d2fff "Ground"
// @param brightness float 0..4 = 1 "Brightness"

// Value noise that repeats every `period` cells across x, so a pattern laid around the
// panorama meets itself without a seam at the back.
fn wrapped_noise(q: vec2<f32>, period: f32) -> f32 {
    let i = floor(q);
    let f = fract(q);
    let u = f * f * (3.0 - 2.0 * f);
    let x0 = i.x - period * floor(i.x / period);
    let x1 = x0 + 1.0 - period * floor((x0 + 1.0) / period);
    let a = hash12(vec2<f32>(x0, i.y));
    let b = hash12(vec2<f32>(x1, i.y));
    let c = hash12(vec2<f32>(x0, i.y + 1.0));
    let e = hash12(vec2<f32>(x1, i.y + 1.0));
    return mix(mix(a, b, u.x), mix(c, e, u.x), u.y);
}

// Fractal `wrapped_noise`, `octaves` layers, repeating every `period` cells across x.
fn wrapped_fbm(q: vec2<f32>, period: f32, octaves: i32) -> f32 {
    var sum = 0.0;
    var weight = 0.5;
    var total = 0.0;
    var r = q;
    var n = period;
    for (var i = 0; i < octaves; i = i + 1) {
        sum = sum + weight * wrapped_noise(r, n);
        total = total + weight;
        r = r * 2.0 + vec2<f32>(0.0, 9.1);
        n = n * 2.0;
        weight = weight * 0.5;
    }
    return sum / total;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = sky_dir(in.uv);
    let up = max(d.y, 0.0);
    var c = mix(p.cloud_color.rgb * 1.1, p.cloud_color.rgb * 0.9, pow(up, 0.5));
    if d.y > 0.0 {
        // The cloud base: heavy, close and moving, darker where it is thickest.
        let q = d.xz / (d.y + 0.25) * 1.5 + vec2<f32>(sys.time * p.wind * 0.04, sys.time * p.wind * 0.015);
        let n = fbm(q * 0.8 + vec2<f32>(fbm(q * 0.4 + 3.1, 3), fbm(q * 0.4 + 7.7, 3)) * 1.5, 5);
        let thick = smoothstep(0.3, 0.8, n) * smoothstep(0.0, 0.3, d.y);
        c = mix(c, p.dark_color.rgb, thick * 0.8);
    } else {
        c = mix(p.cloud_color.rgb * 0.85, p.ground_color.rgb, min(-d.y * 12.0, 1.0));
    }
    // Curtains of rain in the distance: grey streaks hanging from the cloud base to the
    // horizon, coming and going around the sky, drifting with the wind.
    let x = in.uv.x + in.uv.y * p.slant * 0.05;
    let curtains = smoothstep(0.35, 0.75, wrapped_fbm(vec2<f32>((x + sys.time * p.wind * 0.0004) * 40.0, sys.time * 0.05), 40.0, 4));
    let streaks = 0.6 + 0.4 * wrapped_noise(vec2<f32>(x * 900.0, in.uv.y * 12.0 - sys.time * p.fall * 6.0), 900.0);
    let hanging = smoothstep(-0.04, 0.01, d.y) * (1.0 - smoothstep(0.08, 0.35, d.y));
    let curtain = curtains * streaks * hanging * p.rain;
    c = mix(c, p.dark_color.rgb * 1.1, curtain * 0.7);
    // Mist: the horizon fades into the cloud's colour.
    let haze = exp(-abs(d.y) * 14.0) * p.mist;
    c = mix(c, p.cloud_color.rgb * 1.05, haze);
    // Fine rain all around, faint: falling striations over everything.
    let fine = smoothstep(0.55, 0.9, wrapped_noise(vec2<f32>(x * 700.0, in.uv.y * 18.0 - sys.time * p.fall * 9.0), 700.0));
    c += vec3<f32>(0.7, 0.75, 0.82) * fine * p.rain * 0.06;
    return vec4<f32>(c * p.brightness, 1.0);
}
