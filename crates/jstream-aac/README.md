# jstream-aac

<a id="purpose"></a>
## Purpose

JStream's own AAC-LC encoder, which Linux streams and records with; Windows and macOS use
their operating systems' encoders. `jstream-platform-linux` puts it behind the
`AudioEncoder` trait. Layer 0: safe Rust with no C, no `unsafe`, no I/O, and `thiserror`
its only dependency. It encodes only: no decoder ships.

**Licensing.** JStream holds no AAC patent licence. The AAC patent pool is administered by
[Via Licensing Alliance (Via LA)](https://www.via-la.com/licensing-programs/aac/). Nothing
here, in the app or in its docs may say AAC-LC is free of patents. The encoder uses only
the MPEG-2 AAC LC tools listed under Invariants, each technique follows the standard's
informative text or work published before 2003, and a tool outside that list needs a new
maintainer decision first. The decision and its obligations, including when the encoder
is switched off, are [D-023](../../docs/DECISIONS.md#D-023).

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | `Config`, `Error`, `FRAME_LEN`, `DELAY`; the crate docs and an example |
| `encoder.rs` | `Encoder`: input buffering, block switching, M/S, the bit reservoir and the `raw_data_block` syntax |
| `mdct.rs` | The MDCT filterbank, sine and KBD windows, window shapes |
| `psy.rs` | The psychoacoustic model, perceptual entropy and the attack detector |
| `tns.rs` | Temporal noise shaping |
| `intensity.rs` | The intensity stereo decision and positions |
| `quant.rs` | Quantization and Annex B's two nested loops |
| `huffman.rs` | Codebook bit counts and codewords, scalefactors, sectioning |
| `tables.rs` | The standard's codebooks and scalefactor band offsets |
| `bits.rs` | The MSB-first bit writer |

The rustdoc of each module names the published source of each technique it implements:
`cargo doc -p jstream-aac --open`.

<a id="invariants"></a>
## Invariants

- The stream is the MPEG-4 AAC-LC object type (2), using only tools of the MPEG-2 AAC LC
  profile (ISO/IEC 13818-7, 1997): the filterbank with sine and KBD windows, block
  switching, TNS, M/S and intensity stereo, scalefactors, quantization and Huffman
  coding. PNS, SBR, parametric stereo and every later tool are never emitted.
- Each technique cites its pre-2003 source, or the standard's informative annex, in the
  module that implements it.
- The decoder used by the tests, Symphonia's (`symphonia-codec-aac`, MPL-2.0, allowed by
  [R-DEP-001](../../docs/RULES.md#R-DEP-001)), is a dev-dependency only.
- A unit never exceeds the decoder's 6144-bit buffer per channel, and the average rate
  never exceeds the target.
- Pushing samples and encoding a unit allocate nothing once the input buffers have grown
  to a stream's working size ([R-RT-002](../../docs/RULES.md#R-RT-002)):
  `tests/no_alloc.rs`.
- The output lags the input by exactly `DELAY` (1024) samples, and `finish` adds the
  unit a decoder needs to output every sample.

<a id="testing"></a>
## Testing

`cargo test -p jstream-aac`. No hardware is needed. The crate is built optimised in debug
builds too (root `Cargo.toml`), so the quality tests run in seconds.

- Unit tests in each module check the DSP against its definition: the MDCT against its
  defining sum, the FFT against the DFT, the windows, every codebook as a complete prefix
  code, written bits against counted bits, the model's curves, TNS's quantizer and
  filters, and intensity stereo's decisions.
- `src/tests.rs` decodes the encoder's output with the reference decoder: every codeword
  of every codebook, intensity bands of both books and every position, the `DELAY`,
  planar against interleaved input, hostile input (NaN, infinities, huge values, clicks)
  at every rate, layout and window shape, and the rate on full-scale noise.
- `src/tests/quality.rs` holds objective floors: waveform SNR on tones and synthetic
  music, the noise spectrum's envelope, legal window sequences, pre-echo, and what TNS
  and intensity stereo must gain over their being off.
- `tests/no_alloc.rs` runs steady-state encoding under `assert_no_alloc`.

<a id="pitfalls"></a>
## Pitfalls

- With `ms_used` set on an intensity band, a decoder inverts its sign, so the encoder
  never sets it there.
- A decoder filters a rebuilt intensity band with the right channel's TNS filter, so
  frames where either channel has a TNS filter don't use intensity stereo.
- On very simple signals the stream runs below the target rate: bits a full reservoir
  can't hold are spent down, not saved.
- Not built: grouping of short windows, and more than two channels.
