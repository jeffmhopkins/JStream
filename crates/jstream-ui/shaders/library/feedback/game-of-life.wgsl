// @name Game of Life
//
// Conway's cellular automaton on a grid of big cells: live cells bright, dying ones
// leaving a fading teal afterglow. It starts again from a random soup every 40 seconds.
//
// @size 960x540
// @feedback
// @param cell int 2..16 = 6 "Cell size (px)"
// @param every int 1..30 = 4 "Frames a step"

// Red holds each cell's state (1 alive, 0 dead), read from its top-left pixel; green
// and blue hold the afterglow.
fn alive(cell: vec2<i32>, cells: vec2<i32>) -> f32 {
    let c = (cell + cells) % cells;
    return step(0.5, previous_texel(c * p.cell).r);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let cells = max(vec2<i32>(sys.size) / p.cell, vec2<i32>(1));
    let cell = vec2<i32>(in.pos.xy) / p.cell;
    let prev = previous_texel(vec2<i32>(in.pos.xy));
    let epoch = floor(sys.time / 40.0);
    let fresh = sys.frame < 2u || floor(max(sys.time - 0.05, 0.0) / 40.0) != epoch;
    var state = alive(cell, cells);
    if (fresh) {
        state = step(0.7, hash12(vec2<f32>(cell) + epoch * 13.1));
    } else if (sys.frame % u32(p.every) == 0u) {
        var n = 0.0;
        for (var j = -1; j <= 1; j++) {
            for (var i = -1; i <= 1; i++) {
                if (i != 0 || j != 0) {
                    n = n + alive(cell + vec2<i32>(i, j), cells);
                }
            }
        }
        let lives = select(n == 3.0, n == 2.0 || n == 3.0, state > 0.5);
        state = select(0.0, 1.0, lives);
    }
    let glow = max(prev.g * 0.95, state * 0.9);
    return vec4<f32>(state, glow, max(glow, state), 1.0);
}
