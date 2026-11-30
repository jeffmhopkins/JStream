// What a shared scene pass draws over (a sky), copied into every sample of its
// multisampled colour before the models are drawn (ADR-0264): the resolve then averages
// the same value back wherever no model covers a sample, so the picture outside the
// models is unchanged.

@group(0) @binding(0) var under: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(under, vec2<i32>(at.xy), 0);
}
