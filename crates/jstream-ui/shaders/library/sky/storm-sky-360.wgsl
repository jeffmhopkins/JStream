// @name Storm sky 360
//
// A storm all around a 3D scene: dark churning cloud, lightning that flashes and
// strikes the horizon, and rain. Each flash lights the set.
//
// A 360 degree panorama for a 3D scene's sky: pick it as an environment light's Image,
// with Backdrop on. It turns as the camera looks around and lights the scene's models.
//
// @size 2048x1024
// @param lightning float 0..1 = 0.6 "Lightning"
// @param bolts bool = true "Bolts"
// @param rain float 0..1 = 0.5 "Rain"
// @param churn float 0..4 = 1 "Churn"
// @param cloud_color color = #3a3f4dff "Cloud"
// @param dark_color color = #0f1117ff "Cloud shadow"
// @param flash_color color = #c9d4ffff "Flash"
// @param ground_color color = #0b0c0eff "Ground"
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

// The flash now: where it is (a direction), and how bright, 0 when there is none.
struct Flash {
    at: vec3<f32>,
    bright: f32,
    seed: f32,
}

// Lightning comes in slots of about 1.4 seconds; `lightning` is the chance a slot has
// a flash, which flickers two or three times and dies away.
fn flash() -> Flash {
    let slot = floor(sys.time / 1.4);
    let h = hash22(vec2<f32>(slot, 4.7));
    var f: Flash;
    f.seed = slot;
    f.at = sky_dir(vec2<f32>(hash12(vec2<f32>(slot, 9.1)), 0.5 - (6.0 + 22.0 * h.y) / 180.0));
    let t = sys.time - slot * 1.4 - h.y * 0.6;
    if h.x > p.lightning || t < 0.0 {
        f.bright = 0.0;
        return f;
    }
    let flicker = 0.55 + 0.45 * sin(t * 47.0 + h.y * 9.0);
    f.bright = exp(-t * 5.0) * flicker;
    return f;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = sky_dir(in.uv);
    let f = flash();
    let up = max(d.y, 0.0);
    var c = mix(p.cloud_color.rgb, p.dark_color.rgb, pow(up, 0.6));
    var thick = 0.0;
    if d.y > 0.0 {
        // The cloud base, churning: two warps of the noise that move against each other.
        let q = d.xz / (d.y + 0.12) * 1.8;
        let t = sys.time * p.churn * 0.04;
        let w = vec2<f32>(fbm(q * 0.6 + vec2<f32>(t, 0.0), 4), fbm(q * 0.6 + vec2<f32>(0.0, -t) + 5.3, 4));
        let n = fbm(q + w * 2.0 + vec2<f32>(t * 0.5, t * 0.2), 6);
        thick = smoothstep(0.3, 0.75, n) * smoothstep(0.0, 0.2, d.y);
        c = mix(c, p.dark_color.rgb * 0.6, thick);
    } else {
        c = mix(p.cloud_color.rgb * 0.9, p.ground_color.rgb, min(-d.y * 12.0, 1.0));
    }
    // The flash lights the clouds around it, the thin ones most, and the whole sky a little.
    if f.bright > 0.0 {
        let near = pow(max(dot(d, f.at), 0.0), 10.0);
        let lit = (near * (1.0 - thick * 0.6) * 1.6 + 0.12) * f.bright * step(-0.05, d.y);
        c += p.flash_color.rgb * lit;
        // The bolt: a jagged line from the cloud base down to the horizon below the flash.
        if p.bolts != 0u && d.y < f.at.y && d.y > -0.01 {
            let along = (f.at.y - d.y) / max(f.at.y, 0.05);
            let wobble = (fbm(vec2<f32>(along * 9.0, f.seed), 4) - 0.5) * 0.12 * along;
            let az = atan2(d.x, -d.z) - atan2(f.at.x, -f.at.z);
            let off = abs(atan2(sin(az), cos(az)) - wobble);
            let core = exp(-off * off / 0.000004);
            c += p.flash_color.rgb * core * 6.0 * f.bright;
        }
    }
    // Rain: curtains hanging from the cloud base in the distance, and faint streaks all
    // around, a little brighter while it flashes.
    let x = in.uv.x + in.uv.y * 0.01;
    let curtains = smoothstep(0.3, 0.7, wrapped_fbm(vec2<f32>(x * 30.0, sys.time * 0.04), 30.0, 4));
    let streaks = 0.6 + 0.4 * wrapped_noise(vec2<f32>(x * 900.0, in.uv.y * 12.0 - sys.time * 7.0), 900.0);
    let hanging = smoothstep(-0.04, 0.01, d.y) * (1.0 - smoothstep(0.1, 0.4, d.y));
    c = mix(c, p.dark_color.rgb * 0.8 + p.flash_color.rgb * f.bright * 0.1, curtains * streaks * hanging * p.rain * 0.7);
    let fine = smoothstep(0.55, 0.9, wrapped_noise(vec2<f32>(x * 700.0, in.uv.y * 18.0 - sys.time * 10.0), 700.0));
    c += vec3<f32>(0.6, 0.65, 0.75) * fine * p.rain * (0.05 + f.bright * 0.25);
    return vec4<f32>(c * p.brightness, 1.0);
}
