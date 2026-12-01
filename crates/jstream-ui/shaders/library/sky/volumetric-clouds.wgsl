// @name Clouds
//
// A raymarched cloud layer drifting overhead, lit by the sun. One of the heavier
// shaders: on a laptop GPU keep it at 1280x720 or below.
//
// @size 640x360
// Up to 64 steps of 4-octave 3D value noise a pixel, with a 2-octave sample toward the
// sun for the light.
fn h3(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.3183099 + 0.1);
    q *= 17.0;
    return fract(q.x * q.y * q.z * (q.x + q.y + q.z));
}
fn n3(x: vec3<f32>) -> f32 {
    let i = floor(x); let f = fract(x); let u = f * f * (3.0 - 2.0 * f);
    return mix(mix(mix(h3(i + vec3<f32>(0, 0, 0)), h3(i + vec3<f32>(1, 0, 0)), u.x),
                   mix(h3(i + vec3<f32>(0, 1, 0)), h3(i + vec3<f32>(1, 1, 0)), u.x), u.y),
               mix(mix(h3(i + vec3<f32>(0, 0, 1)), h3(i + vec3<f32>(1, 0, 1)), u.x),
                   mix(h3(i + vec3<f32>(0, 1, 1)), h3(i + vec3<f32>(1, 1, 1)), u.x), u.y), u.z);
}
fn density_of(p: vec3<f32>, octaves: i32) -> f32 {
    var q = p - vec3<f32>(0.0, 0.1, 1.0) * sys.time;
    var f = 0.0; var a = 0.5;
    for (var i = 0; i < octaves; i++) { f += a * n3(q); q = q * 2.02; a *= 0.5; }
    return clamp(1.5 - p.y - 2.0 + 1.75 * f, 0.0, 1.0);
}
fn density(p: vec3<f32>) -> f32 { return density_of(p, 4); }
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, 0.5 - in.uv.y);
    let ro = vec3<f32>(0.0, 1.0, -3.0);
    let rd = normalize(vec3<f32>(uv.x, uv.y + 0.1, 1.0));
    let sun = normalize(vec3<f32>(-0.7, 0.4, 0.6));
    var sky = mix(vec3<f32>(0.6, 0.71, 0.75), vec3<f32>(0.2, 0.4, 0.8), clamp(rd.y * 2.0, 0.0, 1.0));
    sky += vec3<f32>(1.0, 0.6, 0.2) * pow(max(dot(rd, sun), 0.0), 8.0) * 0.5;
    var sum = vec4<f32>(0.0);
    var t = 0.1;
    for (var i = 0; i < 64; i++) {
        let pos = ro + t * rd;
        if (pos.y < -3.0 || pos.y > 2.0 || sum.a > 0.99) { break; }
        let den = density(pos);
        if (den > 0.01) {
            let dif = clamp((den - density_of(pos + 0.3 * sun, 2)) / 0.6, 0.0, 1.0);
            let lin = vec3<f32>(0.65, 0.65, 0.75) * 1.1 + 0.8 * vec3<f32>(1.0, 0.6, 0.3) * dif;
            var col = vec4<f32>(mix(vec3<f32>(1.0, 0.95, 0.8), vec3<f32>(0.25, 0.3, 0.35), den), den);
            col = vec4<f32>(col.rgb * lin * col.a * 0.4, col.a * 0.4);
            sum += col * (1.0 - sum.a);
        }
        t += max(0.08, 0.06 * t);
    }
    let c = sky * (1.0 - sum.a) + sum.rgb;
    return vec4<f32>(c, 1.0);
}
