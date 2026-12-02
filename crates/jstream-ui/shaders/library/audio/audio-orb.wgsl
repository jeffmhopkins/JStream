// @name Audio orb
//
// A raymarched sphere whose surface bulges with the spectrum, glowing brighter as the
// sound gets louder. Hears the program mix unless you pick a bus or a source.
//
// @size 1280x720
// @audio
// @param gain float 0..2 = 1 "Bulge"
// @param color color = #7209b7ff "Colour"
// @param glow color = #4cc9f0ff "Glow"

// Four neighbouring bands averaged, so the surface swells smoothly.
fn group(g: i32) -> f32 {
    let b = g * 4;
    return (audio_band(b) + audio_band(b + 1) + audio_band(b + 2) + audio_band(b + 3)) * 0.25;
}

fn orb(q: vec3<f32>) -> f32 {
    let d = normalize(q);
    // The direction picks a band: low notes at the front, higher towards the back and
    // the poles.
    let a = atan2(d.z, d.x) / 3.14159265;
    let f = min(abs(a) * 8.0 + abs(d.y) * 6.0, 14.0);
    let i = i32(f);
    let level = mix(group(i), group(i + 1), smoothstep(0.0, 1.0, fract(f)));
    let bump = level * 0.3 * gain_of();
    return length(q) - 1.0 - bump;
}

fn gain_of() -> f32 { return p.gain; }

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, 0.5 - in.uv.y);
    let ang = sys.time * 0.3;
    let ro = vec3<f32>(sin(ang) * 3.5, 0.5, -cos(ang) * 3.5);
    let fw = normalize(-ro);
    let rt = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), fw));
    let up = cross(fw, rt);
    let rd = normalize(fw * 1.5 + rt * uv.x + up * uv.y);
    var d = 0.0;
    var hit = false;
    var nearest = 9.0;
    for (var i = 0; i < 120; i++) {
        let h = orb(ro + rd * d);
        nearest = min(nearest, h);
        if (h < 0.002) {
            hit = true;
            break;
        }
        d = d + h * 0.4;
        if (d > 8.0) {
            break;
        }
    }
    var c = p.glow.rgb * exp(-nearest * 4.0) * (0.2 + sys.level * 2.0);
    if (hit) {
        let pos = ro + rd * d;
        let e = vec2<f32>(0.002, 0.0);
        let n = normalize(vec3<f32>(
            orb(pos + e.xyy) - orb(pos - e.xyy),
            orb(pos + e.yxy) - orb(pos - e.yxy),
            orb(pos + e.yyx) - orb(pos - e.yyx),
        ));
        let l = normalize(vec3<f32>(0.4, 0.8, -0.4));
        let diff = max(dot(n, l), 0.0);
        let fres = pow(1.0 - max(dot(-rd, n), 0.0), 2.0);
        c = p.color.rgb * (0.15 + diff) + p.glow.rgb * fres * (0.5 + sys.level * 2.0);
    }
    return vec4<f32>(c, 1.0);
}
