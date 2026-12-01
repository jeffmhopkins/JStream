// A 3D scene's ground (ADR-0308): a level plane under the scene, infinitely wide, drawn
// through the scene's camera into a layer the scene places over its sky and under every
// item. Each pixel's ray from the camera meets the plane `y = height` of the scene's
// space (y is down), and the surface there is one of a few procedural materials worked
// out from where it is on the plane: nothing is stored, so it never repeats and costs
// the same at any size. Patterns finer than a pixel fade to their average by the
// pixel's footprint on the ground, so the far ground doesn't shimmer.
//
// It is shaded as a scene-lit model is (`model.wgsl`): the scene's lights with their
// shadow maps, and its environment light's sky for ambient light and reflections. Far
// away it hazes into the sky at the horizon behind it and fades out, so it meets a sky
// backdrop at the horizon. Out: premultiplied linear light.

const MAX_LIGHTS: u32 = 8u;
const MAX_SHADOWS: u32 = 2u;
const PI: f32 = 3.14159265;
// As `model.wgsl`: no colour reaches the half-float layer's limit.
const MAX_RADIANCE: f32 = 8192.0;

struct Light {
    // xyz: position in the viewing frame; w: kind (0 point, 1 spot, 2 directional).
    at: vec4<f32>,
    // xyz: the unit direction it shines; w: range (0 never fades).
    aim: vec4<f32>,
    // rgb: linear radiance.
    color: vec4<f32>,
    // x: cosine of the cone's half angle, y: of the half angle where its fade starts.
    cone: vec4<f32>,
}

// One light's shadow map, in the viewing frame, as `model.wgsl`'s.
struct Shadow {
    at: vec4<f32>,
    right: vec4<f32>,
    down: vec4<f32>,
    forward: vec4<f32>,
}

// The scene's sky, as `model.wgsl`'s.
struct Environment {
    sky: vec4<f32>,
    horizon: vec4<f32>,
    ground: vec4<f32>,
    right: vec4<f32>,
    down: vec4<f32>,
    forward: vec4<f32>,
}

struct Ground {
    // xyz: the camera's right axis in the scene's space; w: the principal point's x.
    right: vec4<f32>,
    // xyz: its down axis; w: the principal point's y.
    down: vec4<f32>,
    // xyz: its forward axis; w: the focal length in canvas pixels.
    forward: vec4<f32>,
    // xyz: the camera's position relative to the ground: x and z as in the scene, y its
    // height below the plane (negative above it); w: the time in seconds, wrapped.
    eye: vec4<f32>,
    // x: the surface (1 grass, 2 sand, 3 water, 4 rock, 5 snow, 6 studio, 7 grid);
    // y: the pattern's size, scene pixels; z: the distance it fades out by, scene pixels;
    // w: its opacity.
    look: vec4<f32>,
    // rgb: the tint, linear; w: 1 when it hazes into a backdrop.
    tint: vec4<f32>,
    // xyz: the plane's up in the viewing frame; w: 1 with scene lights.
    up: vec4<f32>,
    // rgb: the scene's ambient light; w: how many of `lights` are set.
    ambient: vec4<f32>,
    // x: how strongly it mirrors the scene's items, 0 for not at all; y: how
    // `mirror_tex` holds its alpha (`to_premul_linear`).
    mirror: vec4<f32>,
    lights: array<Light, MAX_LIGHTS>,
    shadows: array<Shadow, MAX_SHADOWS>,
    environment: Environment,
}

@group(0) @binding(0) var<uniform> u: Ground;
@group(0) @binding(1) var shadow0: texture_2d<f32>;
@group(0) @binding(2) var shadow1: texture_2d<f32>;
@group(0) @binding(3) var sky_tex: texture_2d<f32>;
@group(0) @binding(4) var sky_sampler: sampler;
// The scene's items drawn through its camera mirrored in the ground's plane, as a
// right-handed camera, so its x runs the other way about the principal point (the
// picture `floor_reflection` reads).
@group(0) @binding(5) var mirror_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// ---- The sky, as `model.wgsl` reads it --------------------------------------------

fn sky_dir(dir: vec3<f32>) -> vec3<f32> {
    let e = u.environment;
    return normalize(e.right.xyz * dir.x + e.down.xyz * dir.y - e.forward.xyz * dir.z);
}

