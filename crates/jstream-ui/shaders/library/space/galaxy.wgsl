// @name Spiral galaxy
//
// A spiral galaxy turning slowly: a bright core, dusty arms and a field of stars.
//
// @param arms int 1..6 = 2 "Arms"
// @param speed float 0..1 = 0.05 "Spin"
// @param tilt float 0..0.8 = 0.4 "Tilt"
// @param core color = #fff1c1ff "Core colour"
// @param arm color = #6fa8ffff "Arm colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    var uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0) * 2.2;
    uv.y = uv.y / (1.0 - p.tilt);
    let r = length(uv);
    let a = atan2(uv.y, uv.x);
    // Log spiral: angle falls with log(r) along an arm.
    let spiral = a * f32(p.arms) - log(r + 1e-3) * 4.0 - sys.time * p.speed * 6.2831853;
    let arms = pow(0.5 + 0.5 * cos(spiral), 3.0);
    let dust = fbm(uv * 4.0 + vec2<f32>(sys.time * 0.02, 0.0), 5);
    let disc = exp(-r * 2.0);
    var c = p.arm.rgb * arms * disc * (0.6 + dust) * 1.5;
    c = c + p.core.rgb * exp(-r * 9.0) * 2.0;
    let h = hash12(floor(in.uv * sys.size / 2.0));
    c = c + vec3<f32>(step(0.997, h)) * (0.5 + arms);
    return vec4<f32>(c, 1.0);
}
