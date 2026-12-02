// @name Countdown
//
// A film-leader countdown: a sweeping hand over rings and a big seven-segment number
// counting down, then holding at zero. It starts again each time it is shown.
//
// @param count int 1..99 = 10 "Count from"
// @param color color = #f8f9faff "Colour"
// @param background color = #212529ff "Background"

// Whether segment `s` (0 to 6: top, top right, bottom right, bottom, bottom left, top
// left, middle) of digit `d` is lit.
fn lit(d: u32, s: u32) -> bool {
    let masks = array<u32, 10>(0x3fu, 0x06u, 0x5bu, 0x4fu, 0x66u, 0x6du, 0x7du, 0x07u, 0x7fu, 0x6fu);
    return ((masks[d] >> s) & 1u) == 1u;
}

// A seven-segment digit in the unit box, (0, 0) top left to (1, 2) bottom right.
fn digit(q: vec2<f32>, d: u32) -> f32 {
    let w = 0.14;
    var on = 0.0;
    // Horizontal segments at y 0, 1, 2; vertical ones on the left and right halves.
    if (lit(d, 0u) && abs(q.y) < w && q.x > 0.0 && q.x < 1.0) { on = 1.0; }
    if (lit(d, 6u) && abs(q.y - 1.0) < w && q.x > 0.0 && q.x < 1.0) { on = 1.0; }
    if (lit(d, 3u) && abs(q.y - 2.0) < w && q.x > 0.0 && q.x < 1.0) { on = 1.0; }
    if (lit(d, 5u) && abs(q.x) < w && q.y > 0.0 && q.y < 1.0) { on = 1.0; }
    if (lit(d, 1u) && abs(q.x - 1.0) < w && q.y > 0.0 && q.y < 1.0) { on = 1.0; }
    if (lit(d, 4u) && abs(q.x) < w && q.y > 1.0 && q.y < 2.0) { on = 1.0; }
    if (lit(d, 2u) && abs(q.x - 1.0) < w && q.y > 1.0 && q.y < 2.0) { on = 1.0; }
    return on;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let left = max(f32(p.count) - sys.time, 0.0);
    let n = u32(ceil(left));
    var c = p.background.rgb;
    // The sweep: a darker wedge growing through each second.
    let a = fract(atan2(uv.x, -uv.y) / 6.2831853 + 1.0);
    let sweep = select(0.0, 1.0, a < fract(left) || left == 0.0);
    c = mix(c, c * 0.6, sweep * step(length(uv), 0.45));
    let r = length(uv);
    let rings = smoothstep(0.006, 0.0, abs(r - 0.42)) + smoothstep(0.006, 0.0, abs(r - 0.36));
    let mark = smoothstep(0.004, 0.0, min(abs(uv.x), abs(uv.y))) * step(r, 0.45);
    c = mix(c, p.color.rgb, min(rings + mark, 1.0) * 0.7);
    // Two digits when the count is ten or more, centred.
    let size = 0.22;
    let tens = n / 10u;
    let ones = n % 10u;
    let two = tens > 0u;
    let x0 = select(-0.5 * size * 1.0, -1.25 * size, two);
    var num = digit((uv - vec2<f32>(x0 + select(0.0, 1.5 * size, two), -size)) / size, ones);
    if (two) {
        num = max(num, digit((uv - vec2<f32>(x0, -size)) / size, tens));
    }
    c = mix(c, p.color.rgb, clamp(num, 0.0, 1.0));
    return vec4<f32>(c, 1.0);
}
