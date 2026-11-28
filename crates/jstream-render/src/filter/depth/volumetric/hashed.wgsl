// The volumetric fog's noise (`march.wgsl` before it): value noise hashed at the eight
// corners of the lattice cell around a point, each corner's hash built from the cell's
// shared products rather than from scratch.

const NOISE_PRIMES: vec3<u32> = vec3<u32>(73856093u, 19349663u, 83492791u);

// The hash of four corners, finished: 0 to 1.
fn lattice4(h: vec4<u32>) -> vec4<f32> {
    var x = (h ^ (h >> vec4<u32>(13u))) * 1274126177u;
    x = x ^ (x >> vec4<u32>(16u));
    return vec4<f32>(x & vec4<u32>(65535u)) / 65535.0;
}

// Value noise, 0 to 1, repeating every 256 features. A corner (i, j, k) hashes
// i * 73856093 ^ j * 19349663 ^ k * 83492791 (each wrapped to 256): the six products are
// taken once, and the four corners of each z face hashed together.
fn fog_noise(x: vec3<f32>) -> f32 {
    let cell = floor(x);
    let f = x - cell;
    let u = f * f * (3.0 - 2.0 * f);
    let i = vec3<i32>(cell);
    let lo = vec3<u32>(i & vec3<i32>(255)) * NOISE_PRIMES;
    let hi = vec3<u32>((i + vec3<i32>(1)) & vec3<i32>(255)) * NOISE_PRIMES;
    let xy = vec4<u32>(lo.x ^ lo.y, hi.x ^ lo.y, lo.x ^ hi.y, hi.x ^ hi.y);
    let near = lattice4(xy ^ vec4<u32>(lo.z));
    let far = lattice4(xy ^ vec4<u32>(hi.z));
    let face = mix(near, far, u.z);
    let row = mix(face.xz, face.yw, u.x);
    return mix(row.x, row.y, u.y);
}
