// @name Julia set
//
// A Julia set whose constant circles slowly, so the fractal melts between shapes.
//
// @param speed float 0..1 = 0.1 "Speed"
// @param iterations int 32..256 = 128 "Iterations"
// @param zoom float 0.5..4 = 1.2 "Zoom"
// @param color color = #ffb703ff "Colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * 3.0 / p.zoom;
    let a = sys.time * p.speed;
    let k = vec2<f32>(0.7885 * cos(a), 0.7885 * sin(a));
    var w = uv;
    var i = 0;
    for (; i < p.iterations; i++) {
        w = vec2<f32>(w.x * w.x - w.y * w.y, 2.0 * w.x * w.y) + k;
        if (dot(w, w) > 16.0) {
            break;
        }
    }
    if (i >= p.iterations) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // Smooth escape count, banded into the colour and its complement.
    let s = f32(i) - log2(log2(dot(w, w))) + 4.0;
    let band = 0.5 + 0.5 * cos(s * 0.35);
    let col = mix(p.color.rgb, vec3<f32>(0.05, 0.1, 0.4), band) * (1.0 - exp(-s * 0.15));
    return vec4<f32>(col, 1.0);
}
