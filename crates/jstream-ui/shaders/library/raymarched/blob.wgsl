// @name Morphing blob
//
// A glossy sphere that ripples and breathes, its surface pushed in and out by moving
// waves.
//
// @size 1280x720
// @param speed float 0..4 = 1 "Speed"
// @param wobble float 0..0.5 = 0.2 "Wobble"
// @param color color = #4cc9f0ff "Colour"
// @param background color = #10002bff "Background"

fn map(p: vec3<f32>) -> f32 {
    let t = sys.time * p_speed();
    let w = sin(p.x * 4.0 + t) * sin(p.y * 4.0 + t * 1.3) * sin(p.z * 4.0 + t * 0.7);
    return length(p) - 1.0 - w * p_wobble();
}

fn p_speed() -> f32 { return p.speed; }
fn p_wobble() -> f32 { return p.wobble; }

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let aspect = sys.size.x / sys.size.y;
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, 0.5 - in.uv.y);
    let ro = vec3<f32>(0.0, 0.0, -3.5);
    let rd = normalize(vec3<f32>(uv, 1.5));
    var d = 0.0;
    var hit = false;
    for (var i = 0; i < 80; i++) {
        let h = map(ro + rd * d);
        if (h < 0.001) {
            hit = true;
            break;
        }
        d = d + h * 0.7;
        if (d > 8.0) {
            break;
        }
    }
    var c = p.background.rgb * (1.0 - length(uv) * 0.6);
    if (hit) {
        let pos = ro + rd * d;
        let e = vec2<f32>(0.001, 0.0);
        let n = normalize(vec3<f32>(
            map(pos + e.xyy) - map(pos - e.xyy),
            map(pos + e.yxy) - map(pos - e.yxy),
            map(pos + e.yyx) - map(pos - e.yyx),
        ));
        let l = normalize(vec3<f32>(-0.5, 0.7, -0.6));
        let diff = max(dot(n, l), 0.0);
        let spec = pow(max(dot(reflect(rd, n), l), 0.0), 48.0);
        let fres = pow(1.0 - max(dot(-rd, n), 0.0), 3.0);
        c = p.color.rgb * (0.1 + diff) + vec3<f32>(spec) + fres * vec3<f32>(0.6, 0.3, 1.0) * 0.6;
    }
    return vec4<f32>(c, 1.0);
}
