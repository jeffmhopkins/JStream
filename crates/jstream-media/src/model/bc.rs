//! Block compression of a model's textures: BC1 for a texture whose every texel is
//! opaque, BC3 for one with alpha and BC5 for a normal map, each 4 × 4 block of texels in
//! 8 or 16 bytes where it held 64 (one eighth or one quarter of the memory), as every
//! desktop GPU samples them natively (ADR-0269).
//!
//! The colour of a block is fit along the main axis its texels spread on (the covariance's
//! largest eigenvector, by power iteration), its two ends at the texels' furthest
//! projections, rounded to 5:6:5, and each texel takes the nearest of the four colours
//! those ends give. A single channel (BC3's alpha, each of BC5's two) takes its block's
//! least and greatest value as its ends and the nearest of their eight steps. A texel's
//! code values are fit as they are (sRGB-encoded for a colour texture), as a GPU decodes
//! them before it filters.
//!
//! The decoders give back what a GPU would sample, for a device that samples no BC
//! texture and for tests.

/// Bytes of a BC1 block.
pub(crate) const BC1_BLOCK: usize = 8;
/// Bytes of a BC3 or BC5 block.
pub(crate) const BC3_BLOCK: usize = 16;

/// The block formats a model's texture may be held in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Block {
    /// Colour, opaque.
    Bc1,
    /// Colour with alpha.
    Bc3,
    /// Two channels, red and green: a normal map's x and y.
    Bc5,
}

impl Block {
    /// Bytes of one block.
    pub(crate) fn bytes(self) -> usize {
        match self {
            Block::Bc1 => BC1_BLOCK,
            Block::Bc3 | Block::Bc5 => BC3_BLOCK,
        }
    }
}

/// `rgba` (`width` × `height` texels of RGBA8, row after row) compressed as `format`. A
/// block past an edge repeats the edge's texels. A large level's rows of blocks are
/// shared among the machine's cores, each writing its own part of the output.
pub(crate) fn compress(rgba: &[u8], width: u32, height: u32, format: Block) -> Vec<u8> {
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let row_bytes = bw as usize * format.bytes();
    let mut out = vec![0u8; row_bytes * bh as usize];
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    // Below 64 rows of blocks (a 256-texel side) a thread costs more than it saves.
    let rows_each = if threads > 1 && bh >= 64 {
        (bh as usize).div_ceil(threads)
    } else {
        bh as usize
    };
    std::thread::scope(|scope| {
        for (part, chunk) in out.chunks_mut(rows_each * row_bytes).enumerate() {
            let first = (part * rows_each) as u32;
            if rows_each == bh as usize {
                compress_rows(rgba, width, height, format, first, chunk);
            } else {
                scope.spawn(move || compress_rows(rgba, width, height, format, first, chunk));
            }
        }
    });
    out
}

/// Rows of blocks from `first` down, into `out` (whole rows of blocks).
fn compress_rows(rgba: &[u8], width: u32, height: u32, format: Block, first: u32, out: &mut [u8]) {
    let bw = width.div_ceil(4);
    let mut block = [[0u8; 4]; 16];
    for (index, at_out) in out.chunks_exact_mut(format.bytes()).enumerate() {
        let (bx, by) = (index as u32 % bw, first + index as u32 / bw);
        for (i, texel) in block.iter_mut().enumerate() {
            let x = (bx * 4 + (i % 4) as u32).min(width - 1);
            let y = (by * 4 + (i / 4) as u32).min(height - 1);
            let at = ((y * width + x) * 4) as usize;
            texel.copy_from_slice(&rgba[at..at + 4]);
        }
        match format {
            Block::Bc1 => at_out.copy_from_slice(&colour_block(&block)),
            Block::Bc3 => {
                at_out[..8].copy_from_slice(&channel_block(&block, 3));
                at_out[8..].copy_from_slice(&colour_block(&block));
            }
            Block::Bc5 => {
                at_out[..8].copy_from_slice(&channel_block(&block, 0));
                at_out[8..].copy_from_slice(&channel_block(&block, 1));
            }
        }
    }
}

