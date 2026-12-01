// @name Domain warp
//
// Noise fed back into itself three times: slow, marbled clouds of ink and glow.
//
// @size 640x360
// @param speed float 0..4 = 1 "Speed"
// @param ink color = #1a2b6bff "Ink"
// @param glow color = #ffb347ff "Glow"
// @param octaves int 1..8 = 6 "Octaves"
// Inigo-Quilez-style domain warping: fbm(p + fbm(p + fbm(p))).
fn rot(a: f32) -> mat2x2<f32> { let c = cos(a); let s = sin(a); return mat2x2<f32>(c, s, -s, c); }

fn pattern(p: vec2<f32>, t: f32, q: ptr<function, vec2<f32>>, r: ptr<function, vec2<f32>>) -> f32 {
    let n = p.x; // keep a reference to p
    *q = vec2<f32>(fbm(p + vec2<f32>(0.0, 0.0) + 0.05 * t, p_oct()), fbm(p + vec2<f32>(5.2, 1.3), p_oct()));
    *r = vec2<f32>(fbm(p + 4.0 * (*q) + vec2<f32>(1.7, 9.2) + 0.15 * t, p_oct()),
                   fbm(p + 4.0 * (*q) + vec2<f32>(8.3, 2.8) + 0.126 * t, p_oct()));
    return fbm(p + 4.0 * (*r) + n * 0.0, p_oct());
}
fn p_oct() -> i32 { return p.octaves; }

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * 3.0;
    uv = rot(0.1 * sys.time * p.speed) * uv;
    var q: vec2<f32>;
    var r: vec2<f32>;
    let f = pattern(uv, sys.time * p.speed, &q, &r);
    var col = mix(p.ink.rgb, p.glow.rgb, clamp(f * f * 2.5, 0.0, 1.0));
    col = mix(col, vec3<f32>(0.0, 0.05, 0.12), clamp(length(q), 0.0, 1.0) * 0.6);
    col = mix(col, vec3<f32>(0.9, 0.95, 1.0), clamp(r.x * r.x, 0.0, 1.0) * 0.5);
    col = col * (1.0 - 0.4 * dot(in.uv - 0.5, in.uv - 0.5) * 4.0);
    return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}
