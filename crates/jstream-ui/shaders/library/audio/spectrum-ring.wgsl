// @name Spectrum ring
//
// A ring of spectrum bars around the centre, low notes at the top and high notes at the
// bottom, with the waveform drawn as a circle inside it, zooming out in coloured trails.
// Hears the program mix unless you pick a bus or a source.
//
// @size 640x360
// @feedback
// @audio
// @param trails float 0..0.98 = 0.9 "Trails"
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    // Last frame, a little larger, fading: the trails.
    let zuv = (in.uv - 0.5) * 0.98 + 0.5;
    let old = previous(zuv).rgb * p.trails;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let r = length(uv);
    // 0 at the top, 1 at the bottom, the same on both sides.
    let around = acos(clamp(-uv.y / max(r, 1e-4), -1.0, 1.0)) / 3.14159265;
    let f = around * 62.0;
    let i = i32(f);
    let v = mix(audio_band(i), audio_band(i + 1), fract(f));
    let inner = 0.17 + 0.03 * sys.level;
    let bar = smoothstep(inner - 0.004, inner, r) * smoothstep(inner + v * 0.22 + 0.004, inner + v * 0.22, r);
    // The waveform, wrapped once around a circle inside the bars.
    let turn = atan2(uv.y, uv.x) / 6.2831853 + 0.5;
    let w = audio_wave(i32(turn * 63.999));
    let ring = smoothstep(0.006, 0.0, abs(r - (inner - 0.05 - w * 0.03)));
    let hue = 0.55 + 0.45 * cos(6.2831 * (around * 0.8 + sys.time * 0.05 + vec3<f32>(0.0, 0.33, 0.67)));
    // A beat lights the hole in the middle rather than the whole frame.
    let flash = sys.onset * 0.4 * smoothstep(inner, 0.0, r);
    let now = hue * bar + vec3<f32>(ring) + hue.zxy * flash;
    // The brighter of the new picture and the trails, so trails never build up to white.
    return vec4<f32>(clamp(max(old, now), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
