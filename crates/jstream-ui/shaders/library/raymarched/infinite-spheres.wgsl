// @name Infinite spheres
//
// Flying through an endless lattice of shiny spheres, fogged into the distance.
//
// @size 1280x720
// @param speed float 0..4 = 1 "Speed"
// @param color color = #ff4d6dff "Colour"
// @param fog color = #0b0c2aff "Fog"

fn map(p: vec3<f32>) -> f32 {
    let q = p - 2.0 * round(p / 2.0);
    return length(q) - 0.35;
}

fn normal_at(p: vec3<f32>) -> vec3<f32> {
    let e = vec2<f32>(0.001, 0.0);
    return normalize(vec3<f32>(
        map(p + e.xyy) - map(p - e.xyy),
        map(p + e.yxy) - map(p - e.yxy),
        map(p + e.yyx) - map(p - e.yyx),
    ));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, 0.5 - in.uv.y);
    let t = sys.time * p.speed;
    let ro = vec3<f32>(1.0 + sin(t * 0.3) * 0.5, 1.0 + cos(t * 0.2) * 0.5, t);
    let a = t * 0.1;
    var rd = normalize(vec3<f32>(uv, 1.2));
    rd = vec3<f32>(rd.x * cos(a) - rd.y * sin(a), rd.x * sin(a) + rd.y * cos(a), rd.z);
    var d = 0.0;
    var hit = false;
    for (var i = 0; i < 96; i++) {
        let h = map(ro + rd * d);
        if (h < 0.001) {
            hit = true;
            break;
        }
        d = d + h;
        if (d > 40.0) {
            break;
        }
    }
    var c = p.fog.rgb;
    if (hit) {
        let pos = ro + rd * d;
        let n = normal_at(pos);
        let l = normalize(vec3<f32>(0.5, 0.8, -0.3));
        let diff = max(dot(n, l), 0.0);
        let spec = pow(max(dot(reflect(rd, n), l), 0.0), 32.0);
        let lit = p.color.rgb * (0.15 + diff) + vec3<f32>(spec);
        c = mix(lit, p.fog.rgb, 1.0 - exp(-d * 0.08));
    }
    return vec4<f32>(c, 1.0);
}
