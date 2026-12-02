// @name Grid
//
// A framing grid: thirds, a centre cross, safe-area boxes and a fine grid, over a
// colour or over nothing, to line things up on the canvas.
//
// @param cells int 2..64 = 16 "Fine cells across"
// @param thirds bool = true "Thirds"
// @param safe bool = true "Safe areas"
// @param line color = #ffffffff "Line"
// @param background color = #00000000 "Background"

fn line_at(v: f32, at: f32, px: f32) -> f32 {
    return 1.0 - smoothstep(0.0, px, abs(v - at));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.5 / sys.size;
    var a = 0.0;
    let fine = in.uv * vec2<f32>(f32(p.cells), f32(p.cells) * sys.size.y / sys.size.x);
    let fd = abs(fract(fine + 0.5) - 0.5) / (vec2<f32>(f32(p.cells), f32(p.cells) * sys.size.y / sys.size.x) * px);
    a = max(a, (1.0 - clamp(min(fd.x, fd.y), 0.0, 1.0)) * 0.25);
    if (p.thirds == 1u) {
        a = max(a, line_at(in.uv.x, 1.0 / 3.0, px.x) * 0.8);
        a = max(a, line_at(in.uv.x, 2.0 / 3.0, px.x) * 0.8);
        a = max(a, line_at(in.uv.y, 1.0 / 3.0, px.y) * 0.8);
        a = max(a, line_at(in.uv.y, 2.0 / 3.0, px.y) * 0.8);
    }
    // A centre cross.
    let mark = (line_at(in.uv.x, 0.5, px.x) * step(abs(in.uv.y - 0.5), 0.03))
        + (line_at(in.uv.y, 0.5, px.y) * step(abs(in.uv.x - 0.5), 0.03 * sys.size.y / sys.size.x));
    a = max(a, min(mark, 1.0));
    if (p.safe == 1u) {
        // Action safe (93%) and title safe (90%).
        for (var k = 0; k < 2; k++) {
            let m = select(0.05, 0.035, k == 0);
            let inside = step(m, in.uv.x) * step(in.uv.x, 1.0 - m) * step(m, in.uv.y) * step(in.uv.y, 1.0 - m);
            let edge = max(max(line_at(in.uv.x, m, px.x), line_at(in.uv.x, 1.0 - m, px.x)), max(line_at(in.uv.y, m, px.y), line_at(in.uv.y, 1.0 - m, px.y)));
            a = max(a, edge * inside * 0.6);
        }
    }
    let la = a * p.line.a;
    let bg = p.background.rgb * p.background.a;
    return vec4<f32>(p.line.rgb * la + bg * (1.0 - la), la + p.background.a * (1.0 - la));
}