fn panorama_uv(d: vec3<f32>, height: f32) -> vec2<f32> {
    let uu = 0.5 + atan2(d.x, -d.z) / (2.0 * PI);
    let edge = max(0.001, 0.5 / max(height, 1.0));
    let vv = clamp(0.5 - asin(clamp(-d.y, -1.0, 1.0)) / PI, edge, 1.0 - edge);
    return vec2<f32>(uu, vv);
}

fn panorama(d: vec3<f32>, level: f32) -> vec3<f32> {
    let height = f32(textureDimensions(sky_tex, u32(ceil(level))).y);
    let c = to_premul_linear(
        textureSampleLevel(sky_tex, sky_sampler, panorama_uv(d, height), level),
        u.environment.ground.w,
    );
    return c.rgb * u.environment.down.w;
}

// The scene's sky along `dir` (in the viewing frame), the rougher the coarser: a
// gradient, or the panorama at a level as blurred as `spread` (0 sharp, 1 matte).
fn sky(dir: vec3<f32>, spread: f32) -> vec3<f32> {
    let e = u.environment;
    if e.sky.w < 0.5 {
        // No environment: the studio rig's soft grey.
        return vec3<f32>(0.5);
    }
    let d = sky_dir(dir);
    if e.ground.w < 0.0 {
        let up = clamp(-d.y, -1.0, 1.0);
        if up >= 0.0 {
            return mix(e.horizon.rgb, e.sky.rgb, sqrt(up));
        }
        return mix(e.horizon.rgb, e.ground.rgb, min(-up * 4.0, 1.0));
    }
    let levels = f32(textureNumLevels(sky_tex));
    return panorama(d, clamp(spread, 0.0, 1.0) * (levels - 1.0));
}

// ---- Lights and shadows, as `model.wgsl` shades a scene-lit surface ---------------

fn ggx(n_dot_h: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1e-6);
}

fn smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let gv = n_dot_v / (n_dot_v * (1.0 - k) + k);
    let gl = n_dot_l / (n_dot_l * (1.0 - k) + k);
    return gv * gl;
}

fn fresnel(f0: vec3<f32>, v_dot_h: f32) -> vec3<f32> {
    let x = clamp(1.0 - v_dot_h, 0.0, 1.0);
    let x2 = x * x;
    return f0 + (vec3<f32>(1.0) - f0) * (x2 * x2 * x);
}

fn light(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, strength: f32, diffuse: vec3<f32>, f0: vec3<f32>, roughness: f32) -> vec3<f32> {
    let n_dot_l = dot(n, l);
    if n_dot_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let h = normalize(l + v);
    let n_dot_v = max(dot(n, v), 1e-4);
    let alpha = max(roughness * roughness, 0.002);
    let f = fresnel(f0, max(dot(v, h), 0.0));
    let spec = ggx(max(dot(n, h), 0.0), alpha) * smith(n_dot_v, n_dot_l, roughness) * f
        / max(4.0 * n_dot_v * n_dot_l, 1e-4);
    let kd = (vec3<f32>(1.0) - f) * diffuse / PI;
    return (kd + spec) * strength * n_dot_l;
}

fn scene_light(source: Light, seen: vec3<f32>, n: vec3<f32>, v: vec3<f32>, diffuse: vec3<f32>, f0: vec3<f32>, roughness: f32) -> vec3<f32> {
    var l = -source.aim.xyz;
    var strength = 1.0;
    if source.at.w < 1.5 {
        let to_light = source.at.xyz - seen;
        let d = length(to_light);
        if d <= 1e-4 {
            return vec3<f32>(0.0);
        }
        l = to_light / d;
        let range = source.aim.w;
        if range > 0.0 {
            let x = clamp(1.0 - (d / range) * (d / range), 0.0, 1.0);
            strength = x * x;
        }
        if source.at.w > 0.5 {
            let along = dot(-l, source.aim.xyz);
            let outer = source.cone.x;
            let inner = source.cone.y;
            if inner - outer > 1e-5 {
                strength *= smoothstep(outer, inner, along);
            } else {
                strength *= select(0.0, 1.0, along >= outer);
            }
        }
    }
    if strength <= 0.0 {
        return vec3<f32>(0.0);
    }
    return light(n, v, l, strength, diffuse, f0, roughness) * source.color.rgb;
}

