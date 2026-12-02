//! AV1 render size for a padded stream (#2058): AMD's AMF AV1 encoder codes a 1080-line
//! picture as 1082 lines, even with its alignment mode set to "no restrictions", and
//! signals no render size, so a decoder shows the encoder's two rows of padding.
//! [`RenderSize`] writes the picture's size into each frame header as its
//! `render_size()`, so a decoder that honours it shows only the picture.
//!
//! A frame header's `render_and_frame_size_different` bit, 0 from the encoder, becomes 1
//! followed by `render_width_minus_1` and `render_height_minus_1` (16 bits each): one bit
//! replaced by 33, so everything after it moves by exactly four bytes and keeps its place
//! within a byte. The rest of the header, its byte alignment and the tile data are copied
//! unchanged, and the OBU's size grows by four. Only the header up to `render_size()` is
//! read (AV1 specification §5.9), with the sequence header fields it depends on (§5.5).
//! A frame whose header takes its size from a reference frame (`found_ref`) inherits the
//! reference's render size and is left as it is. Anything this reader doesn't follow (a
//! frame header it can't read, superres, a render size already set) is left as it is too.

/// OBU types (AV1 §6.2.2).
const OBU_SEQUENCE_HEADER: u8 = 1;
const OBU_FRAME_HEADER: u8 = 3;
const OBU_FRAME: u8 = 6;
const OBU_REDUNDANT_FRAME_HEADER: u8 = 7;

/// Frame types (AV1 §6.8.2).
const KEY_FRAME: u32 = 0;
const INTRA_ONLY_FRAME: u32 = 2;
const SWITCH_FRAME: u32 = 3;

/// `SELECT_SCREEN_CONTENT_TOOLS` and `SELECT_INTEGER_MV`.
const SELECT: u32 = 2;

/// Writes the picture's size into a padded AV1 stream's frame headers.
#[derive(Debug)]
pub(crate) struct RenderSize {
    width: u32,
    height: u32,
    sequence: Option<Sequence>,
}

impl RenderSize {
    /// For a stream whose pictures are `width` by `height`.
    pub(crate) fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            sequence: None,
        }
    }

    /// `tu`, a temporal unit of low-overhead OBUs, with the picture's render size in
    /// each frame header coded larger than the picture, or `None` when nothing changes.
    /// A sequence header in it is read first and kept for the units after it.
    pub(crate) fn apply(&mut self, tu: &[u8]) -> Option<Vec<u8>> {
        let mut out: Option<Vec<u8>> = None;
        let mut pos = 0;
        while pos < tu.len() {
            let obu = Obu::read(tu, pos)?;
            let payload = &tu[obu.payload.clone()];
            let rewritten = match obu.kind {
                OBU_SEQUENCE_HEADER => {
                    self.sequence = Sequence::read(payload);
                    None
                }
                OBU_FRAME_HEADER | OBU_FRAME | OBU_REDUNDANT_FRAME_HEADER => self
                    .sequence
                    .as_ref()
                    .and_then(|seq| render_bit(seq, payload, obu.temporal, obu.spatial))
                    .filter(|at| at.width > self.width || at.height > self.height)
                    .filter(|at| at.width >= self.width && at.height >= self.height)
                    .map(|at| insert(payload, at.bit, self.width, self.height)),
                _ => None,
            };
            match (rewritten, &mut out) {
                (Some(payload), out) => {
                    let out = out.get_or_insert_with(|| tu[..pos].to_vec());
                    out.extend_from_slice(&tu[pos..obu.header_end]);
                    if obu.sized {
                        write_leb128(out, payload.len() as u64);
                    }
                    out.extend_from_slice(&payload);
                }
                (None, Some(out)) => out.extend_from_slice(&tu[pos..obu.payload.end]),
                (None, None) => {}
            }
            pos = obu.payload.end;
        }
        out
    }
}

/// One OBU's place in a temporal unit.
struct Obu {
    kind: u8,
    temporal: u32,
    spatial: u32,
    /// Where its header (one or two bytes) ends, before any size field.
    header_end: usize,
    /// Whether it has a size field.
    sized: bool,
    payload: std::ops::Range<usize>,
}

