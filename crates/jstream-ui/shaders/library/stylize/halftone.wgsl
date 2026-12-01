// @name Halftone
//
// Printed-dot shading: a grid of dots whose size follows the brightness, in ink or in
// the picture's own colour.
//
// @param size float 3..48 = 10 "Dot spacing (px)"
// @param angle float 0..90 = 45 "Screen angle"
// @param colour bool = false "Colour dots"
// @param ink color = #111111ff "Ink"
// @param paper color = #f4efe1ff "Paper"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let a = radians(p.angle);
    let rot = mat2x2<f32>(cos(a), -sin(a), sin(a), cos(a));
    let pos = rot * (in.uv * frame.in_size) / p.size;
    let cell = floor(pos) + 0.5;
    let center_uv = (transpose(rot) * (cell * p.size)) / frame.in_size;
    let c = unpremul(src(center_uv));
    let y = luma(linear_to_srgb(max(c.rgb, vec3<f32>(0.0))));
    let r = sqrt(1.0 - y) * 0.75;
    let d = length(pos - cell);
    let aa = 1.5 / p.size;
    let dot_ = 1.0 - smoothstep(r - aa, r + aa, d);
    var ink = p.ink.rgb;
    if (p.colour == 1u) {
        ink = c.rgb * 0.8;
    }
    let rgb = mix(p.paper.rgb, ink, dot_);
    return vec4<f32>(rgb, 1.0);
}
