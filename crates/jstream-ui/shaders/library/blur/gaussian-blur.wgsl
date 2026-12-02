// @name Soft blur
//
// A smooth blur in one pass: a spiral of samples weighted as a Gaussian. Larger radii
// take more samples, so keep Quality modest on big pictures.
//
// @param radius float 0..64 = 8 "Radius (px)"
// @param quality int 8..96 = 48 "Quality (samples)"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.0 / frame.in_size;
    var sum = src(in.uv);
    var weight = 1.0;
    let n = p.quality;
    // The golden angle spreads the samples evenly over the disc.
    let golden = 2.39996323;
    for (var i = 1; i <= n; i++) {
        let f = f32(i) / f32(n);
        let r = sqrt(f) * p.radius;
        let a = f32(i) * golden;
        let w = exp(-2.0 * f);
        sum = sum + src(in.uv + vec2<f32>(cos(a), sin(a)) * r * px) * w;
        weight = weight + w;
    }
    return sum / weight;
}