impl Obu {
    fn read(data: &[u8], pos: usize) -> Option<Self> {
        let first = *data.get(pos)?;
        if first & 0x80 != 0 {
            return None;
        }
        let kind = (first >> 3) & 0x0F;
        let extension = first & 0x04 != 0;
        let sized = first & 0x02 != 0;
        let mut at = pos + 1;
        let (mut temporal, mut spatial) = (0, 0);
        if extension {
            let ext = *data.get(at)?;
            temporal = u32::from(ext >> 5);
            spatial = u32::from((ext >> 3) & 0x03);
            at += 1;
        }
        let header_end = at;
        let size = if sized {
            let (size, used) = read_leb128(data.get(at..)?)?;
            at += used;
            usize::try_from(size).ok()?
        } else {
            data.len().checked_sub(at)?
        };
        let end = at.checked_add(size).filter(|end| *end <= data.len())?;
        Some(Self {
            kind,
            temporal,
            spatial,
            header_end,
            sized,
            payload: at..end,
        })
    }
}

/// The sequence header fields a frame header's start depends on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Sequence {
    reduced_still_picture_header: bool,
    equal_picture_interval: bool,
    decoder_model_info_present: bool,
    buffer_removal_time_length: u32,
    frame_presentation_time_length: u32,
    /// Each operating point's `operating_point_idc`, and whether it has a decoder model.
    operating_points: Vec<(u32, bool)>,
    frame_width_bits: u32,
    frame_height_bits: u32,
    max_frame_width: u32,
    max_frame_height: u32,
    frame_id_numbers_present: bool,
    delta_frame_id_length: u32,
    frame_id_length: u32,
    force_screen_content_tools: u32,
    force_integer_mv: u32,
    enable_order_hint: bool,
    order_hint_bits: u32,
    enable_superres: bool,
}

impl Sequence {
    /// `sequence_header_obu()` up to `enable_superres` (AV1 §5.5.1).
    fn read(payload: &[u8]) -> Option<Self> {
        let mut r = Bits::new(payload);
        let mut s = Sequence::default();
        r.read(3)?; // seq_profile
        r.read(1)?; // still_picture
        s.reduced_still_picture_header = r.flag()?;
        if s.reduced_still_picture_header {
            r.read(5)?; // seq_level_idx[0]
            s.operating_points.push((0, false));
        } else {
            let mut buffer_delay_length = 0;
            if r.flag()? {
                // timing_info_present_flag
                r.read(32)?; // num_units_in_display_tick
                r.read(32)?; // time_scale
                s.equal_picture_interval = r.flag()?;
                if s.equal_picture_interval {
                    r.uvlc()?; // num_ticks_per_picture_minus_1
                }
                s.decoder_model_info_present = r.flag()?;
                if s.decoder_model_info_present {
                    buffer_delay_length = r.read(5)? + 1;
                    r.read(32)?; // num_units_in_decoding_tick
                    s.buffer_removal_time_length = r.read(5)? + 1;
                    s.frame_presentation_time_length = r.read(5)? + 1;
                }
            }
            let initial_display_delay_present = r.flag()?;
            let count = r.read(5)? + 1;
            for _ in 0..count {
                let idc = r.read(12)?;
                let level = r.read(5)?;
                if level > 7 {
                    r.read(1)?; // seq_tier
                }
                let mut model = false;
                if s.decoder_model_info_present {
                    model = r.flag()?;
                    if model {
                        // decoder_buffer_delay, encoder_buffer_delay, low_delay_mode_flag
                        r.read(buffer_delay_length)?;
                        r.read(buffer_delay_length)?;
                        r.read(1)?;
                    }
                }
                if initial_display_delay_present && r.flag()? {
                    r.read(4)?; // initial_display_delay_minus_1
                }
                s.operating_points.push((idc, model));
            }
        }
        s.frame_width_bits = r.read(4)? + 1;
        s.frame_height_bits = r.read(4)? + 1;
        s.max_frame_width = r.read(s.frame_width_bits)? + 1;
        s.max_frame_height = r.read(s.frame_height_bits)? + 1;
        if !s.reduced_still_picture_header {
            s.frame_id_numbers_present = r.flag()?;
        }
        if s.frame_id_numbers_present {
            s.delta_frame_id_length = r.read(4)? + 2;
            s.frame_id_length = r.read(3)? + 1 + s.delta_frame_id_length;
        }
        r.read(3)?; // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
        if s.reduced_still_picture_header {
            s.force_screen_content_tools = SELECT;
            s.force_integer_mv = SELECT;
        } else {
            // enable_interintra_compound, enable_masked_compound, enable_warped_motion,
            // enable_dual_filter
            r.read(4)?;
            s.enable_order_hint = r.flag()?;
            if s.enable_order_hint {
                r.read(2)?; // enable_jnt_comp, enable_ref_frame_mvs
            }
            s.force_screen_content_tools = if r.flag()? { SELECT } else { r.read(1)? };
            s.force_integer_mv = if s.force_screen_content_tools > 0 {
                if r.flag()? { SELECT } else { r.read(1)? }
            } else {
                SELECT
            };
            if s.enable_order_hint {
                s.order_hint_bits = r.read(3)? + 1;
            }
        }
        s.enable_superres = r.flag()?;
        Some(s)
    }
}

