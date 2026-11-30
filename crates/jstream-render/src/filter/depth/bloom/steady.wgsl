// Depth bloom's steadying (`steady` above 0): the blurred glow this frame (the input)
// against the glow shown the frame before (`aux`, the same size). Where the glow grows
// it rises only `rise` of the way, so a glint that lights for one frame adds only part
// of its glow, while glow that stays builds to its full light within a few frames;
// where it falls it takes this frame's at once, so nothing trails behind what moves.
// Alpha is this frame's (the texel's distance, which nothing after reads).

struct Params {
    rise: f32,
}

@group(0) @binding(4) var<uniform> p: Params;

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.pos.xy);
    let now = texel(px);
    let before = textureLoad(aux_tex, min(px, vec2<i32>(frame.aux_size) - 1), 0).rgb;
    let up = before + (now.rgb - before) * p.rise;
    return vec4<f32>(select(now.rgb, up, now.rgb > before), now.a);
}