/// `blocks` (a `width` × `height` level held as `format`) decoded to RGBA8, as a GPU
/// samples it. A BC5 texel's blue is the z its red and green leave a unit normal, and
/// its alpha is opaque.
pub(crate) fn decompress(blocks: &[u8], width: u32, height: u32, format: Block) -> Vec<u8> {
    let bw = width.div_ceil(4);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for (index, block) in blocks.chunks_exact(format.bytes()).enumerate() {
        let (bx, by) = (index as u32 % bw, index as u32 / bw);
        let texels: [[u8; 4]; 16] = match format {
            Block::Bc1 => {
                let colour = decode_colour(block);
                std::array::from_fn(|i| [colour[i][0], colour[i][1], colour[i][2], 255])
            }
            Block::Bc3 => {
                let alpha = decode_channel(&block[..8]);
                let colour = decode_colour(&block[8..]);
                std::array::from_fn(|i| [colour[i][0], colour[i][1], colour[i][2], alpha[i]])
            }
            Block::Bc5 => {
                let (red, green) = (decode_channel(&block[..8]), decode_channel(&block[8..]));
                std::array::from_fn(|i| {
                    let unit = |v: u8| f32::from(v) / 255.0 * 2.0 - 1.0;
                    let (x, y) = (unit(red[i]), unit(green[i]));
                    let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                    [
                        red[i],
                        green[i],
                        ((z + 1.0) / 2.0 * 255.0).round() as u8,
                        255,
                    ]
                })
            }
        };
        for (i, texel) in texels.iter().enumerate() {
            let (x, y) = (bx * 4 + (i % 4) as u32, by * 4 + (i / 4) as u32);
            if x < width && y < height {
                let at = ((y * width + x) * 4) as usize;
                out[at..at + 4].copy_from_slice(texel);
            }
        }
    }
    out
}

/// Whether every texel of `rgba` is opaque.
pub(crate) fn opaque(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).all(|texel| texel[3] == 255)
}

fn to_565(c: [f32; 3]) -> u16 {
    let q = |v: f32, max: f32| (v.clamp(0.0, 255.0) / 255.0 * max).round() as u16;
    (q(c[0], 31.0) << 11) | (q(c[1], 63.0) << 5) | q(c[2], 31.0)
}

fn from_565(c: u16) -> [f32; 3] {
    let e = |v: u16, max: f32| f32::from(v) * 255.0 / max;
    [e(c >> 11, 31.0), e((c >> 5) & 63, 63.0), e(c & 31, 31.0)]
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]) * (a[i] - b[i])).sum()
}

/// The index of the least of `distances`, the first of equal ones. Each distance is
/// finite and not negative.
fn nearest<const N: usize>(distances: [f32; N]) -> u32 {
    let mut best = 0;
    for (at, d) in distances.iter().enumerate().skip(1) {
        if *d < distances[best] {
            best = at;
        }
    }
    best as u32
}

/// A block's colour, in BC1's four-colour mode.
fn colour_block(block: &[[u8; 4]; 16]) -> [u8; 8] {
    let texels = block.map(|t| [f32::from(t[0]), f32::from(t[1]), f32::from(t[2])]);
    let mean = texels
        .iter()
        .fold([0.0f32; 3], |s, t| [s[0] + t[0], s[1] + t[1], s[2] + t[2]])
        .map(|v| v / 16.0);
    let mut cov = [[0.0f32; 3]; 3];
    for t in &texels {
        let d = [t[0] - mean[0], t[1] - mean[1], t[2] - mean[2]];
        for (i, row) in cov.iter_mut().enumerate() {
            for (j, c) in row.iter_mut().enumerate() {
                *c += d[i] * d[j];
            }
        }
    }
    // Started from the covariance's largest row, which leans toward the main axis
    // (a fixed start can be square to it, and stay so).
    let norm = |v: &[f32; 3]| v.iter().map(|c| c * c).sum::<f32>();
    let mut axis = *cov
        .iter()
        .max_by(|a, b| norm(a).total_cmp(&norm(b)))
        .unwrap_or(&[1.0, 1.0, 1.0]);
    for _ in 0..8 {
        let next = [0, 1, 2].map(|i| (0..3).map(|j| cov[i][j] * axis[j]).sum::<f32>());
        let len = next.iter().map(|v| v * v).sum::<f32>().sqrt();
        if len < 1e-6 {
            break;
        }
        axis = next.map(|v| v / len);
    }
    let len = norm(&axis).sqrt();
    axis = if len < 1e-6 {
        [0.0; 3]
    } else {
        axis.map(|v| v / len)
    };
    let along = |t: &[f32; 3]| (0..3).map(|i| (t[i] - mean[i]) * axis[i]).sum::<f32>();
    let (lo, hi) = texels.iter().fold((f32::MAX, f32::MIN), |(lo, hi), t| {
        let p = along(t);
        (lo.min(p), hi.max(p))
    });
    let at = |p: f32| [0, 1, 2].map(|i| mean[i] + axis[i] * p);
    let (mut c0, mut c1) = (to_565(at(hi)), to_565(at(lo)));
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        // Every index 0: the one colour (an equal pair is three-colour mode, where 0 is
        // still the first end).
        return out;
    }
    let (e0, e1) = (from_565(c0), from_565(c1));
    let mix = |a: f32, b: f32| [0, 1, 2].map(|i| (e0[i] * a + e1[i] * b) / 3.0);
    let palette = [e0, e1, mix(2.0, 1.0), mix(1.0, 2.0)];
    let mut indices = 0u32;
    for (i, t) in texels.iter().enumerate() {
        indices |= nearest(palette.map(|p| distance(*t, p))) << (i * 2);
    }
    out[4..8].copy_from_slice(&indices.to_le_bytes());
    out
}

