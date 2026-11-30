// Temporal anti-aliasing over a 3D scene's shared pass (ADR-0284). Each frame the pass
// is drawn with its samples moved by a different sub-pixel offset, and this pass blends
// the new picture into a history of the frames before, so an edge texel settles on its
// mean coverage over those offsets.
//
// - Where the history is: the texel's motion, from the motion buffer the models' depth
//   prepass wrote. A texel no model covers takes the motion of a neighbour a model does
//   (the models' edges move with them); one with no model near it keeps no history, as
//   nothing there is drawn with the offsets (the sky is drawn whole each frame).
// - Ghosting: the history is clipped to the colours of the texel's 3×3 neighbourhood
//   this frame (their mean and spread, in YCoCg), so what was behind a model that moved
//   does not linger, and is weighed less where the motion is fast.
// - Shimmer: a still texel clips to its neighbourhood's whole range and a margin, and
//   keeps at least STILL_HISTORY of the history, so a still edge settles rather than
//   flickering with each frame's offset; a history's first frames are their running
//   mean.
// Colour and alpha are premultiplied, and blended together.

struct Params {
    // x: the weight of the history (0 to 1); y: 1 to start the history again; z: the
    // frames the history holds.
    values: vec4<f32>,
}

@group(0) @binding(0) var current: texture_2d<f32>;
@group(0) @binding(1) var motion: texture_2d<f32>;
@group(0) @binding(2) var history: texture_2d<f32>;
@group(0) @binding(3) var linear: sampler;
@group(0) @binding(4) var<uniform> params: Params;

// What the motion buffer is cleared to: no model drew there.
const NO_MOTION: f32 = 60000.0;
// The least history a still texel keeps: what one frame's sample of a still edge adds is
// then too little to see, so the edge doesn't flicker between the offsets.
const STILL_HISTORY: f32 = 0.98;
// How far past its neighbourhood's colours a still texel's history may stay (linear
// light): one sample's neighbourhood of a still edge often misses a colour the edge
// holds, and clipping to it would make the edge jump.
const STILL_MARGIN: f32 = 0.1;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

struct Out {
    @location(0) picture: vec4<f32>,
    @location(1) history: vec4<f32>,
}

fn ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.25 * c.r + 0.5 * c.g + 0.25 * c.b,
        0.5 * c.r - 0.5 * c.b,
        -0.25 * c.r + 0.5 * c.g - 0.25 * c.b,
    );
}

fn rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// `c`, or nothing where a channel isn't a finite number, so one bad texel can't turn its
// neighbourhood's clip, and from there the history, to NaN. Tested on the bits, since
// WGSL lets a compiler fold `c != c` away.
fn finite_or_none(c: vec4<f32>) -> vec4<f32> {
    let e = bitcast<vec4<u32>>(c) & vec4<u32>(0x7f800000u);
    return select(c, vec4<f32>(0.0), any(e == vec4<u32>(0x7f800000u)));
}

fn load(at: vec2<i32>, size: vec2<i32>) -> vec4<f32> {
    return finite_or_none(textureLoad(current, clamp(at, vec2<i32>(0), size - 1), 0));
}

@fragment
fn fs(@builtin(position) position: vec4<f32>) -> Out {
    let size = vec2<i32>(textureDimensions(current));
    let px = vec2<i32>(position.xy);
    let now = load(px, size);
    var out: Out;
    out.picture = now;
    out.history = now;
    if params.values.y > 0.5 {
        return out;
    }
    // The texel's motion, else a neighbour's: centre first, then the cross, then the
    // corners.
    var offsets = array<vec2<i32>, 9>(
        vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(-1, 0), vec2<i32>(0, 1), vec2<i32>(0, -1),
        vec2<i32>(1, 1), vec2<i32>(-1, 1), vec2<i32>(1, -1), vec2<i32>(-1, -1),
    );
    var moved = vec2<f32>(NO_MOTION);
    for (var i = 0; i < 9; i++) {
        let m = textureLoad(motion, clamp(px + offsets[i], vec2<i32>(0), size - 1), 0).xy;
        if m.x < NO_MOTION * 0.5 {
            moved = m;
            break;
        }
    }
    if moved.x >= NO_MOTION * 0.5 {
        return out;
    }
    let uv = position.xy / vec2<f32>(size);
    let before = uv - moved;
    if any(before < vec2<f32>(0.0)) || any(before > vec2<f32>(1.0)) {
        return out;
    }
    // The neighbourhood's mean and spread, to clip the history to.
    var mean = vec4<f32>(0.0);
    var square = vec4<f32>(0.0);
    var low = vec4<f32>(1e9);
    var high = vec4<f32>(-1e9);
    for (var i = 0; i < 9; i++) {
        let c = load(px + offsets[i], size);
        let v = vec4<f32>(ycocg(c.rgb), c.a);
        mean += v;
        square += v * v;
        low = min(low, v);
        high = max(high, v);
    }
    mean /= 9.0;
    let spread = sqrt(max(square / 9.0 - mean * mean, vec4<f32>(0.0)));
    // A texel that moved less than a pixel is still: it clips to its neighbourhood's
    // whole range, a margin wider, and keeps at least STILL_HISTORY.
    let pixels = length(moved * vec2<f32>(size));
    let still = clamp(1.0 - pixels, 0.0, 1.0);
    let lo = mix(max(low, mean - spread), low, still);
    let hi = mix(min(high, mean + spread), high, still);
    let kept = finite_or_none(textureSampleLevel(history, linear, before, 0.0));
    var h = vec4<f32>(ycocg(kept.rgb), kept.a);
    // Clip towards the mean rather than clamp each channel, so the colour's hue holds.
    let centre = 0.5 * (hi + lo);
    let extent = max(0.5 * (hi - lo), vec4<f32>(1e-4)) + vec4<f32>(STILL_MARGIN * still);
    let off = h - centre;
    let reach = max(max(abs(off.x) / extent.x, abs(off.y) / extent.y), max(abs(off.z) / extent.z, abs(off.w) / extent.w));
    if reach > 1.0 {
        h = centre + off / reach;
    }
    let history_rgba = vec4<f32>(rgb(h.xyz), h.w);
    // Fast motion keeps less history: a texel moving more than a few pixels a frame
    // shows mostly what it is now.
    let moving = params.values.x * clamp(1.0 - pixels / 32.0, 0.5, 1.0);
    // A still texel keeps more, so the offsets' samples average out rather than
    // flicker; the first frames after a start are their running mean.
    let frames = params.values.z;
    let weight = min(mix(moving, max(moving, STILL_HISTORY), still), frames / (frames + 1.0));
    let blended = mix(now, history_rgba, weight);
    out.picture = blended;
    out.history = blended;
    return out;
}
