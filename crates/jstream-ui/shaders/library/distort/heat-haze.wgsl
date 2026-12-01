// @name Heat haze
//
// The shimmer above a hot road: small, drifting wobbles that grow toward the bottom.
//
// @param strength float 0..0.02 = 0.004 "Strength"
// @param scale float 1..60 = 18 "Scale"
// @param speed float 0..5 = 1.5 "Speed"
// @param falloff float 0..1 = 0.6 "Fade toward the top"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let t = frame.time * p.speed;
    let w = sin(in.uv.y * p.scale * 2.0 + t * 3.0 + sin(in.uv.x * p.scale + t))
        + 0.5 * sin(in.uv.y * p.scale * 5.3 - t * 4.1 + in.uv.x * 7.0);
    let fade = mix(1.0, in.uv.y, p.falloff);
    return src(in.uv + vec2<f32>(w, w * 0.3) * p.strength * fade);
}
