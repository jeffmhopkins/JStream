// @name Spectrum bars
//
// The classic equaliser: bars rising with each band of the sound, shading from one
// colour to another as they climb. Hears the program mix unless you pick a bus or a
// source.
//
// @audio
// @param bars int 8..64 = 32 "Bars"
// @param gap float 0..0.8 = 0.25 "Gap"
// @param gain float 0.2..4 = 1 "Gain"
// @param low color = #3a86ffff "Low colour"
// @param high color = #ff006eff "High colour"
// @param mirror bool = false "Mirror from the middle"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    var x = in.uv.x;
    var y = 1.0 - in.uv.y;
    if (p.mirror == 1u) {
        y = abs(in.uv.y - 0.5) * 2.0;
    }
    let n = f32(p.bars);
    let bar = floor(x * n);
    let f = fract(x * n);
    // Bands are spread so low frequencies get as many bars as high ones.
    let band = i32(pow(bar / n, 1.6) * 63.0);
    let v = clamp(audio_band(band) * p.gain, 0.0, 1.0);
    let in_bar = step(p.gap * 0.5, f) * step(f, 1.0 - p.gap * 0.5);
    let lit = step(y, v) * in_bar;
    let c = mix(p.low.rgb, p.high.rgb, y);
    let a = lit;
    return vec4<f32>(c * a, a);
}
