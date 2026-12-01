// @name Spectrogram
//
// A scrolling picture of the sound: time runs right to left, pitch bottom to top, and
// loudness glows from blue through orange to white. Hears the program mix unless you
// pick a bus or a source.
//
// @audio
// @feedback
// @param speed int 1..8 = 2 "Scroll (px a frame)"
// @param gain float 0.2..4 = 1.2 "Gain"

fn heat(t: f32) -> vec3<f32> {
    let x = clamp(t, 0.0, 1.0);
    return vec3<f32>(smoothstep(0.3, 0.7, x), smoothstep(0.55, 0.95, x), smoothstep(0.0, 0.3, x) - smoothstep(0.5, 0.8, x) + smoothstep(0.9, 1.0, x));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.pos.xy);
    let w = i32(sys.size.x);
    if (px.x < w - p.speed) {
        return previous_texel(px + vec2<i32>(p.speed, 0));
    }
    let band = i32((1.0 - in.uv.y) * 63.0);
    let v = audio_band(band) * p.gain;
    return vec4<f32>(srgb_to_linear(heat(v)), 1.0);
}