/// Where a frame header's `render_and_frame_size_different` bit is, and the frame's
/// coded size.
#[derive(Debug, PartialEq, Eq)]
struct RenderBit {
    bit: usize,
    width: u32,
    height: u32,
}

/// The place of the frame header's `render_and_frame_size_different` in `payload`, when
/// it is 0 and the header sets the frame's size itself, not from a reference and without
/// superres (`uncompressed_header()`, AV1 §5.9.2). `temporal` and `spatial` are the
/// OBU's IDs.
fn render_bit(seq: &Sequence, payload: &[u8], temporal: u32, spatial: u32) -> Option<RenderBit> {
    let mut r = Bits::new(payload);
    let (frame_type, show_frame, error_resilient_mode);
    if seq.reduced_still_picture_header {
        (frame_type, show_frame, error_resilient_mode) = (KEY_FRAME, true, true);
    } else {
        if r.flag()? {
            // show_existing_frame: no frame size of its own.
            return None;
        }
        frame_type = r.read(2)?;
        show_frame = r.flag()?;
        if show_frame && seq.decoder_model_info_present && !seq.equal_picture_interval {
            r.read(seq.frame_presentation_time_length)?; // temporal_point_info()
        }
        if !show_frame {
            r.read(1)?; // showable_frame
        }
        error_resilient_mode =
            if frame_type == SWITCH_FRAME || (frame_type == KEY_FRAME && show_frame) {
                true
            } else {
                r.flag()?
            };
    }
    let intra = frame_type == KEY_FRAME || frame_type == INTRA_ONLY_FRAME;
    r.read(1)?; // disable_cdf_update
    let screen_content_tools = if seq.force_screen_content_tools == SELECT {
        r.read(1)?
    } else {
        seq.force_screen_content_tools
    };
    if screen_content_tools > 0 && seq.force_integer_mv == SELECT {
        r.read(1)?; // force_integer_mv
    }
    if seq.frame_id_numbers_present {
        r.read(seq.frame_id_length)?; // current_frame_id
    }
    let frame_size_override = if frame_type == SWITCH_FRAME {
        true
    } else if seq.reduced_still_picture_header {
        false
    } else {
        r.flag()?
    };
    r.read(seq.order_hint_bits)?; // order_hint
    if !(intra || error_resilient_mode) {
        r.read(3)?; // primary_ref_frame
    }
    if seq.decoder_model_info_present && r.flag()? {
        // buffer_removal_time_present_flag
        for &(idc, model) in &seq.operating_points {
            if !model {
                continue;
            }
            let in_temporal = (idc >> temporal) & 1 == 1;
            let in_spatial = (idc >> (spatial + 8)) & 1 == 1;
            if idc == 0 || (in_temporal && in_spatial) {
                r.read(seq.buffer_removal_time_length)?; // buffer_removal_time
            }
        }
    }
    let refresh_frame_flags =
        if frame_type == SWITCH_FRAME || (frame_type == KEY_FRAME && show_frame) {
            0xFF
        } else {
            r.read(8)?
        };
    if (!intra || refresh_frame_flags != 0xFF) && error_resilient_mode && seq.enable_order_hint {
        for _ in 0..8 {
            r.read(seq.order_hint_bits)?; // ref_order_hint[i]
        }
    }
    if !intra {
        let short_signaling = seq.enable_order_hint && r.flag()?;
        if short_signaling {
            r.read(6)?; // last_frame_idx, gold_frame_idx
        }
        for _ in 0..7 {
            if !short_signaling {
                r.read(3)?; // ref_frame_idx[i]
            }
            if seq.frame_id_numbers_present {
                r.read(seq.delta_frame_id_length)?; // delta_frame_id_minus_1
            }
        }
        if frame_size_override && !error_resilient_mode {
            // frame_size_with_refs(): a size found in a reference brings its render size.
            for _ in 0..7 {
                if r.flag()? {
                    return None;
                }
            }
        }
    }
    // frame_size()
    let (width, height) = if frame_size_override {
        (
            r.read(seq.frame_width_bits)? + 1,
            r.read(seq.frame_height_bits)? + 1,
        )
    } else {
        (seq.max_frame_width, seq.max_frame_height)
    };
    if seq.enable_superres && r.flag()? {
        // use_superres: the coded width isn't the frame's.
        return None;
    }
    // render_size()
    let bit = r.pos;
    if r.flag()? {
        return None;
    }
    Some(RenderBit { bit, width, height })
}

