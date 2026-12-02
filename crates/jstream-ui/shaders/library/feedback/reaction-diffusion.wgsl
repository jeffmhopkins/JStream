// @name Reaction diffusion
//
// Two simulated chemicals reacting and spreading (Gray-Scott), growing coral, spots and
// fingerprints in teal on black. Change Feed and Kill to change the pattern; it reseeds
// each time it is shown again.
//
// @size 960x540
// @feedback
// @param feed float 0.01..0.1 = 0.037 "Feed"
// @param kill float 0.04..0.075 = 0.06 "Kill"
// @param steps int 1..8 = 1 "Brush"

// The picture is the simulation's state: red is chemical B, green is 1 - A, so the
// background (all A, no B) is black; blue is free, and shows B again, softened.
fn state(px: vec2<i32>) -> vec2<f32> {
    let s = previous_texel(px);
    return vec2<f32>(1.0 - s.g, s.r);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.pos.xy);
    if (sys.frame < 2u) {
        let size = 4.0 + f32(p.steps) * 2.0;
        let seed = step(0.97, hash12(floor(in.pos.xy / size)));
        return vec4<f32>(seed, seed, seed, 1.0);
    }
    let c = state(px);
    var lap = -c;
    lap = lap + 0.2 * (state(px + vec2<i32>(1, 0)) + state(px - vec2<i32>(1, 0))
        + state(px + vec2<i32>(0, 1)) + state(px - vec2<i32>(0, 1)));
    lap = lap + 0.05 * (state(px + vec2<i32>(1, 1)) + state(px - vec2<i32>(1, 1))
        + state(px + vec2<i32>(1, -1)) + state(px - vec2<i32>(1, -1)));
    let a = c.x;
    let b = c.y;
    let abb = a * b * b;
    let na = clamp(a + (lap.x - abb + p.feed * (1.0 - a)), 0.0, 1.0);
    let nb = clamp(b + (0.5 * lap.y + abb - (p.kill + p.feed) * b), 0.0, 1.0);
    return vec4<f32>(nb, 1.0 - na, smoothstep(0.05, 0.35, nb) * 0.8, 1.0);
}