/// One channel of a block (BC3's alpha, or a BC5 channel), as BC4 holds it, in its
/// eight-step mode.
fn channel_block(block: &[[u8; 4]; 16], channel: usize) -> [u8; 8] {
    let (lo, hi) = block.iter().fold((255u8, 0u8), |(lo, hi), t| {
        (lo.min(t[channel]), hi.max(t[channel]))
    });
    let mut out = [0u8; 8];
    out[0] = hi;
    out[1] = lo;
    if hi == lo {
        return out;
    }
    let (a0, a1) = (f32::from(hi), f32::from(lo));
    // Index 0 and 1 are the ends, 2 to 7 the steps between them from a0 toward a1.
    let steps: [f32; 8] = std::array::from_fn(|k| match k as u32 {
        0 => a0,
        1 => a1,
        k => (a0 * (8 - k) as f32 + a1 * (k - 1) as f32) / 7.0,
    });
    let mut bits = 0u64;
    for (i, t) in block.iter().enumerate() {
        let a = f32::from(t[channel]);
        bits |= u64::from(nearest(steps.map(|s| (a - s).abs()))) << (i * 3);
    }
    out[2..8].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

/// One BC1 colour block's 16 texels, rounded to code values.
fn decode_colour(b: &[u8]) -> [[u8; 3]; 16] {
    let c0 = u16::from_le_bytes([b[0], b[1]]);
    let c1 = u16::from_le_bytes([b[2], b[3]]);
    let (e0, e1) = (from_565(c0), from_565(c1));
    let palette = if c0 > c1 {
        let mix = |a: f32, b: f32| [0, 1, 2].map(|i| (e0[i] * a + e1[i] * b) / 3.0);
        [e0, e1, mix(2.0, 1.0), mix(1.0, 2.0)]
    } else {
        let half = [0, 1, 2].map(|i| (e0[i] + e1[i]) / 2.0);
        [e0, e1, half, [0.0; 3]]
    };
    let indices = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    std::array::from_fn(|i| {
        palette[((indices >> (i * 2)) & 3) as usize].map(|v| v.round().clamp(0.0, 255.0) as u8)
    })
}

/// One BC4 channel block's 16 values, rounded.
fn decode_channel(b: &[u8]) -> [u8; 16] {
    let (a0, a1) = (f32::from(b[0]), f32::from(b[1]));
    let mut bytes = [0u8; 8];
    bytes[..6].copy_from_slice(&b[2..8]);
    let bits = u64::from_le_bytes(bytes);
    std::array::from_fn(|i| {
        let k = ((bits >> (i * 3)) & 7) as u32;
        let v = if b[0] > b[1] {
            match k {
                0 => a0,
                1 => a1,
                _ => (a0 * (8 - k) as f32 + a1 * (k - 1) as f32) / 7.0,
            }
        } else {
            // Six-step mode, with 0 and 255 as indices 6 and 7: the encoder never writes
            // it, but a decoder reads it as a GPU does.
            match k {
                0 => a0,
                1 => a1,
                6 => 0.0,
                7 => 255.0,
                _ => (a0 * (6 - k) as f32 + a1 * (k - 1) as f32) / 5.0,
            }
        };
        v.round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::{BC1_BLOCK, BC3_BLOCK, Block, compress, decompress};

    /// A block of one colour comes back as that colour, to 5:6:5's precision, and a
    /// ramp between two colours within half a step of BC1's four along it: its colours
    /// lie on its ends' line, which the fit lays along the texels' own spread (here
    /// square to the grey axis, where a fixed start for the fit would miss it).
    #[test]
    fn a_compressed_block_decodes_near_its_texels() {
        let flat: Vec<u8> = [200u8, 120, 40, 255].repeat(16);
        let out = compress(&flat, 4, 4, Block::Bc1);
        assert_eq!(out.len(), BC1_BLOCK);
        for texel in decompress(&out, 4, 4, Block::Bc1).chunks_exact(4) {
            for (got, want) in texel.iter().zip([200u8, 120, 40, 255]) {
                assert!(got.abs_diff(want) <= 5, "{texel:?}");
            }
        }
        let ramp: Vec<u8> = (0..16u8)
            .flat_map(|i| [i * 16, 255 - i * 16, 64, 255])
            .collect();
        let decoded = decompress(&compress(&ramp, 4, 4, Block::Bc1), 4, 4, Block::Bc1);
        for (i, texel) in decoded.chunks_exact(4).enumerate() {
            let want = [i as u8 * 16, 255 - i as u8 * 16, 64];
            let err = (0..3)
                .map(|c| texel[c].abs_diff(want[c]))
                .max()
                .unwrap_or(0);
            // Four colours span the ramp's 240 code values: a texel is within half a
            // step (40) of one, and a little for 5:6:5.
            assert!(err <= 44, "texel {i}: {texel:?} vs {want:?}");
        }
    }

    /// BC3 keeps a block's alpha within a step of its eight, its ends exact, and its
    /// colour as BC1 does; a texture of odd size compresses in whole blocks, the edge
    /// texels repeated, and decodes to its own size.
    #[test]
    fn alpha_and_odd_sizes_compress_in_whole_blocks() {
        let texels: Vec<u8> = (0..16u8).flat_map(|i| [90, 90, 90, i * 17]).collect();
        let out = compress(&texels, 4, 4, Block::Bc3);
        assert_eq!(out.len(), BC3_BLOCK);
        let decoded = decompress(&out, 4, 4, Block::Bc3);
        for (i, texel) in decoded.chunks_exact(4).enumerate() {
            let want = i as u8 * 17;
            assert!(
                texel[3].abs_diff(want) <= 19,
                "texel {i}: {} vs {want}",
                texel[3]
            );
        }
        assert_eq!((decoded[3], decoded[63]), (0, 255));
        let odd = compress(&[1u8, 2, 3, 255].repeat(6 * 5), 6, 5, Block::Bc1);
        assert_eq!(odd.len(), 4 * BC1_BLOCK);
        assert_eq!(decompress(&odd, 6, 5, Block::Bc1).len(), 6 * 5 * 4);
    }

    /// BC5 keeps a normal map's x and y to within a step of eight per block, each
    /// channel apart, and the decoder gives back the z a unit normal has.
    #[test]
    fn a_normal_map_keeps_its_two_channels() {
        // Normals tilting across the block in x, and down it in y.
        let texels: Vec<u8> = (0..16u32)
            .flat_map(|i| {
                let (x, y) = (100 + (i % 4) * 20, 110 + (i / 4) * 12);
                [x as u8, y as u8, 200, 255]
            })
            .collect();
        let out = compress(&texels, 4, 4, Block::Bc5);
        assert_eq!(out.len(), BC3_BLOCK);
        let decoded = decompress(&out, 4, 4, Block::Bc5);
        for (i, (got, want)) in decoded
            .chunks_exact(4)
            .zip(texels.chunks_exact(4))
            .enumerate()
        {
            // Ends 60 apart in x, 36 in y: within half of one of seven steps.
            assert!(
                got[0].abs_diff(want[0]) <= 5,
                "texel {i} x: {got:?} vs {want:?}"
            );
            assert!(
                got[1].abs_diff(want[1]) <= 3,
                "texel {i} y: {got:?} vs {want:?}"
            );
            let unit = |v: u8| f32::from(v) / 255.0 * 2.0 - 1.0;
            let length =
                (unit(got[0]).powi(2) + unit(got[1]).powi(2) + unit(got[2]).powi(2)).sqrt();
            assert!(
                (length - 1.0).abs() < 0.02,
                "texel {i}: {got:?} is length {length}"
            );
            assert_eq!(got[3], 255);
        }
    }

    /// A level large enough to be shared among threads compresses to the same blocks as
    /// it does a row of blocks at a time.
    #[test]
    fn a_large_level_compresses_as_its_rows_do() {
        let (w, h) = (300u32, 260u32);
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                [
                    (i % 251) as u8,
                    (i / 7 % 253) as u8,
                    (i % 13 * 19) as u8,
                    (i % 5 * 60) as u8,
                ]
            })
            .collect();
        for format in [Block::Bc1, Block::Bc3, Block::Bc5] {
            let whole = compress(&rgba, w, h, format);
            let row_bytes = w.div_ceil(4) as usize * format.bytes();
            let mut rows = vec![0u8; whole.len()];
            for (by, out) in rows.chunks_mut(row_bytes).enumerate() {
                super::compress_rows(&rgba, w, h, format, by as u32, out);
            }
            assert!(whole == rows, "{format:?}");
        }
    }
}
