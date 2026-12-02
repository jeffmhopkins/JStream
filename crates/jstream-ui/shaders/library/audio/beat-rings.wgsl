// @name Beat rings
//
// Each beat sends a ring rippling out from the middle, the bass swelling a glowing core.
// Hears the program mix unless you pick a bus or a source.
//
// @audio
// @feedback
// @param color color = #f72585ff "Ring colour"
// @param core color = #4361eeff "Core colour"
// @param speed float 0.001..0.03 = 0.01 "Ring speed"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    // Last frame, zoomed out a touch, so rings travel outward and fade.
    let zoomed = (in.uv - 0.5) * (1.0 - p.speed) + 0.5;
    var c = previous(zoomed).rgb * 0.94;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let r = length(uv);
    let bass = (audio_band(1) + audio_band(2) + audio_band(3)) / 3.0;
    // A fresh ring is drawn at the core's edge when an onset arrives.
    let ring = smoothstep(0.01, 0.0, abs(r - 0.1)) * sys.onset;
    c = c + p.color.rgb * ring * 2.0;
    c = c + p.core.rgb * smoothstep(0.08 + bass * 0.1, 0.0, r) * (0.3 + bass);
    return vec4<f32>(c, 1.0);
}
