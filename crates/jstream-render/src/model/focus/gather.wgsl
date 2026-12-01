// Pass 4: what spreads over each pixel, at half the layer's size (ADR-0193). Each texel
// stands for a block of two by two pixels and gathers for one of them, `chosen`
// (resolve.wgsl names the same one). The input is the model's layer, premultiplied
// linear; `aux` holds each pixel's `1 / w` (red) and reach R (green), both at full size.
// A spiral of TAPS taps over a disc of radius R, turned per pixel, stands in for every
// pixel within R. A tap at distance d spreads to this pixel when d is within its own
// radius r (a farther tap no farther than this pixel's own radius, so a sharp near part
// keeps its edge), weighted by one over the taps within r of a pixel (`within`): its
// colour spread evenly over its disc. Taps narrower than the tap spacing R / sqrt(TAPS)
// don't spread; the pixel's own colour stands for them, under what spreads over it,
// which the resolve adds. Where taps land on a sharp nearer part, a
// farther pixel's sum is scaled by the share of taps left, for the background that part
// hides.

const TAPS: u32 = 48u;
const GOLDEN: f32 = 2.39996323;

// A hash of the pixel, 0..1, to turn its spiral.
fn turn(px: vec2<i32>) -> f32 {
    let q = vec2<u32>(px);
    var h = q.x * 1664525u + q.y * 1013904223u;
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = h ^ (h >> 13u);
    return f32(h & 65535u) / 65536.0;
}

// How many of the spiral's TAPS taps over a disc of radius `reach` lie within `r` of its
// centre: those whose distance, reach * sqrt((i + 0.5) / TAPS), is at most r. A tap
// within its radius spreads its colour over that many taps, so a surface of one blur
// adds up to exactly its own colour. Weighing it by the disc's area instead,
// TAPS r^2 / reach^2, rounds the other way about half the time, and the few taps of a
// blur near the spacing then leave a surface's alpha a few percent short: a bright
// backdrop behind an opaque out-of-focus surface shows through as specks.
fn within(r: f32, reach: f32) -> f32 {
    return clamp(floor(f32(TAPS) * r * r / (reach * reach) + 0.5), 1.0, f32(TAPS));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(input_tex));
    let px = chosen(vec2<i32>(in.pos.xy), size);
    let here = textureLoad(aux_tex, px, 0);
    let inverse_w = here.r;
    let reach = here.g;
    if reach < 0.5 {
        return vec4<f32>(0.0);
    }
    let r_own = coc(inverse_w);
    let spacing = max(reach / sqrt(f32(TAPS)), 0.5);
    let start = turn(px) * 6.2831853;
    var sum = vec4<f32>(0.0);
    var hidden = 0u;
    for (var i = 0u; i < TAPS; i = i + 1u) {
        let d = reach * sqrt((f32(i) + 0.5) / f32(TAPS));
        let a = start + f32(i) * GOLDEN;
        // A tap past the layer's edge reads the edge, as if the picture went on: skipping
        // it would leave the disc short of its colour, and what is behind the layer would
        // show through along the frame.
        let at = clamp(
            px + vec2<i32>(round(vec2<f32>(cos(a), sin(a)) * d)),
            vec2<i32>(0),
            size - vec2<i32>(1),
        );
        let tap_w = textureLoad(aux_tex, at, 0).r;
        if tap_w <= 0.0 {
            continue;
        }
        var r = coc(tap_w);
        let farther = tap_w < inverse_w;
        if farther {
            r = min(r, r_own);
        }
        if r < spacing {
            // A sharp nearer part: it hides what a farther pixel would gather here.
            if !farther && inverse_w > 0.0 && tap_w > inverse_w {
                hidden = hidden + 1u;
            }
            continue;
        }
        if d > r {
            continue;
        }
        let colour = finite(textureLoad(input_tex, at, 0));
        sum = sum + colour * (wide(r) / within(r, reach));
    }
    if inverse_w > 0.0 && r_own >= spacing && hidden > 0u && hidden < TAPS {
        sum = sum * (f32(TAPS) / f32(TAPS - hidden));
    }
    if sum.a > 1.0 {
        sum = sum / sum.a;
    }
    return sum;
}
