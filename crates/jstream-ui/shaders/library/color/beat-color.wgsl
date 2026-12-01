// @name Beat colour
//
// Turns the picture's hues a step on every beat or bar of the song, with a flash of
// brightness as each beat lands. It follows a DAW's clock over JTunnel or a MIDI clock,
// and its own tempo while neither plays.
//
// @param step float 0..180 = 45 "Hue step (degrees)"
// @param per_bar bool = false "Step each bar"
// @param flash float 0..1 = 0.25 "Flash"
// @param tempo float 40..240 = 120 "Tempo with no clock"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // The song's beat, or one of our own while no clock runs.
    let beat = select(frame.time * p.tempo / 60.0, frame.beat, frame.bpm > 0.0);
    let steps = select(floor(beat), floor(beat / 4.0), p.per_bar != 0u);
    let since = fract(beat);
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let a = radians(p.step * steps);
    let k = vec3<f32>(0.57735);
    let cs = cos(a);
    let rotated = g * cs + cross(k, g) * sin(a) + k * dot(k, g) * (1.0 - cs);
    let lift = p.flash * exp(-since * 6.0);
    let out = rotated + (vec3<f32>(1.0) - rotated) * lift;
    return premul(vec4<f32>(srgb_to_linear(clamp(out, vec3<f32>(0.0), vec3<f32>(1.0))), c.a));
}
