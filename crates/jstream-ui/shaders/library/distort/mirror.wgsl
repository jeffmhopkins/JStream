// @name Mirror
//
// Reflects one half of the picture onto the other.
//
// @param axis enum left|right|top|bottom|quad = left "Keep"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    var uv = in.uv;
    switch (p.axis) {
        case 0u: { uv.x = 0.5 - abs(uv.x - 0.5); }
        case 1u: { uv.x = 0.5 + abs(uv.x - 0.5); }
        case 2u: { uv.y = 0.5 - abs(uv.y - 0.5); }
        case 3u: { uv.y = 0.5 + abs(uv.y - 0.5); }
        default: { uv = 0.5 - abs(uv - 0.5); }
    }
    return src(uv);
}
