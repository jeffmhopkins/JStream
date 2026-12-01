// @name Note sparks
//
// Every note played throws up a spark, low notes on the left and high ones on the right,
// rising and fading in coloured trails. It reads MIDI from the inputs JStream uses, and
// a JTunnel sender's while "Use this sender's MIDI" is on.
//
// @size 1280x720
// @feedback
// @daw
// @param low int 0..120 = 24 "Lowest note"
// @param range int 12..104 = 72 "Notes across"
// @param rise float 0..6 = 2 "Rise speed"
// @param trails float 0.5..0.99 = 0.93 "Trails"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    // Last frame, risen a little and spread.
    let back = in.uv + vec2<f32>((hash12(in.uv * 311.0 + sys.time) - 0.5) * 0.002, p.rise / sys.size.y);
    var c = previous(back).rgb * p.trails;
    // Each note in range lights a spark at the bottom, sized by its hit.
    for (var k = 0; k < 104; k++) {
        if (k >= p.range) {
            break;
        }
        let n = p.low + k;
        if (n > 127) {
            break;
        }
        let hit = daw_hit(n);
        let held = daw_note(n);
        if (hit + held < 0.01) {
            continue;
        }
        let x = (f32(k) + 0.5) / f32(p.range);
        let at = vec2<f32>(x, 0.88);
        let d = (in.uv - at) * vec2<f32>(aspect, 1.0);
        let r = length(d);
        let hue = 0.55 + 0.45 * cos(6.2831 * (x * 0.9 + vec3<f32>(0.0, 0.33, 0.67)));
        c += hue * (exp(-r * 90.0) * (hit * 2.0 + held * 0.6) + exp(-r * 25.0) * hit * 0.3);
    }
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
