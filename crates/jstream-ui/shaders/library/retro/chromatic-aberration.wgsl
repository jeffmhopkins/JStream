// @name Chromatic aberration
//
// A cheap lens's colour fringes: red and blue pulled apart toward the edges.
//
// @param amount float 0..0.03 = 0.006 "Amount"
// @param radial bool = true "Grow toward the edges"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = in.uv - 0.5;
    var off = d * p.amount * 2.0;
    if (p.radial == 0u) {
        off = vec2<f32>(p.amount, 0.0);
    }
    let r = src(in.uv + off);
    let g = src(in.uv);
    let b = src(in.uv - off);
    return vec4<f32>(r.r, g.g, b.b, max(max(r.a, g.a), b.a));
}
