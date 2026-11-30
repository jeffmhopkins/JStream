// The volumetric fog's noise (`march.wgsl` before it), read from the lattice
// `bake.wgsl` baked: one linear read a call instead of eight hashes.

@group(0) @binding(8) var noise_tex: texture_2d<f32>;

// Value noise, 0 to 1, repeating every 64 features: the lattice around `x` blended by a
// smoothstep each way. The read lands between the four texels of x and y at the
// smoothstep's offset, so the sampler's linear blend is the smoothstep's blend; red and
// green are the two slices of z, blended here.
fn fog_noise(x: vec3<f32>) -> f32 {
    let i = floor(x);
    let f = x - i;
    let u = f * f * (3.0 - 2.0 * f);
    let c = vec3<i32>(i) & vec3<i32>(63);
    let tile = vec2<i32>(c.z & 7, c.z >> 3u);
    let texel = vec2<f32>(tile * 65 + c.xy) + vec2<f32>(0.5) + u.xy;
    // A level-0 read, never an implicit-derivative one: see `reaches`.
    let s = textureSampleLevel(noise_tex, lin, texel / 520.0, 0.0);
    return mix(s.r, s.g, u.z);
}