/// `payload` with its bit at `bit` (a 0) replaced by 1, `width - 1` and `height - 1`.
fn insert(payload: &[u8], bit: usize, width: u32, height: u32) -> Vec<u8> {
    let mut w = Writer::default();
    let byte = bit / 8;
    w.bytes.extend_from_slice(&payload[..byte]);
    let current = payload[byte];
    for i in 0..bit % 8 {
        w.push(u32::from(current >> (7 - i)) & 1, 1);
    }
    w.push(1, 1);
    w.push(width.saturating_sub(1) & 0xFFFF, 16);
    w.push(height.saturating_sub(1) & 0xFFFF, 16);
    for i in bit % 8 + 1..8 {
        w.push(u32::from(current >> (7 - i)) & 1, 1);
    }
    // One bit became 33: the writer is back on a byte boundary, four bytes on.
    debug_assert_eq!(w.filled, 0);
    w.bytes.extend_from_slice(&payload[byte + 1..]);
    w.bytes
}

/// A big-endian bit reader.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// `n` bits (at most 32), or `None` past the end.
    fn read(&mut self, n: u32) -> Option<u32> {
        debug_assert!(n <= 32, "a read of {n} bits");
        let mut value = 0u64;
        for _ in 0..n {
            let byte = *self.data.get(self.pos / 8)?;
            let bit = (byte >> (7 - self.pos % 8)) & 1;
            value = (value << 1) | u64::from(bit);
            self.pos += 1;
        }
        u32::try_from(value).ok()
    }

    fn flag(&mut self) -> Option<bool> {
        self.read(1).map(|bit| bit == 1)
    }

    /// `uvlc()`, read past only.
    fn uvlc(&mut self) -> Option<()> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros >= 32 {
                return Some(());
            }
        }
        self.read(zeros).map(|_| ())
    }
}

/// A big-endian bit writer.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    current: u8,
    filled: u32,
}

impl Writer {
    fn push(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            self.current = (self.current << 1) | ((value >> i) & 1) as u8;
            self.filled += 1;
            if self.filled == 8 {
                self.bytes.push(self.current);
                self.current = 0;
                self.filled = 0;
            }
        }
    }
}

