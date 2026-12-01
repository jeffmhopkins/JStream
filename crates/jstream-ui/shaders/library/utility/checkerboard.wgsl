// @name Checkerboard
//
// A scrolling checkerboard in two colours: a test backdrop or a retro floor.
//
// @param squares float 2..64 = 16 "Squares across"
// @param speed float -1..1 = 0.05 "Scroll"
// @param color_a color = #ffffffff "Colour 1"
// @param color_b color = #c8c8c8ff "Colour 2"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = in.uv * vec2<f32>(p.squares, p.squares / aspect) + sys.time * p.speed * p.squares;
    let cell = floor(uv);
    let even = (i32(cell.x) + i32(cell.y)) % 2 == 0;
    let c = select(p.color_b, p.color_a, even);
    return vec4<f32>(c.rgb * c.a, c.a);
}
