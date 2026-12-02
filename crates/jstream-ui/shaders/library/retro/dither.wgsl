// @name Dither
//
// Ordered (Bayer) dithering to a few colours: a handheld console's four greens, a
// one-bit Mac, or the picture's own colours cut down.
//
// @param palette enum handheld|one_bit|colour = handheld "Palette"
// @param pixel float 1..8 = 3 "Pixel size (px)"
// @param levels int 2..8 = 4 "Colour levels"

fn bayer(px: vec2<u32>) -> f32 {
    let m = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    return (m[(px.y % 4u) * 4u + px.x % 4u] + 0.5) / 16.0 - 0.5;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let cell = floor(in.pos.xy / p.pixel);
    let uv = (cell + 0.5) * p.pixel / frame.out_size;
    let c = linear_to_srgb(max(unpremul(src(uv)).rgb, vec3<f32>(0.0)));
    let b = bayer(vec2<u32>(cell));
    if (p.palette == 0u) {
        let y = clamp(luma(c) + b / 3.0, 0.0, 0.999);
        let greens = array<vec3<f32>, 4>(
            vec3<f32>(0.06, 0.22, 0.06), vec3<f32>(0.19, 0.38, 0.19),
            vec3<f32>(0.55, 0.67, 0.06), vec3<f32>(0.61, 0.74, 0.06),
        );
        return vec4<f32>(srgb_to_linear(greens[u32(y * 4.0)]), 1.0);
    }
    if (p.palette == 1u) {
        let y = step(0.5, luma(c) + b);
        return vec4<f32>(vec3<f32>(y), 1.0);
    }
    let n = f32(p.levels - 1);
    let q = floor(c * n + 0.5 + b) / n;
    return vec4<f32>(srgb_to_linear(clamp(q, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