fn shadow_texel(s: u32, px: vec2<i32>) -> f32 {
    var size: vec2<u32>;
    if s == 0u {
        size = textureDimensions(shadow0);
    } else {
        size = textureDimensions(shadow1);
    }
    if any(px < vec2<i32>(0)) || any(px >= vec2<i32>(size)) {
        return 0.0;
    }
    if s == 0u {
        return textureLoad(shadow0, px, 0).r;
    }
    return textureLoad(shadow1, px, 0).r;
}

fn shadow_tap(s: u32, at: vec2<f32>, inverse_w: f32) -> f32 {
    let p = at - vec2<f32>(0.5);
    let base = floor(p);
    let f = p - base;
    let b = vec2<i32>(base);
    let stored = vec4<f32>(
        shadow_texel(s, b),
        shadow_texel(s, b + vec2<i32>(1, 0)),
        shadow_texel(s, b + vec2<i32>(0, 1)),
        shadow_texel(s, b + vec2<i32>(1, 1)),
    );
    let lit = select(vec4<f32>(0.0), vec4<f32>(1.0), stored <= vec4<f32>(inverse_w * 1.002));
    return mix(mix(lit.x, lit.y, f.x), mix(lit.z, lit.w, f.x), f.y);
}

fn map_point(s: u32, seen: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let sh = u.shadows[s];
    let focal = sh.right.w;
    let d0 = dot(seen - sh.at.xyz, sh.forward.xyz);
    if d0 <= 0.0 || focal <= 0.0 {
        return vec4<f32>(0.0);
    }
    let p = seen + n * (1.5 * d0 / focal);
    let rel = p - sh.at.xyz;
    let d = dot(rel, sh.forward.xyz);
    if d <= 0.0 {
        return vec4<f32>(0.0);
    }
    let at = vec2<f32>(dot(rel, sh.right.xyz), dot(rel, sh.down.xyz)) * focal / d
        + vec2<f32>(sh.down.w);
    return vec4<f32>(at, focal / d, 1.0);
}

fn map_covers(s: u32, at: vec2<f32>) -> bool {
    var size: vec2<u32>;
    if s == 0u {
        size = textureDimensions(shadow0);
    } else {
        size = textureDimensions(shadow1);
    }
    let reach = u.shadows[s].forward.w + 1.0;
    return all(at >= vec2<f32>(reach)) && all(at <= vec2<f32>(size) - vec2<f32>(reach));
}

fn map_disc(s: u32, point: vec4<f32>, spin: f32) -> f32 {
    if point.w < 0.5 {
        return 1.0;
    }
    let radius = u.shadows[s].forward.w;
    var lit = 0.0;
    for (var k = 0u; k < 12u; k++) {
        let r = sqrt((f32(k) + 0.5) / 12.0) * radius;
        let angle = f32(k) * 2.3999632 + spin;
        lit += shadow_tap(s, point.xy + vec2<f32>(cos(angle), sin(angle)) * r, point.z);
    }
    return lit / 12.0;
}

fn visibility(light: u32, seen: vec3<f32>, n: vec3<f32>, pixel: vec2<f32>) -> f32 {
    let spin = fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))))
        * 6.2831853;
    var last = MAX_SHADOWS;
    var last_point = vec4<f32>(0.0);
    for (var s = 0u; s < MAX_SHADOWS; s++) {
        let sh = u.shadows[s];
        if sh.at.w < 0.0 || u32(sh.at.w) != light {
            continue;
        }
        let point = map_point(s, seen, n);
        if point.w > 0.5 && map_covers(s, point.xy) {
            return map_disc(s, point, spin);
        }
        last = s;
        last_point = point;
    }
    if last == MAX_SHADOWS {
        return 1.0;
    }
    return map_disc(last, last_point, spin);
}

fn env_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

fn finite3(c: vec3<f32>) -> bool {
    let e = bitcast<vec3<u32>>(c) & vec3<u32>(0x7f800000u);
    return all(e != vec3<u32>(0x7f800000u));
}

// ---- Noise ------------------------------------------------------------------------

// A hash of a lattice point to 0 to 1, from its integer coordinates, so it is the same
// far from the origin as near it.
fn hash2(p: vec2<f32>) -> f32 {
    var x = bitcast<u32>(i32(p.x)) * 0x27d4eb2du;
    x ^= bitcast<u32>(i32(p.y)) * 0x165667b1u + 0x9e3779b9u;
    x ^= x >> 15u;
    x *= 0x2c1b3c6du;
    x ^= x >> 12u;
    x *= 0x297a2d39u;
    x ^= x >> 15u;
    return f32(x) * (1.0 / 4294967295.0);
}

