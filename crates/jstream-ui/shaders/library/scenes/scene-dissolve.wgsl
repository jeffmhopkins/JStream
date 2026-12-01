// @name Scene dissolve
//
// A scene breaking up into drifting blocks of pixels and coming back together, on a
// loop or held at any amount.
//
// @param scene scene "Scene"
// @param amount float 0..1 = 0.5 "Amount"
// @param animate bool = true "Animate"
// @param blocks float 8..128 = 40 "Blocks across"

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    var amount = p.amount;
    if (p.animate == 1u) {
        amount = amount * (0.5 - 0.5 * cos(sys.time * 0.8));
    }
    let aspect = sys.size.x / sys.size.y;
    let grid = vec2<f32>(p.blocks, p.blocks / aspect);
    let cell = floor(in.uv * grid);
    let h = hash22(cell);
    // Blocks scatter upward and sideways, the ones with a high hash first.
    let go = smoothstep(h.x * 0.7, h.x * 0.7 + 0.3, amount);
    let off = vec2<f32>((h.y - 0.5) * 0.3, -0.4 - h.x * 0.4) * go;
    let c = scene(in.uv - off);
    return c * (1.0 - go);
}
