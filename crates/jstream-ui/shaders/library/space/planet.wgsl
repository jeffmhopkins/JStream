// @name Planet
//
// A turning planet lit from the side, with banded clouds, a thin atmosphere and stars
// behind.
//
// @param spin float 0..1 = 0.05 "Spin"
// @param size float 0.1..0.6 = 0.33 "Size"
// @param land color = #2a6f97ff "Surface colour"
// @param cloud color = #f1faeeff "Cloud colour"
// @param atmosphere color = #8ecae6ff "Atmosphere"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let d = length(uv) / p.size;
    var c = vec3<f32>(step(0.996, hash12(floor(in.uv * sys.size / 2.0))));
    let sun = normalize(vec3<f32>(-0.8, -0.3, 0.6));
    if (d < 1.0) {
        let n = vec3<f32>(uv / p.size, sqrt(1.0 - d * d));
        // Longitude turns with time; latitude bands the clouds.
        let lon = atan2(n.x, n.z) + sys.time * p.spin * 6.2831853;
        let lat = asin(clamp(-n.y, -1.0, 1.0));
        let st = vec2<f32>(lon * 2.0, lat * 4.0);
        let ground = fbm(st, 6);
        let clouds = smoothstep(0.45, 0.8, fbm(st * vec2<f32>(1.0, 3.0) + vec2<f32>(sys.time * 0.05, 0.0), 5));
        var surface = p.land.rgb * (0.5 + ground);
        surface = mix(surface, p.cloud.rgb, clouds);
        let light = max(dot(n, sun), 0.0);
        c = surface * (0.03 + light);
        let rim = pow(1.0 - n.z, 3.0);
        c = c + p.atmosphere.rgb * rim * (0.2 + light);
    } else {
        // A glow just outside the limb.
        c = c + p.atmosphere.rgb * exp(-(d - 1.0) * 30.0) * 0.4;
    }
    return vec4<f32>(c, 1.0);
}
