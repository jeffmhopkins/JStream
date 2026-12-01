// @name Tunnel
//
// Rushing down an endless tunnel of glowing rings and stripes.
//
// @param speed float 0..4 = 1 "Speed"
// @param twist float -2..2 = 0.3 "Twist"
// @param color color = #00f5d4ff "Colour"
// @param rings float 1..20 = 8 "Rings"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let r = max(length(uv), 1e-3);
    let a = atan2(uv.y, uv.x) / 6.2831853;
    let depth = 0.3 / r + sys.time * p.speed;
    let ang = a + p.twist * depth * 0.1 + sys.time * 0.05;
    let ring = smoothstep(0.85, 1.0, abs(sin(depth * p.rings * 0.5)));
    let stripe = smoothstep(0.7, 1.0, abs(sin(ang * 6.2831853 * 6.0)));
    let fog = clamp(r * 2.5, 0.0, 1.0);
    let hue = 0.5 + 0.5 * cos(6.2831853 * (depth * 0.05 + vec3<f32>(0.0, 0.33, 0.67)));
    let c = (p.color.rgb * ring + hue * stripe * 0.4) * fog;
    return vec4<f32>(c, 1.0);
}
