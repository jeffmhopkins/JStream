// @name Piano roll
//
// The notes being played, scrolling left as a piano roll, with a keyboard at the right
// edge lighting the keys held down. It reads MIDI from the inputs JStream uses, and a
// JTunnel sender's while "Use this sender's MIDI" is on.
//
// @size 1280x720
// @feedback
// @daw
// @param low int 0..120 = 36 "Lowest note"
// @param range int 12..96 = 48 "Notes shown"
// @param speed float 0.5..8 = 2 "Scroll speed"
// @param color color = #f72585ff "Colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let keys = 0.06;
    let step_ = p.speed / sys.size.x;
    // The roll: last frame moved left, taking nothing from under the keyboard.
    let back = in.uv + vec2<f32>(step_, 0.0);
    var c = select(vec3<f32>(0.0), previous(back).rgb * 0.995, back.x < 1.0 - keys);
    let n = clamp(i32(f32(p.low) + (1.0 - in.uv.y) * f32(p.range)), 0, 127);
    let row = fract((1.0 - in.uv.y) * f32(p.range));
    let edge = step(0.12, row) * step(row, 0.88);
    let held = daw_note(n);
    let hit = daw_hit(n);
    let black = (n % 12 == 1) || (n % 12 == 3) || (n % 12 == 6) || (n % 12 == 8) || (n % 12 == 10);
    if (in.uv.x > 1.0 - keys) {
        // The keyboard.
        let key = select(vec3<f32>(0.85), vec3<f32>(0.08), black);
        let lit = max(held, hit);
        c = mix(key, p.color.rgb, min(lit * 1.5, 1.0)) * edge + vec3<f32>(0.02) * (1.0 - edge);
    } else if (in.uv.x > 1.0 - keys - step_ * 1.5) {
        // New notes enter the roll here.
        c = max(c, p.color.rgb * (held * 0.8 + hit) * edge);
    }
    if (in.uv.x < 1.0 - keys) {
        // Faint lines at each C.
        let c_line = select(0.0, 0.05, n % 12 == 0 && row < 0.06);
        c = max(c, vec3<f32>(c_line));
    }
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
