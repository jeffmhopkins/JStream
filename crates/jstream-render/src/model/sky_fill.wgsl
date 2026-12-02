// A scene's sky backdrop drawn inside its shared pass (#1989), rather than composited
// under the scene layer and copied into every sample first: one triangle over the whole
// target at the far plane, tested against the opaque models' depth, so it is shaded only
// where none covers a sample. The scene depth is reversed and cleared to 0, so a
// fragment at 0 passes `GreaterEqual` only where nothing nearer was drawn.

@group(0) @binding(0) var sky: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// The sky layer is premultiplied linear light, the target's own encoding, and the size
// of the target: each fragment reads its own texel.
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(sky, vec2<i32>(at.xy), 0);
}
