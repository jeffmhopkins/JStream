// @name Gradient flow
//
// A soft mesh gradient of four colours drifting around each other: a calm backdrop
// behind titles and talking heads.
//
// @param speed float 0..2 = 0.3 "Speed"
// @param color_a color = #ff6b6bff "Colour 1"
// @param color_b color = #4d96ffff "Colour 2"
// @param color_c color = #6bcb77ff "Colour 3"
// @param color_d color = #ffd93dff "Colour 4"
// @param grain float 0..0.1 = 0.02 "Grain"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let t = sys.time * p.speed;
    let aspect = sys.size.x / sys.size.y;
    let uv = in.uv * vec2<f32>(aspect, 1.0);
    let pa = vec2<f32>(0.3 + 0.2 * sin(t * 0.9), 0.3 + 0.2 * cos(t * 0.7)) * vec2<f32>(aspect, 1.0);
    let pb = vec2<f32>(0.7 + 0.2 * cos(t * 0.8), 0.3 + 0.2 * sin(t * 1.1)) * vec2<f32>(aspect, 1.0);
    let pc = vec2<f32>(0.3 + 0.2 * cos(t * 1.2), 0.7 + 0.2 * sin(t * 0.6)) * vec2<f32>(aspect, 1.0);
    let pd = vec2<f32>(0.7 + 0.2 * sin(t * 0.5), 0.7 + 0.2 * cos(t * 0.9)) * vec2<f32>(aspect, 1.0);
    // Inverse-distance weights blend the four.
    let wa = 1.0 / pow(distance(uv, pa) + 0.05, 2.0);
    let wb = 1.0 / pow(distance(uv, pb) + 0.05, 2.0);
    let wc = 1.0 / pow(distance(uv, pc) + 0.05, 2.0);
    let wd = 1.0 / pow(distance(uv, pd) + 0.05, 2.0);
    var c = (p.color_a.rgb * wa + p.color_b.rgb * wb + p.color_c.rgb * wc + p.color_d.rgb * wd) / (wa + wb + wc + wd);
    c = c + (hash12(in.pos.xy + fract(sys.time) * 100.0) - 0.5) * p.grain;
    return vec4<f32>(max(c, vec3<f32>(0.0)), 1.0);
}
