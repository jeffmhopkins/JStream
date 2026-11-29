// Bakes the volumetric fog's noise lattice (`lattice.wgsl` before it), drawn once into a
// 520 by 520 texture with the shader-source prelude and no inputs. The 64 slices of
// z are tiles of 65 by 65 texels, 8 to a row: texel (x, y) of tile z holds in red the
// lattice at (x, y, z) and in green at (x, y, z + 1), x and y wrapping at 64, so the 65th
// column and row repeat the first and a linear read between any two neighbours stays
// inside its tile.

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.pos.xy);
    let tile = px / 65;
    let at = px - tile * 65;
    let z = tile.y * 8 + tile.x;
    return vec4<f32>(
        lattice(vec3<i32>(at, z)),
        lattice(vec3<i32>(at, z + 1)),
        0.0,
        1.0,
    );
}
