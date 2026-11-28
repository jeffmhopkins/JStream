// Tests only: the volumetric fog's noise hashed at every call, as it was before the
// lattice was baked (`march.wgsl` before it), at the lattice's period of 64 features
// (it was 256: the same hash, so the same values from 0 to 63). The pictures drawn
// with `noise.wgsl` are checked against this.

fn hash3(c: vec3<i32>) -> f32 {
    let w = vec3<u32>(c & vec3<i32>(255));
    var h = w.x * 73856093u ^ w.y * 19349663u ^ w.z * 83492791u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h & 65535u) / 65535.0;
}

fn fog_noise(x: vec3<f32>) -> f32 {
    let i = vec3<i32>(floor(x));
    let f = fract(x);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(hash3(i), hash3(i + vec3<i32>(1, 0, 0)), u.x);
    let b = mix(hash3(i + vec3<i32>(0, 1, 0)), hash3(i + vec3<i32>(1, 1, 0)), u.x);
    let c = mix(hash3(i + vec3<i32>(0, 0, 1)), hash3(i + vec3<i32>(1, 0, 1)), u.x);
    let d = mix(hash3(i + vec3<i32>(0, 1, 1)), hash3(i + vec3<i32>(1, 1, 1)), u.x);
    return mix(mix(a, b, u.y), mix(c, d, u.y), u.z);
}
