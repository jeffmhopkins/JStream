// @name Pixelate
//
// Big square pixels, each the average colour beneath it: for privacy or 8-bit charm.
//
// @param size float 2..128 = 16 "Pixel size (px)"
// @param gap float 0..0.5 = 0 "Gap"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let cells = frame.in_size / p.size;
    let cell = floor(in.uv * cells);
    let f = fract(in.uv * cells);
    // Four samples inside the cell average it.
    var c = vec4<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let o = vec2<f32>(f32(i % 2), f32(i / 2)) * 0.5 + 0.25;
        c = c + src((cell + o) / cells);
    }
    c = c * 0.25;
    let edge = step(vec2<f32>(p.gap * 0.5), f) * step(f, vec2<f32>(1.0 - p.gap * 0.5));
    return c * edge.x * edge.y;
}
