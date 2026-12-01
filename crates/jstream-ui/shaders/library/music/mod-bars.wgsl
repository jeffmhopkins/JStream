// @name Mod meters
//
// The 32 Mods a JTunnel sender sends, as a row of meters, with pitch bend and channel
// pressure at the end. Turn on "Use this sender's state" for the sender whose Mods it
// shows; a meter's colour shows which of the four banks of eight it is in.
//
// @size 1280x720
// @daw
// @param glow float 0..1 = 0.5 "Glow"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // 32 Mods, a gap, then bend and pressure: 35 slots.
    let x = in.uv.x * 35.0;
    let slot = i32(x);
    let inside = fract(x);
    let y = 1.0 - (in.uv.y - 0.12) / 0.76;
    var v = 0.0;
    var hue = vec3<f32>(0.8);
    if (slot < 32) {
        v = daw_mod(slot);
        let bank = f32(slot / 8);
        hue = 0.55 + 0.45 * cos(6.2831 * (bank * 0.22 + vec3<f32>(0.0, 0.33, 0.67)));
    } else if (slot == 33) {
        v = daw_bend() * 0.5 + 0.5;
    } else if (slot == 34) {
        v = daw_pressure();
    }
    let gap = slot == 32;
    let bar = step(0.15, inside) * step(inside, 0.85) * select(1.0, 0.0, gap);
    let lit = step(0.0, y) * step(y, v);
    let track = step(0.0, y) * step(y, 1.0) * 0.08;
    let cap = smoothstep(0.012, 0.0, abs(y - v)) * p.glow;
    let c = hue * bar * (lit * (0.5 + 0.5 * y) + track + cap);
    return vec4<f32>(c, 1.0);
}