// Value noise at `p`, 0 to 1, with its gradient: (value, d/dx, d/dy).
fn noised(p: vec2<f32>) -> vec3<f32> {
    let i = floor(p);
    let f = p - i;
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let dw = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let a = hash2(i);
    let b = hash2(i + vec2<f32>(1.0, 0.0));
    let c = hash2(i + vec2<f32>(0.0, 1.0));
    let d = hash2(i + vec2<f32>(1.0, 1.0));
    let k1 = b - a;
    let k2 = c - a;
    let k4 = a - b - c + d;
    return vec3<f32>(
        a + k1 * w.x + k2 * w.y + k4 * w.x * w.y,
        dw * (vec2<f32>(k1, k2) + k4 * w.yx),
    );
}

// How much of a pattern whose features are `size` apart survives a pixel footprint of
// `fp`, in the same units: 1 while a feature spans a few pixels, 0 once it is under one,
// where only its average shows.
fn keep(size: f32, fp: f32) -> f32 {
    return 1.0 - smoothstep(0.35, 0.9, fp / max(size, 1e-6));
}

// Fractal noise of `octaves` octaves at `p` (in pattern units, features about 1 apart at
// the first), centred on 0, about -0.5 to 0.5, with its gradient. Each octave fades by
// the footprint `fp`, in pattern units, so what's left is its average, 0.
fn fbm(p: vec2<f32>, octaves: u32, fp: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    var amp = 0.5;
    var freq = 1.0;
    // A rotation of about 37 degrees between octaves, so their lattices don't line up.
    let rot = mat2x2<f32>(0.8, 0.6, -0.6, 0.8);
    var q = p;
    var turn = mat2x2<f32>(1.0, 0.0, 0.0, 1.0);
    for (var i = 0u; i < octaves; i++) {
        let w = keep(1.0 / freq, fp);
        if w <= 0.0 {
            break;
        }
        let n = noised(q + vec2<f32>(f32(i) * 17.31, f32(i) * 9.73));
        // Back from the octave's rotated frame to the pattern's.
        let g = transpose(turn) * n.yz;
        sum += amp * w * vec3<f32>(n.x - 0.5, g * freq);
        amp *= 0.5;
        freq *= 2.0;
        q = rot * q * 2.0;
        turn = rot * turn;
    }
    return sum;
}

