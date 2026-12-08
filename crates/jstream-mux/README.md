# jstream-mux

<a id="purpose"></a>
## Purpose

Pure-Rust container muxers. It writes H.264 and AAC into **FLV**, the container RTMP(S)
carries, with HEVC and AV1 through
[enhanced RTMP](https://github.com/veovera/enhanced-rtmp/blob/main/docs/enhanced/enhanced-rtmp-v2.md);
and H.264, HEVC or AV1 with AAC into **fragmented MP4**, the container recordings use.
Layer 2: it consumes [`jstream-media`](../jstream-media/README.md#purpose) `Packet`s, does
no I/O of its own beyond writing to a caller's `std::io::Write`, has no `unsafe`, and
depends only on `jstream-media` and `thiserror`. Muxers are Rust by decision: no FFmpeg
([D-020](../../docs/DECISIONS.md#D-020)).

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | The bitstream framing every muxer expects, and `MuxError` |
| `flv.rs` | `FlvTagger` (packets to tags, no I/O), `FlvWriter`, `onMetaData`, enhanced RTMP video, and `to_ms`, the workspace's one dts-to-milliseconds conversion |
| `fmp4.rs` | `Fmp4Muxer` (packets to init and media segments, no I/O), `Fmp4Writer` |
| `h264.rs` | Annex B to AVCC, SPS and PPS extraction, `AvcDecoderConfig` |
| `hevc.rs` | NAL unit types, `HevcDecoderConfig` |
| `av1.rs` | OBU splitting, `to_sample`, `Av1CodecConfig` |
| `aac.rs` | `AudioSpecificConfig` |
| `amf0.rs` | The workspace's one AMF0 encoder and decoder, which the RTMP client in `jstream-outputs` also uses |
| `bits.rs` | The bit reader for HEVC parameter sets and the AV1 sequence header |
| `error.rs` | `MuxError` |

Each module's rustdoc has the format's details: `cargo doc -p jstream-mux --open`.

<a id="invariants"></a>
## Invariants

- No I/O and no `unsafe` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)).
- A rejected packet leaves the tagger or muxer unchanged, so the stream carries on.
- Every fMP4 fragment's video starts with a keyframe, so a file cut short by a crash is
  readable up to its last complete fragment.
- The AMF0 decoder treats its input as untrusted: nesting is capped at `amf0::MAX_DEPTH`
  and nothing is allocated from a count the input claims. Fuzzed in `fuzz/`.
- FLV timestamps and the RTMP client's both go through `flv::to_ms`, so they can't round
  differently.

<a id="testing"></a>
## Testing

`cargo test -p jstream-mux`. No hardware and no files on disk: the tests build streams in
memory and check exact bytes and the boxes and tags they contain. The HEVC and AV1
records are checked byte for byte against what FFmpeg's FLV muxer wrote for the same
streams. Some tests say how to inspect their output with `ffprobe` by hand; CI never
depends on FFmpeg. The AMF0 decoder, the codec headers and the muxers have fuzz targets
under `fuzz/`.

<a id="pitfalls"></a>
## Pitfalls

- `jstream-outputs`' `RtmpPublisher::send_metadata` adds `@setDataFrame` itself, so build
  its `onMetaData` with `MetadataStyle::File`. `MetadataStyle::SetDataFrame` is for a
  client that sends the tag body as it is.
- Without a configured decoder record, the first video packet must be a keyframe that
  carries it (SPS and PPS; VPS, SPS and PPS; or a sequence header OBU).
- In fMP4 a sample's duration is the gap to its track's next sample, so decode times must
  strictly increase and each track's newest sample waits for the next one.
- An AV1 packet whose pts and dts differ is an error in FLV, which has no composition time
  for AV1.
- Some encoders code AV1 frames larger than the picture (AMF codes a 1080-line picture as
  1088 lines). fMP4 then writes the coded size with a `clap` that crops it; the muxer reads
  only the sequence header, not each frame's render size.
- Not built: signalling enhanced RTMP in the RTMP `connect` (`jstream-outputs`' job),
  non-fragmented MP4, and a mid-stream change of parameter sets.
