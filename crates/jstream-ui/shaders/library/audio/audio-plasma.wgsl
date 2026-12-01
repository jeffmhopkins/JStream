// @name Audio plasma
//
// Plasma whose flow quickens with the level and whose colours flash on each beat.
// Hears the program mix unless you pick a bus or a source.
//
// @audio
// @param scale float 1..20 = 5 "Scale"
// @param reactivity float 0..3 = 1 "Reactivity"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * p.scale;
    let bass = (audio_band(1) + audio_band(2) + audio_band(4)) / 3.0;
    let t = sys.time * (0.5 + sys.level * 2.0 * p.reactivity);
    var v = sin(uv.x + t) + sin(uv.y * 0.7 - t) + sin(length(uv) * (1.0 + bass * p.reactivity * 2.0) - t * 1.5);
    v = v / 3.0;
    let flash = sys.onset * p.reactivity;
    let col = 0.5 + 0.5 * cos(6.2831853 * (v * 0.6 + flash * 0.3 + vec3<f32>(0.0, 0.33, 0.67)));
    return vec4<f32>(srgb_to_linear(col) * (0.6 + bass * p.reactivity), 1.0);
}
