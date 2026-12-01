// @name Bar steps
//
// A step sequencer's grid lighting across each bar: sixteen steps in four rows, the
// current step bright and the ones before it fading, with a new pattern every bar.
// Follows a DAW's clock or a MIDI clock, else its own tempo.
//
// @size 1280x720
// @param tempo float 40..240 = 120 "Tempo with no clock"
// @param density float 0..1 = 0.45 "Pattern density"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let clocked = sys.bpm > 0.0;
    let beat = select(sys.time * p.tempo / 60.0, sys.beat, clocked);
    let bar = select(floor(beat / 4.0), sys.bar, clocked);
    let phase = select(fract(beat / 4.0), sys.bar_phase, clocked);
    // The grid: 16 columns, 4 rows, with a margin.
    let g = (in.uv - vec2<f32>(0.06, 0.2)) / vec2<f32>(0.88, 0.6);
    var c = vec3<f32>(0.02, 0.02, 0.03);
    if (all(g >= vec2<f32>(0.0)) && all(g < vec2<f32>(1.0))) {
        let cell = floor(g * vec2<f32>(16.0, 4.0));
        let inside = fract(g * vec2<f32>(16.0, 4.0));
        let pad = step(vec2<f32>(0.1), inside) * step(inside, vec2<f32>(0.9));
        let box = pad.x * pad.y;
        let now = floor(phase * 16.0);
        // Steps since this column played, this bar.
        let ago = now - cell.x;
        let on = step(hash12(vec2<f32>(cell.x + cell.y * 17.0, bar)), p.density)
            + select(0.0, 1.0, cell.y == 0.0 && fract(cell.x / 4.0) == 0.0);
        let hue = 0.5 + 0.5 * cos(6.2831 * (cell.y * 0.18 + vec3<f32>(0.0, 0.33, 0.67)));
        let glow = select(0.0, exp(-ago * 0.6), ago >= 0.0);
        let lit = min(on, 1.0) * (0.25 + 0.75 * glow);
        let column = select(0.0, 0.12, ago == 0.0);
        c = mix(c, hue * lit + vec3<f32>(column) + vec3<f32>(0.06), box);
    }
    return vec4<f32>(c, 1.0);
}
