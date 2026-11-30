// Fast approximate anti-aliasing (FXAA, after Timothy Lottes' FXAA 3.11 "quality" path)
// over a 3D scene's models once they are drawn (ADR-0265). The picture is premultiplied
// linear light, perhaps transparent where nothing was drawn, so the contrast it finds
// edges by is a luma of both: half the colour's luma, half its alpha. A dark model over
// nothing, and a bright one over a sky, are both edges. A texel on an edge is replaced by
// a bilinear read part of a texel across that edge, the part found by walking along it to
// its ends, so a stepped edge is blended back towards the slope it stands for. Colour and
// alpha are read together, premultiplied, so a soft silhouette stays one.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;

// The smallest contrast an edge has (absolute, and relative to the brightest neighbour),
// and how much of the sub-pixel estimate is used: FXAA 3.11's defaults for its quality
// presets.
const EDGE_MIN: f32 = 0.0312;
const EDGE_RELATIVE: f32 = 0.125;
const SUBPIX: f32 = 0.75;
// The walk along an edge: its steps in texels, FXAA 3.11's preset 12.
const STEPS: array<f32, 8> = array<f32, 8>(1.0, 1.5, 2.0, 2.0, 2.0, 2.0, 4.0, 8.0);

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn luma_of(c: vec4<f32>) -> f32 {
    // Linear light is compressed first, so contrast is judged as the eye sees it, and a
    // bright highlight (above 1 in a float picture) does not swamp the rest.
    let rgb = sqrt(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)));
    return 0.5 * dot(rgb, vec3<f32>(0.299, 0.587, 0.114)) + 0.5 * clamp(c.a, 0.0, 1.0);
}

fn luma_at(uv: vec2<f32>) -> f32 {
    return luma_of(textureSampleLevel(picture, linear, uv, 0.0));
}

fn texel(at: vec2<i32>, size: vec2<i32>) -> vec4<f32> {
    return textureLoad(picture, clamp(at, vec2<i32>(0), size - 1), 0);
}

@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(picture));
    let inv = 1.0 / vec2<f32>(size);
    let px = vec2<i32>(position.xy);
    let uv = position.xy * inv;
    let centre = texel(px, size);
    let m = luma_of(centre);
    let n = luma_of(texel(px + vec2<i32>(0, -1), size));
    let s = luma_of(texel(px + vec2<i32>(0, 1), size));
    let w = luma_of(texel(px + vec2<i32>(-1, 0), size));
    let e = luma_of(texel(px + vec2<i32>(1, 0), size));
    let hi = max(max(max(n, s), max(w, e)), m);
    let lo = min(min(min(n, s), min(w, e)), m);
    let range = hi - lo;
    if range < max(EDGE_MIN, hi * EDGE_RELATIVE) {
        return centre;
    }
    let nw = luma_of(texel(px + vec2<i32>(-1, -1), size));
    let ne = luma_of(texel(px + vec2<i32>(1, -1), size));
    let sw = luma_of(texel(px + vec2<i32>(-1, 1), size));
    let se = luma_of(texel(px + vec2<i32>(1, 1), size));

    // How much of a texel is covered, from the neighbourhood's mean against its centre.
    let mean = (2.0 * (n + s + w + e) + (nw + ne + sw + se)) / 12.0;
    let sub = clamp(abs(mean - m) / range, 0.0, 1.0);
    let sub_smooth = (-2.0 * sub + 3.0) * sub * sub;
    let sub_blend = sub_smooth * sub_smooth * SUBPIX;

    // The edge's direction: a horizontal edge changes most from row to row.
    let horizontal = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
    let vertical = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
    let is_horizontal = horizontal >= vertical;
    var l_neg = select(w, n, is_horizontal);
    var l_pos = select(e, s, is_horizontal);
    let grad_neg = abs(l_neg - m);
    let grad_pos = abs(l_pos - m);
    var step_len = select(inv.x, inv.y, is_horizontal);
    let neg_side = grad_neg >= grad_pos;
    let grad = 0.25 * max(grad_neg, grad_pos);
    var edge_luma: f32;
    if neg_side {
        step_len = -step_len;
        edge_luma = 0.5 * (l_neg + m);
    } else {
        edge_luma = 0.5 * (l_pos + m);
    }

    // Half a texel across, onto the edge itself, then a walk both ways along it.
    var edge_uv = uv;
    var along = vec2<f32>(inv.x, 0.0);
    if is_horizontal {
        edge_uv.y += 0.5 * step_len;
    } else {
        edge_uv.x += 0.5 * step_len;
        along = vec2<f32>(0.0, inv.y);
    }
    var steps = STEPS;
    var uv_neg = edge_uv - along * steps[0];
    var uv_pos = edge_uv + along * steps[0];
    var end_neg = luma_at(uv_neg) - edge_luma;
    var end_pos = luma_at(uv_pos) - edge_luma;
    var done_neg = abs(end_neg) >= grad;
    var done_pos = abs(end_pos) >= grad;
    for (var i = 1; i < 8; i++) {
        if done_neg && done_pos {
            break;
        }
        if !done_neg {
            uv_neg -= along * steps[i];
            end_neg = luma_at(uv_neg) - edge_luma;
            done_neg = abs(end_neg) >= grad;
        }
        if !done_pos {
            uv_pos += along * steps[i];
            end_pos = luma_at(uv_pos) - edge_luma;
            done_pos = abs(end_pos) >= grad;
        }
    }
    var dist_neg: f32;
    var dist_pos: f32;
    if is_horizontal {
        dist_neg = uv.x - uv_neg.x;
        dist_pos = uv_pos.x - uv.x;
    } else {
        dist_neg = uv.y - uv_neg.y;
        dist_pos = uv_pos.y - uv.y;
    }
    let nearer_neg = dist_neg < dist_pos;
    let dist = min(dist_neg, dist_pos);
    let span = dist_neg + dist_pos;
    // Only the end whose luma moves away from the centre's, as the edge's would, counts.
    let centre_below = m - edge_luma < 0.0;
    let good = select((end_pos < 0.0) != centre_below, (end_neg < 0.0) != centre_below, nearer_neg);
    let edge_blend = select(0.0, 0.5 - dist / span, good);
    let blend = max(edge_blend, sub_blend);

    var read = uv;
    if is_horizontal {
        read.y += blend * step_len;
    } else {
        read.x += blend * step_len;
    }
    return textureSampleLevel(picture, linear, read, 0.0);
}
