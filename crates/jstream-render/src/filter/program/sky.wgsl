// Sky helpers for shader sources (ADR-0307): a source drawn as an equirectangular
// panorama, which an environment light reads as its sky, finds each pixel's direction
// with `sky_dir` and draws what is seen that way. They are the inverse of how the sky
// backdrop and a model's reflections read a panorama, so what a shader draws toward a
// direction is what a camera looking that way sees.
//
// A direction here has y up, unlike a 3D scene's own coordinates (y down): x is right,
// y up and z toward the viewer, so -z is straight ahead, the panorama's centre.

// The direction, unit length, that the panorama pixel at `uv` shows: (0.5, 0.5) is
// straight ahead (-z), the top row straight up, the bottom row straight down, and
// u = 0.75 is right (+x).
fn sky_dir(uv: vec2<f32>) -> vec3<f32> {
    let lon = (uv.x - 0.5) * 6.28318530718;
    let lat = (0.5 - uv.y) * 3.14159265359;
    let c = cos(lat);
    return vec3<f32>(c * sin(lon), sin(lat), -c * cos(lon));
}

// Where in the panorama the direction `d` is: the inverse of `sky_dir`. `d` need not be
// unit length; a zero direction is straight ahead.
fn sky_uv(d: vec3<f32>) -> vec2<f32> {
    // Straight ahead is returned outright rather than worked out with atan2 and asin,
    // whose approximations put it a little off on some GPUs (WARP), and normalize is
    // never asked for a zero vector.
    if dot(d, d) <= 0.0 {
        return vec2<f32>(0.5, 0.5);
    }
    let n = normalize(d);
    let u = 0.5 + atan2(n.x, -n.z) / 6.28318530718;
    let v = 0.5 - asin(clamp(n.y, -1.0, 1.0)) / 3.14159265359;
    return vec2<f32>(u, v);
}
