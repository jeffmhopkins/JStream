// The volumetric fog's noise lattice: a value from 0 to 1 at each integer point, repeating
// every 64 points each way. `bake.wgsl` lays it out once into a texture for `noise.wgsl`
// to read; the march never hashes.

fn lattice(c: vec3<i32>) -> f32 {
    let w = vec3<u32>(c & vec3<i32>(63));
    var h = w.x * 73856093u ^ w.y * 19349663u ^ w.z * 83492791u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h & 65535u) / 65535.0;
}