// The distance to the nearest and second nearest of a jittered lattice's points, for
// cracks and cells: (f1, f2).
fn cells(p: vec2<f32>) -> vec2<f32> {
    let i = floor(p);
    let f = p - i;
    var f1 = 8.0;
    var f2 = 8.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let o = vec2<f32>(f32(x), f32(y));
            let h = vec2<f32>(hash2(i + o), hash2(i + o + vec2<f32>(57.0, 113.0)));
            let d = length(o + h * 0.85 + 0.075 - f);
            if d < f1 {
                f2 = f1;
                f1 = d;
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    return vec2<f32>(f1, f2);
}

// ---- The surfaces -----------------------------------------------------------------

struct Surface {
    // Straight albedo, linear.
    albedo: vec3<f32>,
    // Light it gives off unlit, linear.
    emitted: vec3<f32>,
    // The height's slope along the ground's x and z, in scene pixels a scene pixel.
    slope: vec2<f32>,
    roughness: f32,
    // Its reflectance facing the viewer.
    f0: f32,
}

fn srgb(c: vec3<f32>) -> vec3<f32> {
    return srgb_to_linear(c);
}

// Grass: green turf in patches of lusher and drier, with fine blades.
fn grass(q: vec2<f32>, fp: f32) -> Surface {
    var s: Surface;
    let patches = fbm(q * 0.07, 4u, fp * 0.07).x;
    let mid = fbm(q * 0.6, 4u, fp * 0.6);
    let fine = fbm(q * 9.0, 3u, fp * 9.0);
    let lush = mix(srgb(vec3<f32>(0.20, 0.36, 0.09)), srgb(vec3<f32>(0.32, 0.50, 0.14)), clamp(mid.x + 0.5, 0.0, 1.0));
    let dry = srgb(vec3<f32>(0.50, 0.50, 0.24));
    var albedo = mix(lush, dry, smoothstep(0.08, 0.3, patches) * 0.55);
    albedo *= 1.0 + 0.9 * fine.x;
    s.albedo = albedo;
    s.emitted = vec3<f32>(0.0);
    s.slope = (mid.yz * 0.6 * 0.04 + fine.yz * 9.0 * 0.004);
    s.roughness = 0.9;
    s.f0 = 0.03;
    return s;
}

// Sand: a desert floor in wind ripples over long, low dunes.
fn sand(q: vec2<f32>, fp: f32) -> Surface {
    var s: Surface;
    let dunes = fbm(q * 0.04, 3u, fp * 0.04);
    let warp = fbm(q * 0.25, 3u, fp * 0.25);
    let dir = vec2<f32>(0.94, 0.34);
    // Ripples about 0.4 of a pattern unit apart, bent by the warp, steeper on the lee.
    let phase = dot(q, dir) * 15.0 + warp.x * 12.0;
    let k = keep(0.4, fp);
    let wave = sin(phase) + 0.25 * sin(2.0 * phase);
    let dwave = cos(phase) + 0.5 * cos(2.0 * phase);
    let ripple_slope = k * dwave * (dir * 15.0 + warp.yz * 12.0) * 0.004;
    let grain = fbm(q * 14.0, 2u, fp * 14.0).x;
    let tone = clamp(dunes.x + 0.5, 0.0, 1.0);
    var albedo = mix(srgb(vec3<f32>(0.80, 0.64, 0.44)), srgb(vec3<f32>(0.88, 0.74, 0.54)), tone);
    albedo *= 1.0 + 0.05 * k * wave + 0.25 * grain;
    s.albedo = albedo;
    s.emitted = vec3<f32>(0.0);
    s.slope = dunes.yz * 0.04 * 3.0 + ripple_slope;
    s.roughness = 0.92;
    s.f0 = 0.03;
    return s;
}

// Water: open water in waves that roll with time, reflecting the sky.
fn water(q: vec2<f32>, fp: f32, time: f32) -> Surface {
    var s: Surface;
    var slope = vec2<f32>(0.0);
    // A slow noise bends the swells, so their crests never line up into stripes.
    let bend = fbm(q * 0.11 + vec2<f32>(time * 0.02, 0.0), 3u, fp * 0.11).x * 9.0;
    // Four long swells from different directions, each at its own speed.
    var dirs = array<vec2<f32>, 4>(
        vec2<f32>(0.96, 0.28),
        vec2<f32>(-0.60, 0.80),
        vec2<f32>(0.30, -0.95),
        vec2<f32>(-0.85, -0.53),
    );
    var lengths = array<f32, 4>(3.7, 2.3, 1.7, 1.1);
    for (var i = 0u; i < 4u; i++) {
        let len = lengths[i];
        let k = keep(len, fp);
        let freq = 2.0 * PI / len;
        let speed = sqrt(9.8 * len / (2.0 * PI)) * 0.35;
        let phase = dot(q, dirs[i]) * freq - time * speed * freq + bend * (1.0 + f32(i) * 0.37);
        let amp = len * 0.005;
        slope += k * amp * freq * cos(phase) * dirs[i];
    }
    // Chop over them, drifting two ways, which breaks the swells up.
    let chop = fbm(q * 1.3 + vec2<f32>(time * 0.17, time * 0.05), 4u, fp * 1.3);
    let chop2 = fbm(q * 3.1 - vec2<f32>(time * 0.08, -time * 0.21), 3u, fp * 3.1);
    slope += chop.yz * 1.3 * 0.05 + chop2.yz * 3.1 * 0.012;
    s.albedo = srgb(vec3<f32>(0.02, 0.09, 0.11));
    s.emitted = vec3<f32>(0.0);
    s.slope = slope;
    s.roughness = 0.06;
    s.f0 = 0.02;
    return s;
}

// Rock: bare stone, cracked into uneven slabs, rough and weathered.
fn rock(q: vec2<f32>, fp: f32) -> Surface {
    var s: Surface;
    let big = fbm(q * 0.15, 5u, fp * 0.15);
    let mid = fbm(q * 1.1, 4u, fp * 1.1);
    // The slabs' edges wander: the cells are read through a noise that bends them.
    let warp = vec2<f32>(
        fbm(q * 0.45, 3u, fp * 0.45).x,
        fbm(q * 0.45 + vec2<f32>(31.7, 11.3), 3u, fp * 0.45).x,
    );
    let c = cells(q * 0.55 + warp * 1.6);
    let width = 0.03 + 0.05 * clamp(mid.x + 0.5, 0.0, 1.0);
    let crack = (1.0 - smoothstep(0.0, width, c.y - c.x)) * keep(0.3, fp)
        * smoothstep(-0.2, 0.15, big.x + mid.x * 0.5);
    let tone = clamp(big.x * 1.4 + 0.5, 0.0, 1.0);
    var albedo = mix(srgb(vec3<f32>(0.33, 0.31, 0.29)), srgb(vec3<f32>(0.55, 0.50, 0.43)), tone);
    // Patches of rust-brown weathering.
    let stain = smoothstep(0.05, 0.3, fbm(q * 0.3 + vec2<f32>(7.0, 3.0), 3u, fp * 0.3).x);
    albedo = mix(albedo, srgb(vec3<f32>(0.47, 0.37, 0.27)), stain * 0.5);
    albedo *= 1.0 + 0.7 * mid.x;
    albedo *= 1.0 - 0.55 * crack;
    s.albedo = albedo;
    s.emitted = vec3<f32>(0.0);
    s.slope = big.yz * 0.15 * 0.6 + mid.yz * 1.1 * 0.06;
    s.roughness = 0.85;
    s.f0 = 0.04;
    return s;
}

// Snow: a soft field in drifts, with a faint sparkle near the camera.
fn snow(q: vec2<f32>, fp: f32) -> Surface {
    var s: Surface;
    let drifts = fbm(q * 0.08, 4u, fp * 0.08);
    let fine = fbm(q * 4.0, 3u, fp * 4.0);
    var albedo = mix(srgb(vec3<f32>(0.86, 0.90, 0.96)), srgb(vec3<f32>(0.95, 0.96, 0.98)), clamp(drifts.x + 0.5, 0.0, 1.0));
    albedo *= 1.0 + 0.05 * fine.x;
    // Glints: one in a few hundred tiny cells catches the light.
    let cell = floor(q * 70.0);
    let glint = step(0.998, hash2(cell)) * keep(0.014, fp);
    s.albedo = albedo;
    s.emitted = vec3<f32>(glint * 0.35);
    s.slope = drifts.yz * 0.08 * 4.0 + fine.yz * 4.0 * 0.006;
    s.roughness = 0.6;
    s.f0 = 0.03;
    return s;
}

// A studio floor: an even grey gloss, as a stage's, that shows shadows and reflects.
fn studio(q: vec2<f32>, fp: f32) -> Surface {
    var s: Surface;
    let wear = fbm(q * 0.12, 4u, fp * 0.12).x;
    s.albedo = srgb(vec3<f32>(0.42, 0.42, 0.44)) * (1.0 + 0.25 * wear);
    s.emitted = vec3<f32>(0.0);
    s.slope = vec2<f32>(0.0);
    s.roughness = clamp(0.2 + 0.12 * wear, 0.08, 0.45);
    s.f0 = 0.05;
    return s;
}

// How much of a line `width` wide at every whole number covers a pixel `fp` wide at `x`:
// the box-filtered coverage, so lines thinner than a pixel fade rather than break up.
fn line_cover(x: f32, width: f32, fp: f32) -> f32 {
    let w = max(fp, 1e-5);
    let d = abs(fract(x + 0.5) - 0.5);
    let lo = clamp((d - width * 0.5) / w + 0.5, 0.0, 1.0);
    let edge = 1.0 - lo;
    // Far off, a line averages to its share of the cell.
    return mix(edge, width, smoothstep(0.25, 1.0, w));
}

// A sci-fi grid: glowing lines over a dark gloss floor, every fifth brighter.
fn grid(q: vec2<f32>, fp: vec2<f32>) -> Surface {
    var s: Surface;
    let minor = max(line_cover(q.x, 0.03, fp.x), line_cover(q.y, 0.03, fp.y));
    let major = max(line_cover(q.x / 5.0, 0.012, fp.x / 5.0), line_cover(q.y / 5.0, 0.012, fp.y / 5.0));
    let glow = srgb(vec3<f32>(0.25, 0.80, 1.0));
    s.albedo = srgb(vec3<f32>(0.03, 0.035, 0.05));
    s.emitted = glow * (minor * 0.9 + major * 2.4);
    s.slope = vec2<f32>(0.0);
    s.roughness = 0.22;
    s.f0 = 0.04;
    return s;
}

// ---- The mirrored scene ------------------------------------------------------------

// The mirrored picture at `px`, premultiplied linear, transparent off its edge.
fn mirrored_at(px: vec2<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(mirror_tex));
    let at = vec2<i32>(floor(px));
    if any(at < vec2<i32>(0)) || any(at >= size) {
        return vec4<f32>(0.0);
    }
    return to_premul_linear(textureLoad(mirror_tex, at, 0), u.mirror.y);
}

