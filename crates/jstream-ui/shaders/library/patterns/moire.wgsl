// @name Moiré rings
//
// Two sets of concentric rings sliding over each other, making moving interference
// patterns.
//
// @param rings float 10..200 = 60 "Ring density"
// @param speed float 0..2 = 0.4 "Speed"
// @param color color = #e0fbfcff "Colour"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = (in.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let t = sys.time * p.speed;
    let a = uv - vec2<f32>(sin(t) * 0.25, cos(t * 0.7) * 0.15);
    let b = uv + vec2<f32>(sin(t * 0.8) * 0.25, cos(t * 1.3) * 0.15);
    let ra = 0.5 + 0.5 * sin(length(a) * p.rings);
    let rb = 0.5 + 0.5 * sin(length(b) * p.rings);
    let v = ra * rb;
    return vec4<f32>(p.color.rgb * v, 1.0);
}
