// @name Colour bars
//
// A broadcast-style test pattern: seven bars of colour over a strip of reversed bars and
// a black-and-white step, for checking levels and colour down an output.
//
// @param tone bool = false "Move a line across"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let bars = array<vec3<f32>, 7>(
        vec3<f32>(0.75, 0.75, 0.75), vec3<f32>(0.75, 0.75, 0.0), vec3<f32>(0.0, 0.75, 0.75),
        vec3<f32>(0.0, 0.75, 0.0), vec3<f32>(0.75, 0.0, 0.75), vec3<f32>(0.75, 0.0, 0.0),
        vec3<f32>(0.0, 0.0, 0.75),
    );
    let i = min(u32(in.uv.x * 7.0), 6u);
    var c = bars[i];
    if (in.uv.y > 0.67 && in.uv.y <= 0.75) {
        // The reversed strip: blue, black, magenta, black, cyan, black, grey.
        c = select(vec3<f32>(0.0), bars[6u - i], i % 2u == 0u);
    } else if (in.uv.y > 0.75) {
        // Black to white in six steps.
        c = vec3<f32>(floor(in.uv.x * 6.0) / 5.0);
    }
    if (p.tone == 1u) {
        let x = fract(sys.time * 0.2);
        c = select(c, vec3<f32>(1.0), abs(in.uv.x - x) < 0.002);
    }
    return vec4<f32>(srgb_to_linear(c), 1.0);
}
