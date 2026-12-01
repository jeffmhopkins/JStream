// @name Raymarched SDF
//
// A raymarched still life: a box, a torus and a blob melting together on a floor, with
// soft shadows and a turning camera.
//
// @size 640x360
// @param steps int 16..256 = 128 "Steps"
// @param shadows bool = true "Soft shadows"
struct Hit { d: f32, mat: i32 }

fn sd_box(p: vec3<f32>, b: vec3<f32>) -> f32 {
    let q = abs(p) - b;
    return length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0);
}
fn sd_torus(p: vec3<f32>, t: vec2<f32>) -> f32 {
    let q = vec2<f32>(length(p.xz) - t.x, p.y);
    return length(q) - t.y;
}
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}
fn rot_y(a: f32) -> mat3x3<f32> {
    let c = cos(a); let s = sin(a);
    return mat3x3<f32>(vec3<f32>(c, 0.0, -s), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(s, 0.0, c));
}
fn map(p: vec3<f32>) -> Hit {
    let t = sys.time;
    var h = Hit(p.y + 1.0, 0);
    let q = rot_y(t * 0.7) * (p - vec3<f32>(0.0, 0.2, 0.0));
    let blob = smin(length(p - vec3<f32>(sin(t) * 1.2, 0.3 + 0.3 * sin(t * 2.0), 0.0)) - 0.55,
                    sd_torus(q, vec2<f32>(0.9, 0.22)), 0.35);
    if (blob < h.d) { h = Hit(blob, 1); }
    // repeated boxes
    var r = p - vec3<f32>(0.0, -0.7, 0.0);
    r = vec3<f32>(r.x - 2.0 * round(r.x / 2.0), r.y, r.z - 2.0 * round(r.z / 2.0));
    let b = sd_box(r, vec3<f32>(0.25, 0.3, 0.25)) - 0.05;
    if (b < h.d && length(p.xz) > 2.5) { h = Hit(b, 2); }
    return h;
}
fn normal(p: vec3<f32>) -> vec3<f32> {
    let e = vec2<f32>(0.001, 0.0);
    return normalize(vec3<f32>(
        map(p + e.xyy).d - map(p - e.xyy).d,
        map(p + e.yxy).d - map(p - e.yxy).d,
        map(p + e.yyx).d - map(p - e.yyx).d));
}
fn soft_shadow(ro: vec3<f32>, rd: vec3<f32>) -> f32 {
    var res = 1.0;
    var t = 0.02;
    for (var i = 0; i < 48; i++) {
        let h = map(ro + rd * t).d;
        res = min(res, 10.0 * h / t);
        t += clamp(h, 0.02, 0.25);
        if (res < 0.001 || t > 8.0) { break; }
    }
    return clamp(res, 0.0, 1.0);
}
fn ao(p: vec3<f32>, n: vec3<f32>) -> f32 {
    var occ = 0.0;
    var sca = 1.0;
    for (var i = 0; i < 5; i++) {
        let h = 0.01 + 0.12 * f32(i) / 4.0;
        occ += (h - map(p + h * n).d) * sca;
        sca *= 0.95;
    }
    return clamp(1.0 - 3.0 * occ, 0.0, 1.0);
}
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, 0.5 - in.uv.y);
    let an = 0.3 * sys.time;
    let ro = vec3<f32>(4.0 * sin(an), 1.6, 4.0 * cos(an));
    let ta = vec3<f32>(0.0, 0.0, 0.0);
    let ww = normalize(ta - ro);
    let uu = normalize(cross(ww, vec3<f32>(0.0, 1.0, 0.0)));
    let vv = cross(uu, ww);
    let rd = normalize(uv.x * uu + uv.y * vv + 1.6 * ww);
    var t = 0.0;
    var hit = Hit(1e9, -1);
    for (var i = 0; i < p.steps; i++) {
        let h = map(ro + rd * t);
        if (h.d < 0.0005 * t) { hit = h; break; }
        t += h.d;
        if (t > 30.0) { break; }
    }
    var col = mix(vec3<f32>(0.5, 0.7, 1.0), vec3<f32>(0.1, 0.2, 0.45), clamp(uv.y + 0.5, 0.0, 1.0));
    if (hit.mat >= 0) {
        let pos = ro + rd * t;
        let n = normal(pos);
        let light = normalize(vec3<f32>(0.6, 0.8, -0.4));
        var albedo = vec3<f32>(0.0);
        switch hit.mat {
            case 0: { let c = floor(pos.x) + floor(pos.z); albedo = mix(vec3<f32>(0.2), vec3<f32>(0.6), abs(c % 2.0)); }
            case 1: { albedo = vec3<f32>(0.9, 0.3, 0.15); }
            default: { albedo = vec3<f32>(0.2, 0.6, 0.9); }
        }
        var sh = 1.0;
        if (p.shadows == 1u) { sh = soft_shadow(pos + n * 0.01, light); }
        let dif = clamp(dot(n, light), 0.0, 1.0) * sh;
        let spe = pow(clamp(dot(reflect(rd, n), light), 0.0, 1.0), 32.0) * sh;
        let amb = (0.5 + 0.5 * n.y) * ao(pos, n);
        col = albedo * (dif * vec3<f32>(1.2, 1.1, 0.95) + amb * vec3<f32>(0.15, 0.2, 0.3)) + spe * 0.5;
        col = mix(col, vec3<f32>(0.5, 0.7, 1.0), 1.0 - exp(-0.004 * t * t));
    }
    // already linear light
    return vec4<f32>(col, 1.0);
}