// What the ground at pixel `p` mirrors of the scene's items, premultiplied linear: the
// mirrored picture at `p`'s mirror pixel, moved by how the surface's relief `tilt` (the
// normal's part along the plane, in the viewing frame) turns the reflected ray, and
// spread over a disc as wide as its `roughness` blurs it. `t` is the point's depth over
// the focal length, so both shrink with distance as the reflection does.
fn mirrored_scene(p: vec2<f32>, tilt: vec2<f32>, roughness: f32, t: f32) -> vec4<f32> {
    let near = 1.0 / max(t, 0.05);
    // About half a pattern's height: how far what is reflected stands off the surface,
    // as far as its ripples can tell.
    var shift = vec2<f32>(-tilt.x, tilt.y) * u.look.y * 0.5 * near;
    let reach = length(shift);
    if reach > 96.0 {
        shift = shift * (96.0 / reach);
    }
    let centre = vec2<f32>(2.0 * u.right.w - p.x, p.y) + shift;
    let blur = min(roughness * roughness * 0.25 * u.look.y * near, 48.0);
    if blur < 0.75 {
        return mirrored_at(centre);
    }
    // Five taps on a disc, turned per pixel so the blur's pattern doesn't show.
    let spin = fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715)))) * 6.2831853;
    var sum = vec4<f32>(0.0);
    for (var k = 0u; k < 5u; k++) {
        let radius = sqrt((f32(k) + 0.5) / 5.0) * blur;
        let angle = f32(k) * 2.3999632 + spin;
        sum += mirrored_at(centre + vec2<f32>(cos(angle), sin(angle)) * radius);
    }
    return sum / 5.0;
}