fn read_leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (i, byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn write_leb128(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bits from a string of 0s and 1s (spaces ignored), padded with trailing bits.
    fn bits(text: &str) -> Vec<u8> {
        let mut w = Writer::default();
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            w.push(u32::from(c == '1'), 1);
        }
        w.push(1, 1);
        while w.filled != 0 {
            w.push(0, 1);
        }
        w.bytes
    }

    fn obu(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![(kind << 3) | 0x02];
        write_leb128(&mut out, payload.len() as u64);
        out.extend_from_slice(payload);
        out
    }

    /// A sequence header as AMF writes one for a 1920x1080 canvas, as far as the frame
    /// headers need: Main profile, not reduced, no timing info, one operating point at
    /// level 4.0 (main tier), 11-bit sizes coding 1920x1082, no frame IDs, order hints of 7 bits,
    /// screen content tools off, no superres.
    fn sequence_1082() -> Vec<u8> {
        bits(
            "000 0 0 \
             0 \
             0 00000 000000000000 01000 0 \
             1010 1010 11101111111 10000111001 \
             0 \
             000 \
             0000 1 00 \
             0 0 \
             110 \
             0 0 0 \
             0 0 0 0 00",
        )
    }

    /// A shown key frame's header: not show_existing, KEY, shown, disable_cdf_update 0,
    /// no size override, order hint 0, then frame_size() (from the sequence) and
    /// render_and_frame_size_different 0, then a stand-in for the rest of the header.
    fn key_header() -> Vec<u8> {
        bits("0 00 1 0 0 0000000 0 1011001110001111")
    }

    /// An inter frame's header: INTER, shown, error_resilient 0, cdf 0, no override,
    /// order hint 1, primary_ref_frame 0, refresh 0x01, no short signaling, seven
    /// ref_frame_idx, then frame_size() and render 0, then a stand-in.
    fn inter_header() -> Vec<u8> {
        bits(
            "0 01 1 0 0 0 0000001 000 00000001 0 \
             000 000 000 000 000 000 000 0 1100101",
        )
    }

    #[test]
    fn the_sequence_header_is_read() {
        let seq = Sequence::read(&sequence_1082()).unwrap();
        assert_eq!((seq.max_frame_width, seq.max_frame_height), (1920, 1082));
        assert_eq!(seq.order_hint_bits, 7);
        assert!(seq.enable_order_hint && !seq.enable_superres);
        assert_eq!(seq.force_screen_content_tools, 0);
    }

    #[test]
    fn the_render_bit_is_found_in_key_and_inter_frames() {
        let seq = Sequence::read(&sequence_1082()).unwrap();
        let key = render_bit(&seq, &key_header(), 0, 0).unwrap();
        // show_existing 1, frame_type 2, show_frame 1, cdf 1, override 1, order hint 7.
        assert_eq!(key.bit, 13);
        assert_eq!((key.width, key.height), (1920, 1082));
        let inter = render_bit(&seq, &inter_header(), 0, 0).unwrap();
        // ... + error_resilient 1, primary_ref_frame 3, refresh 8, short 1, refs 21.
        assert_eq!(inter.bit, 13 + 1 + 3 + 8 + 1 + 21);
    }

    /// #2058: a 1920x1082 key frame and an inter frame get a render size of 1920x1080;
    /// the bits after it are the same, four bytes on.
    #[test]
    fn a_padded_frame_gets_the_pictures_render_size() {
        let mut tu = vec![0x12, 0x00];
        tu.extend(obu(OBU_SEQUENCE_HEADER, &sequence_1082()));
        let key = key_header();
        tu.extend(obu(OBU_FRAME, &key));
        let mut render = RenderSize::new(1920, 1080);
        let out = render.apply(&tu).expect("rewritten");
        let at = 2 + obu(OBU_SEQUENCE_HEADER, &sequence_1082()).len();
        assert_eq!(
            &out[..at],
            &tu[..at],
            "the delimiter and sequence header unchanged"
        );
        assert_eq!(out[at], tu[at], "the OBU header");
        assert_eq!(
            usize::from(out[at + 1]),
            key.len() + 4,
            "the size grew by four"
        );
        let payload = &out[at + 2..];
        let mut r = Bits::new(payload);
        r.read(13).unwrap();
        assert_eq!(r.read(1), Some(1), "render_and_frame_size_different");
        assert_eq!(r.read(16), Some(1919));
        assert_eq!(r.read(16), Some(1079));
        // The rest of the header, as it was.
        let mut old = Bits::new(&key);
        old.read(14).unwrap();
        while old.pos < key.len() * 8 {
            assert_eq!(r.read(1), old.read(1), "bit {}", old.pos);
        }
        assert_eq!(r.pos, payload.len() * 8);

        // An inter frame after it, in its own unit, uses the kept sequence header.
        let inter = inter_header();
        let mut tu = vec![0x12, 0x00];
        tu.extend(obu(OBU_FRAME, &inter));
        let out = render.apply(&tu).expect("rewritten");
        assert_eq!(out.len(), tu.len() + 4);
        let mut r = Bits::new(&out[4..]);
        // The 47 bits before it (see the_render_bit_is_found_in_key_and_inter_frames).
        r.pos = 47;
        assert_eq!(r.read(1), Some(1), "render_and_frame_size_different");
        assert_eq!(r.read(16), Some(1919));
        assert_eq!(r.read(16), Some(1079));
    }

    #[test]
    fn an_exact_or_unknown_stream_is_left_alone() {
        let mut tu = vec![0x12, 0x00];
        tu.extend(obu(OBU_SEQUENCE_HEADER, &sequence_1082()));
        tu.extend(obu(OBU_FRAME, &key_header()));
        // A stream coded at the picture's size.
        assert!(RenderSize::new(1920, 1082).apply(&tu).is_none());
        // A picture larger than the frames: nothing to crop.
        assert!(RenderSize::new(1920, 1088).apply(&tu).is_none());
        // A frame before any sequence header.
        let mut lone = vec![0x12, 0x00];
        lone.extend(obu(OBU_FRAME, &key_header()));
        assert!(RenderSize::new(1920, 1080).apply(&lone).is_none());
        // Malformed data.
        assert!(RenderSize::new(1920, 1080).apply(&[0x80, 0x00]).is_none());
    }

    #[test]
    fn a_render_size_already_set_is_kept() {
        let seq = Sequence::read(&sequence_1082()).unwrap();
        let set = bits("0 00 1 0 0 0000000 1 0000011101111111 0000010000110111");
        assert!(render_bit(&seq, &set, 0, 0).is_none());
    }

    #[test]
    fn leb128_round_trips() {
        for value in [0, 1, 127, 128, 300, 16_383, 16_384, 1 << 28] {
            let mut out = Vec::new();
            write_leb128(&mut out, value);
            assert_eq!(read_leb128(&out), Some((value, out.len())));
        }
    }
}
