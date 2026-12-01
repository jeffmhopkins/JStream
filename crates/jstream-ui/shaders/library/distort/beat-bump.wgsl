// @name Beat bump
//
// Punches the picture in on every beat and lets it settle back, with a split of colour
// as it hits. It follows a DAW's clock over JTunnel or a MIDI clock, and its own tempo
// while neither plays.
//
// @param zoom float 0..0.3 = 0.06 "Punch"
// @param split float 0..0.02 = 0.004 "Colour split"
// @param decay float 1..20 = 7 "Settle speed"
// @param tempo float 40..240 = 120 "Tempo with no clock"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let beat = select(frame.time * p.tempo / 60.0, frame.beat, frame.bpm > 0.0);
    // Harder on the bar's first beat.
    let first = select(0.6, 1.0, fract(beat / 4.0) < 0.25);
    let hit = exp(-fract(beat) * p.decay) * first;
    let d = in.uv - 0.5;
    let uv = 0.5 + d / (1.0 + p.zoom * hit);
    let s = d * p.split * hit * 4.0;
    let r = src(uv + s);
    let g = src(uv);
    let b = src(uv - s);
    return vec4<f32>(r.r, g.g, b.b, max(max(r.a, g.a), b.a));
}
