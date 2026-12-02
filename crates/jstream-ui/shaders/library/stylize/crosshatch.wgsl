// @name Crosshatch
//
// A pen drawing: diagonal hatching that thickens in layers as the picture darkens.
//
// @param spacing float 3..24 = 8 "Line spacing (px)"
// @param ink color = #1a1a2eff "Ink"
// @param paper color = #fbf7eeff "Paper"

fn lines(px: vec2<f32>, dir: vec2<f32>, spacing: f32) -> f32 {
    let d = fract(dot(px, dir) / spacing);
    return 1.0 - smoothstep(0.0, 0.25, abs(d - 0.5) - 0.2);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = in.uv * frame.in_size;
    let y = luma(linear_to_srgb(max(unpremul(src(in.uv)).rgb, vec3<f32>(0.0))));
    var ink = 0.0;
    if (y < 0.8) { ink = max(ink, lines(px, vec2<f32>(0.707, 0.707), p.spacing)); }
    if (y < 0.6) { ink = max(ink, lines(px, vec2<f32>(0.707, -0.707), p.spacing)); }
    if (y < 0.4) { ink = max(ink, lines(px, vec2<f32>(1.0, 0.0), p.spacing * 0.7)); }
    if (y < 0.2) { ink = max(ink, lines(px, vec2<f32>(0.0, 1.0), p.spacing * 0.7)); }
    return vec4<f32>(mix(p.paper.rgb, p.ink.rgb, ink), 1.0);
}