// ---- The ground -------------------------------------------------------------------

@fragment
fn fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    // The pixel's ray from the camera, in the scene's space, its forward part the focal
    // length: so `t` along it is the distance along the viewing axis over the focal
    // length, as the viewing frame needs.
    let p = frag.xy;
    let f = max(u.forward.w, 1e-3);
    let d = u.right.xyz * (p.x - u.right.w) + u.down.xyz * (p.y - u.down.w) + u.forward.xyz * f;
    // The camera is above the plane when its height below it is negative, and the ray
    // meets it going down (+y).
    let above = u.eye.y < 0.0;
    let meets = above && d.y > 1e-6;
    let t = select(1e6, -u.eye.y / max(d.y, 1e-6), meets);
    // Where on the plane, in scene pixels, and how far away across it.
    let at = u.eye.xz + d.xz * t;
    let across = length(d.xz) * t;
    let scale = max(u.look.y, 1.0);
    let q = at / scale;
    // The pixel's footprint on the ground, in pattern units: wider along the view.
    let fw = fwidth(q);
    let fp = min(max(fw.x, fw.y), 64.0);

    let kind = u32(u.look.x + 0.5);
    let time = u.eye.w;
    var surface: Surface;
    switch kind {
        case 1u: { surface = grass(q, fp); }
        case 2u: { surface = sand(q, fp); }
        case 3u: { surface = water(q, fp, time); }
        case 4u: { surface = rock(q, fp); }
        case 5u: { surface = snow(q, fp); }
        case 6u: { surface = studio(q, fp); }
        default: { surface = grid(q, min(fw, vec2<f32>(64.0))); }
    }
    if !meets {
        return vec4<f32>(0.0);
    }
    let albedo = max(surface.albedo, vec3<f32>(0.0)) * u.tint.rgb;

    // The normal, in the scene's space (up is -y), from the height's slope, then in the
    // viewing frame.
    let n_scene = normalize(vec3<f32>(-surface.slope.x, -1.0, -surface.slope.y));
    let n = normalize(vec3<f32>(
        dot(n_scene, u.right.xyz),
        dot(n_scene, u.down.xyz),
        -dot(n_scene, u.forward.xyz),
    ));
    let flat_n = u.up.xyz;
    // The point in the viewing frame: the camera is at (0, 0, f) looking along -z.
    let seen = vec3<f32>((p.x - u.right.w) * t, (p.y - u.down.w) * t, f - f * t);
    let v = normalize(vec3<f32>(0.0, 0.0, f) - seen);
    var shade_n = n;
    // A bumped normal facing away from the viewer is folded back, so the far ground's
    // waves never show their backs.
    if dot(shade_n, v) < 0.02 {
        shade_n = normalize(shade_n + flat_n * (0.02 - dot(shade_n, v) + 0.05));
    }
    let roughness = clamp(surface.roughness, 0.03, 1.0);
    let f0 = vec3<f32>(surface.f0);
    var lit = vec3<f32>(0.0);
    var ambient = vec3<f32>(1.0);
    if u.up.w > 0.5 {
        ambient = u.ambient.rgb;
        let count = min(u32(u.ambient.w), MAX_LIGHTS);
        // As `model.wgsl`: a light's shadow map is read only where the light reaches.
        for (var i = 0u; i < count; i++) {
            let unshadowed = scene_light(u.lights[i], seen, shade_n, v, albedo, f0, roughness);
            if any(unshadowed != vec3<f32>(0.0)) {
                let seen_by = visibility(i, seen, flat_n, p);
                if seen_by > 0.0 {
                    lit += seen_by * unshadowed;
                }
            }
        }
    }
    if u.environment.right.w < 0.5 {
        ambient = vec3<f32>(1.0);
    }
    let n_dot_v = max(dot(shade_n, v), 1e-4);
    let brdf = env_brdf(f0, roughness, n_dot_v);
    let r = reflect(-v, shade_n);
    // A reflection that would point below the horizon reads the sky just above it.
    let r_up = normalize(r - flat_n * min(dot(r, flat_n), 0.0) * 1.05);
    let blurred = normalize(mix(r_up, shade_n, roughness * roughness));
    lit += ambient * albedo * sky(shade_n, 1.0) * (1.0 - surface.f0);
    // The scene's items it mirrors cover the sky it would reflect there.
    var mirror = vec4<f32>(0.0);
    if u.mirror.x > 0.0 {
        let tilt = (shade_n - flat_n * dot(shade_n, flat_n)).xy;
        mirror = mirrored_scene(p, tilt, roughness, t) * u.mirror.x;
    }
    lit += (ambient * sky(blurred, roughness) * (1.0 - mirror.a) + mirror.rgb) * brdf;
    var color = lit + surface.emitted * u.tint.rgb;

    // Far away it hazes into the sky at the horizon behind it, then fades out.
    let fade_px = max(u.look.z, 1.0);
    let far = across / fade_px;
    if u.tint.w > 0.5 {
        // The sky just above the horizon along the ray.
        let flat_d = vec3<f32>(d.x, 0.0, d.z);
        let flat_view = normalize(vec3<f32>(
            dot(flat_d, u.right.xyz),
            dot(flat_d, u.down.xyz) - 0.002 * length(flat_d),
            -dot(flat_d, u.forward.xyz),
        ));
        let haze = sky(flat_view, 0.0);
        color = mix(color, haze, smoothstep(0.0, 1.0, far) * 0.9);
    }
    var alpha = 1.0 - smoothstep(0.55, 1.0, far);
    alpha *= clamp(u.look.w, 0.0, 1.0);
    if !finite3(color) {
        color = vec3<f32>(0.0);
    }
    color = min(max(color, vec3<f32>(0.0)), vec3<f32>(MAX_RADIANCE));
    return vec4<f32>(color * alpha, alpha);
}

// ---- The ground's view depth (ADR-0313) -----------------------------------------------

// The ground's `1 / w` (f / D, D its distance along the view) where it is at least half
// opaque, max-blended into a scene's view depth as a card's and a model's are; 0, which
// loses to anything, where the ray misses the plane, the camera is below it or it has
// faded under half.
@fragment
fn fs_depth(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = frag.xy;
    let f = max(u.forward.w, 1e-3);
    let d = u.right.xyz * (p.x - u.right.w) + u.down.xyz * (p.y - u.down.w) + u.forward.xyz * f;
    if u.eye.y >= 0.0 || d.y <= 1e-6 {
        return vec4<f32>(0.0);
    }
    let t = -u.eye.y / d.y;
    let across = length(d.xz) * t;
    let far = across / max(u.look.z, 1.0);
    let alpha = (1.0 - smoothstep(0.55, 1.0, far)) * clamp(u.look.w, 0.0, 1.0);
    if alpha < 0.5 || t <= 0.0 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(1.0 / t, 0.0, 0.0, 0.0);
}
