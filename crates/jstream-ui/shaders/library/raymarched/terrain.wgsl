// @name Terrain flyover
//
// Gliding low over rolling hills under a hazy sky, lit by a low sun.
//
// @size 1280x720
// @param speed float 0..4 = 1 "Speed"
// @param hills float 0.2..3 = 1 "Hill height"
// @param ground color = #6a994eff "Ground"
// @param sky color = #a2d2ffff "Sky"

fn terrain(x: vec2<f32>) -> f32 {
    return fbm(x * 0.25, 6) * 3.0 * p.hills;
}

// The same hills with fewer octaves, for finding where a ray lands: cheap enough to
// march at full HD on a laptop GPU, with the fine detail added for the shading only.
fn coarse(x: vec2<f32>) -> f32 {
    return fbm(x * 0.25, 3) * 3.0 * p.hills;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, 0.5 - in.uv.y);
    let t = sys.time * p.speed;
    let ro = vec3<f32>(0.0, 0.0, t * 2.0);
    let base = terrain(ro.xz);
    let eye = vec3<f32>(ro.x, base + 1.2 + p.hills, ro.z);
    let rd = normalize(vec3<f32>(uv.x, uv.y - 0.15, 1.0));
    let sun = normalize(vec3<f32>(-0.6, 0.35, 0.7));
    var d = 0.1;
    var hit = false;
    for (var i = 0; i < 80; i++) {
        let pos = eye + rd * d;
        let h = pos.y - coarse(pos.xz);
        if (h < 0.004 * d) {
            hit = true;
            break;
        }
        // Longer steps further away, where a near miss doesn't show.
        d = d + max(h * 0.45, 0.01 + d * 0.002);
        if (d > 60.0) {
            break;
        }
    }
    // A ray that ran out of steps without leaving the hills is skimming a slope: count
    // it as landing there rather than showing sky through the ground.
    if (!hit && d < 60.0) {
        hit = true;
    }
    let skyc = mix(p.sky.rgb, p.sky.rgb * 0.4, clamp(rd.y * 2.0, 0.0, 1.0))
        + vec3<f32>(1.0, 0.7, 0.4) * pow(max(dot(rd, sun), 0.0), 16.0);
    var c = skyc;
    if (hit) {
        let pos = eye + rd * d;
        let e = 0.05;
        let n = normalize(vec3<f32>(
            terrain(pos.xz - vec2<f32>(e, 0.0)) - terrain(pos.xz + vec2<f32>(e, 0.0)),
            2.0 * e,
            terrain(pos.xz - vec2<f32>(0.0, e)) - terrain(pos.xz + vec2<f32>(0.0, e)),
        ));
        let diff = max(dot(n, sun), 0.0);
        let rock = smoothstep(0.6, 0.9, 1.0 - n.y);
        let albedo = mix(p.ground.rgb, vec3<f32>(0.35, 0.3, 0.25), rock);
        c = albedo * (0.1 + diff * vec3<f32>(1.0, 0.9, 0.75));
        c = mix(c, skyc, 1.0 - exp(-d * 0.04));
    }
    return vec4<f32>(c, 1.0);
}
