// @name Beat pulse
//
// A disc that swells on every beat, the bar's beats as dots beneath it and a ring that
// fills as the bar goes by. Follows a DAW's clock or a MIDI clock, else its own tempo.
//
// @size 1280x720
// @param color color = #ff3d7fff "Colour"
// @param ring color = #4cc9f0ff "Ring"
// @param tempo float 40..240 = 120 "Tempo with no clock"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let clocked = sys.bpm > 0.0;
    let beat = select(sys.time * p.tempo / 60.0, sys.beat, clocked);
    let bar_phase = select(fract(beat / 4.0), sys.bar_phase, clocked);
    let since = fract(beat);
    let r = length(uv);
    let pulse = exp(-since * 5.0);
    // The disc.
    let radius = 0.13 + 0.06 * pulse;
    let disc = smoothstep(radius + 0.004, radius - 0.004, r);
    let halo = exp(-max(r - radius, 0.0) * 18.0) * (0.25 + 0.6 * pulse);
    var c = p.color.rgb * (disc * (0.6 + 0.4 * pulse) + halo * (1.0 - disc));
    // The bar: a ring filling clockwise from the top.
    let around = fract(atan2(uv.x, -uv.y) / 6.2831853 + 1.0);
    let band = smoothstep(0.006, 0.0, abs(r - 0.3) - 0.012);
    let filled = step(around, bar_phase);
    c += p.ring.rgb * band * (0.15 + 0.85 * filled);
    // Four dots, the current beat lit.
    let now = floor(fract(beat / 4.0) * 4.0);
    for (var i = 0; i < 4; i++) {
        let at = vec2<f32>((f32(i) - 1.5) * 0.09, 0.4);
        let dot_ = smoothstep(0.022, 0.016, length(uv - at));
        let lit = select(0.2, 1.0, f32(i) == now);
        c += p.ring.rgb * dot_ * lit;
    }
    return vec4<f32>(c, 1.0);
}
