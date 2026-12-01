// @name Oil paint
//
// A Kuwahara filter: each pixel takes the calmest of four neighbourhoods, flattening
// detail into brush strokes while keeping edges.
//
// @param radius int 1..8 = 4 "Brush (px)"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.0 / frame.in_size;
    let r = p.radius;
    var best = vec3<f32>(0.0);
    var best_var = 1e9;
    for (var q = 0; q < 4; q++) {
        let sx = select(-1, 1, (q & 1) == 1);
        let sy = select(-1, 1, (q & 2) == 2);
        var m = vec3<f32>(0.0);
        var m2 = vec3<f32>(0.0);
        var n = 0.0;
        for (var j = 0; j <= r; j++) {
            for (var i = 0; i <= r; i++) {
                let c = src(in.uv + vec2<f32>(f32(i * sx), f32(j * sy)) * px).rgb;
                m = m + c;
                m2 = m2 + c * c;
                n = n + 1.0;
            }
        }
        m = m / n;
        let v = m2 / n - m * m;
        let total = v.r + v.g + v.b;
        if (total < best_var) {
            best_var = total;
            best = m;
        }
    }
    return vec4<f32>(best, src(in.uv).a);
}
