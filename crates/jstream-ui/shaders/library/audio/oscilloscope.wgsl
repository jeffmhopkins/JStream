// @name Oscilloscope
//
// The sound's waveform traced as a glowing green line on a scope's grid. Hears the
// program mix unless you pick a bus or a source.
//
// @audio
// @param gain float 0.2..4 = 1 "Gain"
// @param thickness float 0.001..0.02 = 0.004 "Line"
// @param color color = #39ff14ff "Trace"
// @param grid bool = true "Grid"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let x = in.uv.x * 63.0;
    let i = i32(floor(x));
    let w = mix(audio_wave(i), audio_wave(min(i + 1, 63)), fract(x));
    let y = 0.5 - w * 0.4 * p.gain;
    let d = abs(in.uv.y - y);
    let line = smoothstep(p.thickness, 0.0, d) + 0.3 * smoothstep(p.thickness * 8.0, 0.0, d);
    var c = p.color.rgb * line;
    if (p.grid == 1u) {
        let g = abs(fract(in.uv * vec2<f32>(10.0, 8.0) + 0.5) - 0.5) / fwidth(in.uv * vec2<f32>(10.0, 8.0));
        c = c + vec3<f32>(0.02, 0.05, 0.02) * (1.0 - clamp(min(g.x, g.y), 0.0, 1.0));
    }
    return vec4<f32>(c, 1.0);
}
