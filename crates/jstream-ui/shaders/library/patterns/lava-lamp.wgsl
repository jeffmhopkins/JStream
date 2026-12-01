// @name Lava lamp
//
// Soft blobs rising, merging and splitting: metaballs in warm colours.
//
// @param blobs int 3..16 = 9 "Blobs"
// @param speed float 0..2 = 0.4 "Speed"
// @param hot color = #ff7b00ff "Blob colour"
// @param cool color = #3a0ca3ff "Background"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = in.uv * vec2<f32>(aspect, 1.0);
    let t = sys.time * p.speed;
    var field = 0.0;
    for (var i = 0; i < p.blobs; i++) {
        let fi = f32(i);
        let h = hash22(vec2<f32>(fi, 7.0));
        let c = vec2<f32>(
            (0.15 + 0.7 * h.x) * aspect + 0.1 * sin(t * (0.5 + h.y) + fi),
            1.1 - fract(t * (0.05 + 0.08 * h.y) + h.x) * 1.2,
        );
        let r = 0.08 + 0.06 * h.y;
        field = field + r * r / max(dot(uv - c, uv - c), 1e-4);
    }
    let m = smoothstep(0.9, 1.1, field);
    let rim = smoothstep(1.6, 1.0, field) * m;
    let c = mix(p.cool.rgb * (0.6 + 0.4 * in.uv.y), p.hot.rgb * (1.0 + rim), m);
    return vec4<f32>(c, 1.0);
}
