// @name Mandelbrot zoom
//
// An endless dive into the Mandelbrot set's edge, smoothly coloured. Single precision
// limits the depth, so the zoom loops back out.
//
// @param speed float 0..1 = 0.15 "Zoom speed"
// @param iterations int 32..512 = 200 "Iterations"
// @param palette float 0..1 = 0.1 "Palette shift"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    // Zoom in and back out over about 16 doublings.
    let z = 0.5 - 0.5 * cos(sys.time * p.speed * 0.4);
    let zoom = exp2(-z * 16.0) * 2.5;
    let center = vec2<f32>(-0.743643887, 0.131825904);
    let c = center + vec2<f32>(uv.x, -uv.y) * zoom;
    var w = vec2<f32>(0.0);
    var i = 0;
    for (; i < p.iterations; i++) {
        w = vec2<f32>(w.x * w.x - w.y * w.y, 2.0 * w.x * w.y) + c;
        if (dot(w, w) > 256.0) {
            break;
        }
    }
    if (i >= p.iterations) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let smooth_i = f32(i) - log2(log2(dot(w, w))) + 4.0;
    let col = 0.5 + 0.5 * cos(6.2831853 * (smooth_i * 0.02 + p.palette + vec3<f32>(0.0, 0.1, 0.2)));
    return vec4<f32>(srgb_to_linear(col), 1.0);
}
