// @name Chroma key
//
// Keys out a green or blue screen: pixels near the key colour turn transparent, with
// a soft edge and the screen's colour spill pulled out of what remains.
//
// @param key color = #00b140ff "Key colour"
// @param similarity float 0..1 = 0.3 "Similarity"
// @param smoothness float 0..0.5 = 0.08 "Smoothness"
// @param spill float 0..1 = 0.6 "Spill removal"

// Chroma (Cb, Cr) of a gamma-encoded colour.
fn chroma(c: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(
        -0.1146 * c.r - 0.3854 * c.g + 0.5 * c.b,
        0.5 * c.r - 0.4542 * c.g - 0.0458 * c.b,
    );
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = unpremul(src(in.uv));
    let g = linear_to_srgb(max(c.rgb, vec3<f32>(0.0)));
    let k = linear_to_srgb(p.key.rgb);
    let d = distance(chroma(g), chroma(k)) * 2.0;
    let alpha = smoothstep(p.similarity, p.similarity + p.smoothness, d);
    // Spill: limit the key's dominant channel to the other two's level.
    var out = g;
    let kd = k - vec3<f32>(min(min(k.r, k.g), k.b));
    if (kd.g >= kd.b && kd.g >= kd.r) {
        out.g = mix(out.g, min(out.g, max(out.r, out.b)), p.spill);
    } else if (kd.b >= kd.r) {
        out.b = mix(out.b, min(out.b, max(out.r, out.g)), p.spill);
    } else {
        out.r = mix(out.r, min(out.r, max(out.g, out.b)), p.spill);
    }
    return premul(vec4<f32>(srgb_to_linear(out), c.a * alpha));
}
