//! Media Foundation codecs: the [`Codecs`](jstream_platform::Codecs) backend.
//!
//! It has the AAC encoder (`aac`) and the H.264, HEVC and AV1 encoders (`video`), from
//! CPU NV12, RGBA or BGRA frames, or from encode targets on the GPU once the backend is on
//! a GPU context (`Codecs::on_context`). On the CPU path with hardware `Prefer`, a
//! hardware encoder that refuses its first frame falls back to software (`fallback`). HEVC and AV1 run where the GPU (or an installed
//! software MFT) offers them. The H.264 decoder (`decoder`) decodes the engine's own
//! streams, such as the quality probe's packets; other codecs' decoders
//! report `Unsupported`.
//!
//! # Behaviour
//!
//! **`MfCodecs`** (`Codecs`), Media Foundation codecs:
//! the **AAC encoder** and
//! the **video encoders** (H.264, HEVC and AV1), from CPU frames or from encode targets on
//! the GPU. AAC:
//! - **Encoder:** the first AAC encoder MFT Media Foundation ranks for 16-bit PCM in. On
//!   Windows that is Microsoft's software AAC encoder. It takes 44.1 or 48 kHz; mono or
//!   stereo at 96, 128, 160 or 192 kbps, or 5.1 at six times those (576, 768, 960 or
//!   1152 kbps). Any other configuration is `Unsupported`.
//! - **Input:** samples are converted from `f32` to 16-bit PCM, clamped and rounded.
//! - **Output:** one raw AAC-LC access unit (1024 frames, no ADTS) per packet, the framing
//!   `jstream-media` defines. Packet times count from the first buffer's `pts`, in the
//!   input's sample time base, as the `AudioEncoder` trait says. `finish` pads the last
//!   access unit with silence, then drains the MFT. An empty output sample is skipped.
//! - **Threads:** each session keeps Media Foundation started and the process MTA alive
//!   (`CoIncrementMTAUsage`), so the engine's encode thread can drive it without
//!   initialising COM. Sessions are opened from a thread that isn't an STA.
//! - **Teardown:** dropping a session ends streaming and calls `ShutdownObject` on the
//!   activation object, as Microsoft asks. One output sample is reused for every pull.
//! - **Video encoders:** H.264 (High), HEVC (Main) and AV1 (Main), all 8-bit 4:2:0 from
//!   NV12, through one session type (`codec/video.rs`) that differs per codec only in
//!   the MFT's output subtype and profile. H.264 and HEVC packets are Annex B, AV1 packets
//!   one temporal unit of low-overhead OBUs, as `jstream-media` defines; the first
//!   keyframe carries the parameter sets (or sequence header) in-band, which `jstream-mux`'s
//!   enhanced RTMP track builds its decoder configuration from. Windows ships a software
//!   encoder for H.264 only, so HEVC and AV1 open only where the GPU has a hardware
//!   encoder (or a software MFT is installed); elsewhere they are `Unsupported`.
//!   `list` reports every encoder MFT for each of the three.
//! - **Video encoders, CPU path:** `MfCodecs::new()`'s encoders take NV12, RGBA or BGRA
//!   `VideoSurface::Cpu` frames and copy them into Media Foundation memory buffers as
//!   NV12, the MFTs' input. RGBA (the compositor's output, which the engine's pipeline
//!   encodes) and BGRA are converted first, the way display capture converts WGC's BGRA:
//!   BT.709 limited range, left-sited chroma. It is ARCH's fallback path
//!   (ARCH › GPU pipeline, step 6).
//! - **Video encoders, GPU path** (step 5): `Codecs::on_context` on a context `WindowsGpu`
//!   opened (another backend's is `InvalidState`) gives the same backend on that context.
//!   Its video encoders take that context's NV12 encode targets (`VideoSurface::Gpu`) and
//!   nothing else: a CPU frame, or a GPU frame that isn't one of its encode targets, is
//!   `Unsupported`. Audio is unchanged.
//!   - **Choosing an encoder:** only hardware encoder MFTs on the context's adapter
//!     (`MFTEnum2` with the adapter's LUID) that say they are D3D11-aware
//!     (`MF_SA_D3D11_AWARE`). Each gets a DXGI device manager on the context's D3D11
//!     device (`MFT_MESSAGE_SET_D3D_MANAGER`) before its media types, which are the CPU
//!     path's. A configuration that avoids hardware is `Unsupported`, and so is a machine
//!     where no such MFT accepts it; the engine then opens a CPU encoder
//!     (`jstream-encode`'s `VideoSession::open_on`).
//!   - **Input:** each encode target is copied on the GPU into a texture from a sample
//!     allocator on the same device (eight at most, with the encode targets' bind flags),
//!     and that sample is encoded. So the target goes back to its producer as soon as the
//!     copy is queued, however long the MFT holds its input. When the MFT holds all eight,
//!     the frame is refused as `Busy`, which the session drops and counts.
//!   - **Sync:** the copy waits on the context's fence for the target's last staged
//!     write, and D3D11 then signals the context's release fence, which the target's next
//!     staged write waits for (`WindowsGpu`, in `crate::gpu`). Neither waits on the CPU. The encoder
//!     drops the frame once the copy is queued, so a producer writes a target again only
//!     when it holds the frame's only clone.
//! - **Video encoders, both paths:**
//!   - **Choosing an encoder** on the CPU path: hardware encoder MFTs come first, then the
//!     OS software encoder (H.264 only), following `HardwarePreference`. The first one that accepts the
//!     media types wins, and `CodecInfo::hardware` says which kind it was. When
//!     `Prefer` ends on the software MFT this way, `jstream-core` logs a warning naming
//!     the output and why (#443 case 1), so this crate logs nothing for it.
//!   - **First-frame fallback** (#443): with `Prefer`, a hardware encoder on the CPU path
//!     that refuses the first frame at `ProcessInput` is replaced by the software MFT,
//!     which gets that frame (`FirstFrameFallback`, `codec/fallback.rs`). No packet has
//!     come out yet, so the stream sees one decoder configuration. It logs a warning
//!     through `tracing` (the crate's one logging dependency) naming both encoders and
//!     the refusal, and `info()` then reports the software encoder. The encoder doesn't
//!     know its outputs, so `jstream-core` logs one naming each output on the session
//!     (#965). Once the hardware
//!     encoder has taken a frame, a refusal fails the session as before. `Require` and
//!     the GPU path have no software to fall back to. The logic is tested with fake
//!     encoders on every platform.
//!   - **Configuration:** CBR or peak-constrained VBR, the keyframe interval as the GOP
//!     size, no B-frames (so packets come out in presentation order and `dts == pts`),
//!     low latency, quality over speed (`QualityVsSpeed` 70, the band hardware MFTs map to
//!     their quality preset), the codec's profile from its `Format` (H.264 High, HEVC Main or AV1
//!     Main), and BT.709 limited range. `ICodecAPI` settings are
//!     best effort; the media type always carries the bit rate.
//!   - **Timing:** each packet gets back its frame's exact `pts`, even when the frame's
//!     time base doesn't round evenly to the encoder's 100 ns. Keyframes come from
//!     `MFSampleExtension_CleanPoint`.
//!   - **Keyframe on demand:** `request_keyframe` sets `CODECAPI_AVEncVideoForceKeyFrame`,
//!     so the next input becomes an IDR frame. An encoder without `ICodecAPI`, or one
//!     that refuses the property, reports `Unsupported` and keeps its GOP cadence.
//!     Whether the GOP count restarts at a forced keyframe is up to the encoder.
//!   - **Asynchronous MFTs** (most hardware encoders) ask for input and announce output
//!     through events. `encode` and `poll` pump those events, so `can_accept` reflects the
//!     last pump, and the encode thread polls every tick. Each output event gets exactly
//!     one `ProcessOutput` call, as Microsoft's asynchronous-MFT model requires. `finish`
//!     waits up to 5 s for the drain to complete.
//!   - **Stream changes:** when an encoder changes its output type mid-stream, the
//!     configured frame size, frame rate, bit rate and profile are re-applied to the type
//!     it offers. If it refuses them, the offered type is taken as is. The output buffer
//!     size is then read again.
//! - **H.264 decoder:** the first synchronous, in-process H.264 decoder MFT Media
//!   Foundation ranks (Microsoft's software decoder), NV12 out in system memory, cropped
//!   to the display aperture and handed out as I420 or NV12 CPU frames with each
//!   packet's exact `pts` (`codec/decoder.rs`). It is for the engine's own streams;
//!   media files decode through `MfMediaDecoders`. `Require` is
//!   `Unsupported`, and so is a machine with no H.264 decoder MFT (an N edition without
//!   the Media Feature Pack).
//! - **Direct vendor encoders** (`codec/direct/`): on the GPU path the
//!   adapter's vendor encoder can be tried before the MFTs, NVENC on NVIDIA and AMF on AMD,
//!   through the runtime DLL the display driver installs. It reads the encode targets
//!   the same way (a GPU copy into a texture of its own, eight at most, `Busy` when it
//!   holds all of them), is configured and frames its packets as the MFT path does, and
//!   names itself "… (direct)" in `CodecInfo::name`. When it can't open, the MFT opens
//!   instead and `tracing` logs why; when both refuse, the error names both.
//!   `JSTREAM_DIRECT_ENCODERS` (read when the backend goes on a context) chooses: `auto`,
//!   the default, tries only vendors whose hardware run has passed (`Vendor::proven`:
//!   AMF so far); `on` tries the GPU's vendor anyway; `off` never does.
//! - **Not yet:** HEVC and AV1 decoders, which report `Unsupported`.

// Its platform-independent parts are tested on every platform.
#[cfg(any(windows, test))]
mod aac;
#[cfg(any(windows, test))]
mod decoder;
// The vendor encoders' shared bookkeeping and FFI layouts are tested on every platform.
#[cfg(any(windows, test))]
pub(crate) mod direct;
#[cfg(any(windows, test))]
mod fallback;
#[cfg(windows)]
mod mf;
#[cfg(any(windows, test))]
mod video;

#[cfg(windows)]
pub use backend::MfCodecs;

#[cfg(windows)]
mod backend {
    use std::sync::Arc;

    use jstream_platform::media::Codec;
    use jstream_platform::{
        AudioEncoder, AudioEncoderConfig, CaptureDecoder, CaptureEncoding, CodecInfo, CodecRole,
        Codecs, GpuContext, PlatformError, VideoDecoder, VideoDecoderConfig, VideoEncoder,
        VideoEncoderConfig,
    };
    use windows::Win32::Media::MediaFoundation::{
        MFAudioFormat_AAC, MFAudioFormat_PCM, MFMediaType_Audio, MFMediaType_Video,
        MFT_CATEGORY_AUDIO_ENCODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE,
        MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
        MFVideoFormat_NV12,
    };

    use super::aac::MfAacEncoder;
    use super::decoder::MfH264Decoder;
    use super::direct::{self, Policy};
    use super::fallback::FirstFrameFallback;
    use super::mf::{self, MfRuntime};
    use super::video::{Format, MfVideoEncoder};
    use crate::gpu::EncodeGpu;

    /// Codecs through Media Foundation, the OS's own codecs.
    ///
    /// It holds no COM objects, so it is `Send + Sync`. Each session starts Media
    /// Foundation for itself and can be driven from any thread. Open sessions from a
    /// thread that is not a single-threaded apartment (not a UI thread): the MFTs are
    /// free-threaded, but one created in an STA would belong to it.
    ///
    /// [`Codecs::on_context`] gives the same backend on a `WindowsGpu` context, whose
    /// video encoders take that context's encode targets instead of CPU frames.
    #[derive(Debug, Default)]
    pub struct MfCodecs {
        /// The context its video encoders read encode targets on; `None` for CPU frames.
        gpu: Option<EncodeGpu>,
        /// Which direct vendor encoders the GPU path tries first (`codec::direct`);
        /// `None` reads `JSTREAM_DIRECT_ENCODERS` when the backend goes on a context.
        direct: Option<Policy>,
    }

    impl MfCodecs {
        /// The backend. Opening nothing yet, it can't fail.
        pub fn new() -> Self {
            Self::default()
        }

        /// The backend with the direct encoders `policy` names, whatever the variable
        /// says: for tests that compare a direct encoder with the MFT.
        #[cfg(all(test, feature = "hw-tests"))]
        pub(crate) fn with_direct(policy: Policy) -> Self {
            Self {
                gpu: None,
                direct: Some(policy),
            }
        }
    }

    impl Codecs for MfCodecs {
        fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
            let _rt = MfRuntime::start()?;
            let sync = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER;
            let info = |found: mf::Found, codec, role, hardware| CodecInfo {
                name: found.name,
                codec,
                role,
                hardware,
            };
            let mut out = Vec::new();
            let aac = mf::enumerate(
                MFT_CATEGORY_AUDIO_ENCODER,
                sync,
                (MFMediaType_Audio, MFAudioFormat_PCM),
                (MFMediaType_Audio, MFAudioFormat_AAC),
            )?;
            // Only the first is listed: it is the one `audio_encoder` opens.
            out.extend(
                aac.into_iter()
                    .take(1)
                    .map(|f| info(f, Codec::Aac, CodecRole::AudioEncoder, false)),
            );
            for format in Format::ALL {
                let nv12 = (MFMediaType_Video, MFVideoFormat_NV12);
                let coded = (MFMediaType_Video, format.subtype());
                for (flags, hardware) in [
                    (MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, true),
                    (sync, false),
                ] {
                    out.extend(
                        mf::enumerate(MFT_CATEGORY_VIDEO_ENCODER, flags, nv12, coded)?
                            .into_iter()
                            .map(|f| info(f, format.codec(), CodecRole::VideoEncoder, hardware)),
                    );
                }
            }
            Ok(out)
        }

        fn video_encoder(
            &self,
            config: &VideoEncoderConfig,
        ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
            // The GPU path has hardware encoders only, so no software to fall back to: the
            // vendor's direct encoder first, then the Media Foundation MFTs.
            if let Some(gpu) = &self.gpu {
                let policy = self.direct.unwrap_or(Policy::Off);
                let refused = match direct::open_direct(config, gpu, policy) {
                    Ok(Some(encoder)) => {
                        // The engine's status doesn't name the encoder, so the log does.
                        tracing::info!(
                            encoder = %encoder.info().name,
                            "opened the GPU's direct video encoder"
                        );
                        return Ok(encoder);
                    }
                    Ok(None) => None,
                    Err(err) => Some(err),
                };
                return match MfVideoEncoder::open_on(config, gpu) {
                    Ok(encoder) => {
                        if let Some(err) = refused {
                            tracing::info!(
                                direct = gpu.vendor().encoder().unwrap_or_default(),
                                encoder = %encoder.info().name,
                                error = %err,
                                "the GPU's direct encoder didn't open; using the Media \
                                 Foundation encoder"
                            );
                        }
                        Ok(Box::new(encoder))
                    }
                    Err(mf) => Err(match refused {
                        Some(err) => PlatformError::Unsupported {
                            what: format!(
                                "{mf}; the GPU's direct encoder ({}) refused too: {err}",
                                gpu.vendor().encoder().unwrap_or_default()
                            ),
                        },
                        None => mf,
                    }),
                };
            }
            let encoder = MfVideoEncoder::open(config)?;
            if !FirstFrameFallback::applies(config, encoder.info()) {
                return Ok(Box::new(encoder));
            }
            // A hardware MFT can take the media types and still refuse its first frame
            // at `ProcessInput` (#443): then the session moves to the software MFT.
            Ok(Box::new(FirstFrameFallback::new(
                Box::new(encoder),
                *config,
                Box::new(|config: &VideoEncoderConfig| {
                    Ok(Box::new(MfVideoEncoder::open(config)?) as Box<dyn VideoEncoder>)
                }),
            )))
        }

        fn audio_encoder(
            &self,
            config: &AudioEncoderConfig,
        ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
            Ok(Box::new(MfAacEncoder::open(config)?))
        }

        fn video_decoder(
            &self,
            config: &VideoDecoderConfig,
        ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
            Ok(Box::new(MfH264Decoder::open(config)?))
        }

        /// Media Foundation's H.264 decoder in low-latency mode
        /// ([`MfH264Decoder::open_live`]): a phone's camera must show within a frame or
        /// two, not after the decoder's default reorder queue.
        fn received_video_decoder(
            &self,
            config: &VideoDecoderConfig,
        ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
            Ok(Box::new(MfH264Decoder::open_live(config)?))
        }

        /// MJPEG through Media Foundation's MJPEG decoder ([`MfMjpegDecoder`]), into
        /// NV12 CPU frames.
        ///
        /// [`MfMjpegDecoder`]: crate::MfMjpegDecoder
        fn capture_decoder(
            &self,
            encoding: CaptureEncoding,
        ) -> Result<Box<dyn CaptureDecoder>, PlatformError> {
            match encoding {
                CaptureEncoding::Mjpeg => Ok(Box::new(crate::MfMjpegDecoder::new()?)),
                other => Err(PlatformError::Unsupported {
                    what: format!("decoding {other:?} capture frames"),
                }),
            }
        }

        /// The backend on a context `WindowsGpu` opened. Its video encoders take that
        /// context's encode targets; audio is unchanged.
        fn on_context(
            &self,
            context: &GpuContext,
        ) -> Result<Option<Arc<dyn Codecs>>, PlatformError> {
            Ok(Some(Arc::new(Self {
                gpu: Some(EncodeGpu::of(context)?),
                direct: Some(self.direct.unwrap_or_else(direct::policy)),
            })))
        }
    }
}

/// Platform tests against the OS encoders (R-TEST-004): behind `hw-tests` and
/// `#[ignore]`d, because a CI runner may lack Media Foundation or a GPU encoder. Run them on a Windows
/// machine: `cargo test -p jstream-platform-windows --features hw-tests -- --ignored`.
#[cfg(all(test, windows, feature = "hw-tests"))]
mod device_tests {
    use jstream_platform::media::{
        AudioBuffer, AudioFormat, ChannelLayout, Codec, MediaTime, SampleFormat, Timebase,
    };
    use jstream_platform::{AudioEncoderConfig, Codecs};

    use super::MfCodecs;
    use super::direct::Policy;

    #[test]
    #[ignore = "needs Media Foundation's AAC encoder"]
    fn encodes_a_second_of_tone_to_aac_access_units() {
        let codecs = MfCodecs::new();
        assert!(!codecs.list().expect("list").is_empty());
        let format = AudioFormat::new(48_000, ChannelLayout::Stereo, SampleFormat::F32Interleaved)
            .expect("format");
        let mut enc = codecs
            .audio_encoder(&AudioEncoderConfig {
                codec: Codec::Aac,
                input_format: format,
                kbps: 128,
            })
            .expect("open AAC encoder");
        // One second as 100 buffers of 480 frames, starting at 2 s on a 100 ns clock.
        let mut out = Vec::new();
        let mut phase = 0.0f32;
        for i in 0..100i64 {
            let mut samples = Vec::with_capacity(960);
            for _ in 0..480 {
                let v = 0.25 * (phase * std::f32::consts::TAU).sin();
                samples.extend([v, v]);
                phase = (phase + 440.0 / 48_000.0).fract();
            }
            let pts = MediaTime::new(
                20_000_000 + i * 100_000,
                Timebase::new(1, 10_000_000).expect("tb"),
            );
            let buf = AudioBuffer::new(format, pts, samples).expect("buffer");
            enc.encode(&buf).expect("encode");
            enc.poll(&mut out).expect("poll");
        }
        enc.finish(&mut out).expect("finish");
        // 48000 frames is 46.875 access units, so 47 once padded; the MFT may hold back
        // or add a priming unit, so allow one either way.
        assert!((46..=48).contains(&out.len()), "{} packets", out.len());
        for (i, p) in out.iter().enumerate() {
            assert_eq!(p.codec(), Codec::Aac);
            assert!(!p.data().is_empty());
            assert_eq!(p.pts().ticks(), 96_000 + 1024 * i as i64, "packet {i}");
            assert_eq!(p.pts().timebase(), format.timebase());
        }
        assert!(
            enc.encode(
                &AudioBuffer::silence(format, MediaTime::zero(format.timebase()), 10).expect("buf")
            )
            .is_err()
        );
    }

    /// The NAL unit types after each start code of an Annex B payload, with `kind`
    /// reading the type from the first header byte.
    fn nal_types(data: &[u8], kind: fn(u8) -> u8) -> Vec<u8> {
        data.windows(4)
            .filter(|w| w[..3] == [0, 0, 1])
            .map(|w| kind(w[3]))
            .collect()
    }

    /// The OBU types of a low-overhead AV1 payload, or `None` when it doesn't parse.
    fn obu_types(mut data: &[u8]) -> Option<Vec<u8>> {
        let mut types = Vec::new();
        while let Some(&header) = data.first() {
            if header & 0x80 != 0 {
                return None;
            }
            let mut at = 1 + usize::from(header & 0x04 != 0);
            let size = if header & 0x02 != 0 {
                let mut size = 0usize;
                for i in 0..8 {
                    let byte = *data.get(at)?;
                    at += 1;
                    size |= usize::from(byte & 0x7F) << (7 * i);
                    if byte & 0x80 == 0 {
                        break;
                    }
                }
                size
            } else {
                data.len().checked_sub(at)?
            };
            types.push((header >> 3) & 0x0F);
            data = data.get(at + size..)?;
        }
        Some(types)
    }

    /// Checks that every packet is framed as `jstream-media` says for `codec`, and that
    /// the first keyframe carries the decoder configuration in-band, which the FLV
    /// muxer's enhanced RTMP track builds its sequence header from.
    fn assert_framing(codec: Codec, out: &[jstream_platform::media::Packet]) {
        for p in out {
            assert_eq!(p.codec(), codec);
            assert_eq!(p.pts(), p.dts());
            let data = p.data();
            match codec {
                Codec::Av1 => assert!(obu_types(data).is_some(), "low-overhead OBUs"),
                _ => assert!(
                    data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]),
                    "Annex B: a start code first"
                ),
            }
        }
        let key = out[0].data();
        match codec {
            Codec::H264 => assert!(nal_types(key, |b| b & 0x1F).contains(&7), "an SPS"),
            Codec::Hevc => {
                let types = nal_types(key, |b| (b >> 1) & 0x3F);
                assert!(
                    [32, 33, 34].iter().all(|t| types.contains(t)),
                    "VPS, SPS and PPS: {types:?}"
                );
            }
            _ => {
                let types = obu_types(key).expect("OBUs");
                assert!(types.contains(&1), "a sequence header: {types:?}");
            }
        }
    }

    /// Encodes 60 frames of a moving gradient in `codec` from `format` frames (NV12, or
    /// the compositor's RGBA that the engine's pipeline hands the encoder).
    fn encode_two_seconds(
        codec: Codec,
        hardware: jstream_platform::HardwarePreference,
        format: jstream_platform::media::PixelFormat,
    ) -> Vec<jstream_platform::media::Packet> {
        use jstream_platform::media::{
            ColorInfo, FrameSize, PixelFormat, VideoFrame, VideoFrameInfo,
        };
        use jstream_platform::{RateControl, VideoEncoderConfig, VideoSurface};

        let codecs = MfCodecs::new();
        let size = FrameSize::new(1280, 720).expect("size");
        let mut enc = codecs
            .video_encoder(&VideoEncoderConfig {
                codec,
                size,
                input_format: format,
                frame_period: Timebase::new(1, 30).expect("30 fps"),
                rate_control: RateControl::Cbr { kbps: 3000 },
                keyframe_interval: 30,
                hardware,
            })
            .unwrap_or_else(|e| panic!("open a {codec:?} encoder: {e}"));
        assert_eq!(
            enc.info().hardware,
            hardware == jstream_platform::HardwarePreference::Require
        );
        let tb = Timebase::MPEG_90K;
        let mut out = Vec::new();
        let mut sent = 0;
        for i in 0..60i64 {
            let info = VideoFrameInfo {
                size,
                format,
                color: ColorInfo::default(),
                pts: MediaTime::new(i * 3000, tb),
            };
            let mut frame = VideoFrame::zeroed(info).expect("frame");
            // A moving gradient, so the encoder has something to code: grey in each
            // byte of an RGBA pixel, or the luma of NV12 with neutral chroma.
            let bytes_per_px = if format == PixelFormat::Nv12 { 1 } else { 4 };
            for y in 0..720u32 {
                if let Some(row) = frame.row_mut(0, y) {
                    for (x, p) in row.iter_mut().enumerate() {
                        *p = ((x / bytes_per_px) as i64 + y as i64 + i * 4) as u8;
                    }
                }
            }
            for y in 0..360u32 {
                if let Some(row) = frame.row_mut(1, y) {
                    row.fill(128);
                }
            }
            // An asynchronous encoder may not want input yet: poll until it does.
            for _ in 0..1000 {
                enc.poll(&mut out).expect("poll");
                if enc.can_accept() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            enc.encode(VideoSurface::Cpu(frame)).expect("encode");
            sent += 1;
            enc.poll(&mut out).expect("poll");
        }
        enc.finish(&mut out).expect("finish");
        assert!(
            out.len() >= sent - 2,
            "{} packets for {sent} frames",
            out.len()
        );
        assert!(out[0].is_keyframe(), "the first packet is a keyframe");
        assert_eq!(out[0].pts(), MediaTime::new(0, tb));
        for w in out.windows(2) {
            assert!(w[0].pts().ticks() < w[1].pts().ticks(), "pts increase");
        }
        assert_framing(codec, &out);
        assert!(
            out.iter().filter(|p| p.is_keyframe()).count() >= 2,
            "keyframe every 30"
        );
        out
    }

    /// The H.264 decoder gives back every picture of a stream the software
    /// encoder made, at the stream's size (cropped from the decoder's 1280x736 buffer
    /// where it pads), in presentation order with each packet's `pts`.
    #[test]
    #[ignore = "needs Media Foundation's software H.264 encoder and decoder"]
    fn decodes_the_engines_own_h264() {
        use jstream_platform::media::{FrameSize, PixelFormat};
        use jstream_platform::{HardwarePreference, VideoDecoderConfig, VideoSurface};

        let packets = encode_two_seconds(Codec::H264, HardwarePreference::Avoid, PixelFormat::Nv12);
        for format in [PixelFormat::I420, PixelFormat::Nv12] {
            let mut dec = MfCodecs::new()
                .video_decoder(&VideoDecoderConfig {
                    codec: Codec::H264,
                    output_format: format,
                    hardware: HardwarePreference::Prefer,
                })
                .expect("open the H.264 decoder");
            let mut pictures = Vec::new();
            for p in &packets {
                dec.decode(p).expect("decode");
                dec.poll(&mut pictures).expect("poll");
            }
            dec.finish(&mut pictures).expect("drain");
            assert_eq!(pictures.len(), packets.len(), "a picture a packet");
            for (picture, packet) in pictures.iter().zip(&packets) {
                let VideoSurface::Cpu(frame) = picture else {
                    panic!("CPU pictures");
                };
                let info = frame.info();
                assert_eq!(info.size, FrameSize::new(1280, 720).expect("size"));
                assert_eq!(info.format, format);
                assert_eq!(info.pts, packet.pts());
            }
            assert!(dec.decode(&packets[0]).is_err(), "finished");
        }
    }

    #[test]
    #[ignore = "needs Media Foundation's software H.264 encoder"]
    fn encodes_h264_in_software() {
        use jstream_platform::media::PixelFormat;
        encode_two_seconds(
            Codec::H264,
            jstream_platform::HardwarePreference::Avoid,
            PixelFormat::Nv12,
        );
    }

    /// #424: the engine's pipeline encodes the compositor's RGBA frames.
    #[test]
    #[ignore = "needs Media Foundation's software H.264 encoder"]
    fn encodes_h264_from_rgba() {
        use jstream_platform::media::PixelFormat;
        encode_two_seconds(
            Codec::H264,
            jstream_platform::HardwarePreference::Avoid,
            PixelFormat::Rgba8,
        );
    }

    #[test]
    #[ignore = "needs a GPU with a hardware H.264 encoder"]
    fn encodes_h264_in_hardware() {
        use jstream_platform::media::PixelFormat;
        encode_two_seconds(
            Codec::H264,
            jstream_platform::HardwarePreference::Require,
            PixelFormat::Rgba8,
        );
    }

    #[test]
    #[ignore = "needs a GPU with a hardware HEVC encoder"]
    fn encodes_hevc_in_hardware() {
        use jstream_platform::media::PixelFormat;
        encode_two_seconds(
            Codec::Hevc,
            jstream_platform::HardwarePreference::Require,
            PixelFormat::Rgba8,
        );
    }

    #[test]
    #[ignore = "needs a GPU with a hardware AV1 encoder (NVIDIA RTX 40, AMD RX 7000, Intel Arc or newer)"]
    fn encodes_av1_in_hardware() {
        use jstream_platform::media::PixelFormat;
        encode_two_seconds(
            Codec::Av1,
            jstream_platform::HardwarePreference::Require,
            PixelFormat::Rgba8,
        );
    }

    /// Clears an NV12 encode target's planes to `luma` and neutral chroma, hands it back
    /// to D3D11 (`PRESENT`), and submits with its fences staged, as render will.
    fn draw_target(
        context: &jstream_platform::GpuContext,
        frame: &jstream_platform::GpuFrame,
        luma: f64,
    ) {
        let plane = |aspect, format| {
            frame.texture().create_view(&wgpu::TextureViewDescriptor {
                label: Some("nv12 plane"),
                format: Some(format),
                aspect,
                ..Default::default()
            })
        };
        let planes = [
            (
                plane(wgpu::TextureAspect::Plane0, wgpu::TextureFormat::R8Unorm),
                luma,
            ),
            (
                plane(wgpu::TextureAspect::Plane1, wgpu::TextureFormat::Rg8Unorm),
                0.5,
            ),
        ];
        let mut enc = context.device().create_command_encoder(&Default::default());
        for (view, value) in &planes {
            let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear nv12 plane"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: *value,
                            g: 0.5,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        enc.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture: frame.texture(),
                selector: None,
                state: wgpu::TextureUses::PRESENT,
            }),
        );
        frame.stage(context.queue()).expect("stage");
        context.queue().submit([enc.finish()]);
    }

    /// The GPU path end to end: encode targets written by wgpu on the platform's DX12
    /// device, copied on D3D11 into the encoder's own textures, and encoded by a hardware
    /// MFT on the same adapter, with no CPU copy. A ring of three targets is reused, as
    /// render will, each written again only once the encoder has let go of it.
    #[test]
    #[ignore = "needs a DX12 GPU with NV12 textures and a D3D11-aware hardware H.264 encoder"]
    fn encodes_h264_from_encode_targets() {
        encode_from_targets(Codec::H264, Policy::Off);
    }

    #[test]
    #[ignore = "needs a DX12 GPU with NV12 textures and a D3D11-aware hardware HEVC encoder"]
    fn encodes_hevc_from_encode_targets() {
        encode_from_targets(Codec::Hevc, Policy::Off);
    }

    #[test]
    #[ignore = "needs a DX12 GPU with NV12 textures and a D3D11-aware hardware AV1 encoder"]
    fn encodes_av1_from_encode_targets() {
        encode_from_targets(Codec::Av1, Policy::Off);
    }

    /// The GPU path end to end as above, through the GPU vendor's own encoder (NVENC or
    /// AMF, `codec::direct`) instead of its MFT.
    #[test]
    #[ignore = "needs an NVIDIA or AMD GPU with NV12 textures and a hardware H.264 encoder"]
    fn encodes_h264_from_encode_targets_directly() {
        encode_from_targets(Codec::H264, Policy::On);
    }

    #[test]
    #[ignore = "needs an NVIDIA or AMD GPU with NV12 textures and a hardware HEVC encoder"]
    fn encodes_hevc_from_encode_targets_directly() {
        encode_from_targets(Codec::Hevc, Policy::On);
    }

    #[test]
    #[ignore = "needs an NVIDIA RTX 40 or AMD RX 7000 (or newer) GPU, for AV1 encoding"]
    fn encodes_av1_from_encode_targets_directly() {
        encode_from_targets(Codec::Av1, Policy::On);
    }

    /// #2112: AMF codes a 1080-line AV1 picture in more lines (1082 when opened at 1080,
    /// black; 1088 as the session opens now). The extra lines repeat the picture's last
    /// rows rather than showing black. A white picture is encoded
    /// through the vendor's own AV1 encoder, and FFmpeg (on `PATH`; its dav1d decoder
    /// outputs every coded line) decodes the first frame: each row, padding included,
    /// must be near white.
    #[test]
    #[ignore = "needs an AMD RX 7000 or newer GPU (AV1 through AMF) and ffmpeg on PATH"]
    #[allow(
        clippy::print_stderr,
        reason = "the coded size is the measurement; --nocapture shows it"
    )]
    fn av1_lines_below_the_picture_repeat_its_edge_directly() {
        use std::io::Write as _;

        use jstream_platform::media::{FrameSize, MediaTime, PixelFormat, Timebase};
        use jstream_platform::{
            GpuInterop, HardwarePreference, RateControl, VideoEncoderConfig, VideoSurface,
        };

        use crate::WindowsGpu;

        let gpu = WindowsGpu::new();
        let context = gpu.open_device().expect("open the media adapter's device");
        let codecs = MfCodecs::with_direct(Policy::On)
            .on_context(&context)
            .expect("our context")
            .expect("MF has a GPU path");
        let size = FrameSize::new(1920, 1080).expect("size");
        let mut enc = codecs
            .video_encoder(&VideoEncoderConfig {
                codec: Codec::Av1,
                size,
                input_format: PixelFormat::Nv12,
                frame_period: Timebase::new(1, 30).expect("30 fps"),
                rate_control: RateControl::Cbr { kbps: 8000 },
                keyframe_interval: 30,
                hardware: HardwarePreference::Require,
            })
            .expect("a hardware AV1 encoder");
        assert_path(enc.as_ref(), Policy::On);
        let target = gpu.encode_target(&context, size).expect("encode target");
        let tb = Timebase::MPEG_90K;
        let mut out = Vec::new();
        for i in 0..10i64 {
            for _ in 0..1000 {
                enc.poll(&mut out).expect("poll");
                if enc.can_accept() && std::sync::Arc::strong_count(target.sync()) == 1 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            draw_target(&context, &target, 1.0);
            let frame = target.clone().with_pts(MediaTime::new(i * 3000, tb));
            enc.encode(VideoSurface::Gpu(frame)).expect("encode");
            enc.poll(&mut out).expect("poll");
        }
        enc.finish(&mut out).expect("finish");
        assert!(out[0].is_keyframe(), "the first packet is a keyframe");

        let dir = std::env::temp_dir().join(format!("jstream-av1-pad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let obu = dir.join("white.obu");
        let mut file = std::fs::File::create(&obu).expect("the stream file");
        for packet in &out {
            file.write_all(packet.data()).expect("write");
        }
        drop(file);
        let decoded = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "obu", "-i"])
            .arg(&obu)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
            .output()
            .expect("ffmpeg runs");
        assert!(
            decoded.status.success(),
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
        let luma = decoded.stdout;
        let rows = luma.len() / 1920;
        eprintln!("decoded 1920x{rows}");
        assert!(rows >= 1080, "decoded {} bytes", luma.len());
        for (row, line) in luma.chunks_exact(1920).enumerate() {
            let mean = line.iter().map(|&y| u32::from(y)).sum::<u32>() / 1920;
            assert!(
                mean > 200,
                "row {row} of {rows} has mean luma {mean}, not white"
            );
        }
    }

    /// A keyframe asked for mid-stream comes out as the next packet, through the
    /// vendor's own encoder.
    #[test]
    #[ignore = "needs an NVIDIA or AMD GPU with NV12 textures and a hardware H.264 encoder"]
    fn forces_a_keyframe_directly() {
        forced_keyframe(Policy::On);
    }

    /// The live case the engine runs (#1617's follow-up): 1080p at 30 fps for ten
    /// seconds, a frame drawn every period into a ring of ten encode targets and queued
    /// eight deep, as the render thread and an encoder session do, with the encoder fed
    /// whenever it asks. The hardware MFT must take nearly every frame. A run that falls
    /// short says where, in its failure message: the
    /// encoder's acceptance rate, how long a frame waited for it, how long a draw's
    /// submit took while the encoder ran, and how long making the ring took right after
    /// the encoder opened.
    #[test]
    #[ignore = "needs a DX12 GPU with NV12 textures and a D3D11-aware hardware H.264 encoder"]
    fn keeps_up_with_1080p30_from_encode_targets() {
        live_1080p30(true, Policy::Off);
    }

    /// As [`keeps_up_with_1080p30_from_encode_targets`], through the GPU vendor's own
    /// encoder: run both with `--nocapture` to compare their reports.
    #[test]
    #[ignore = "needs an NVIDIA or AMD GPU with NV12 textures and a hardware H.264 encoder"]
    fn keeps_up_with_1080p30_directly() {
        live_1080p30(true, Policy::On);
    }

    /// As [`keeps_up_with_1080p30_from_encode_targets`], with CPU NV12 frames into the
    /// same hardware MFT, which separates the encoder's own pace from the D3D11 interop.
    #[test]
    #[ignore = "needs a GPU with a hardware H.264 encoder"]
    fn keeps_up_with_1080p30_from_cpu_frames_in_hardware() {
        live_1080p30(false, Policy::Off);
    }

    /// Whether `enc` is the direct encoder `policy` asks for, or an MFT for `Off`.
    fn assert_path(enc: &dyn jstream_platform::VideoEncoder, policy: Policy) {
        let direct = enc.info().name.ends_with("(direct)");
        assert_eq!(
            direct,
            policy == Policy::On,
            "{policy:?} opened {}",
            enc.info().name
        );
    }

    #[allow(
        clippy::print_stderr,
        reason = "the report is the measurement the direct-encoder comparison needs; --nocapture shows it"
    )]
    fn live_1080p30(gpu_path: bool, policy: Policy) {
        use std::collections::VecDeque;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use jstream_platform::media::{
            ColorInfo, FrameSize, MediaTime, PixelFormat, Timebase, VideoFrame, VideoFrameInfo,
        };
        use jstream_platform::{
            GpuInterop, HardwarePreference, PlatformError, RateControl, VideoEncoderConfig,
            VideoSurface,
        };

        use crate::WindowsGpu;

        const FRAMES: u32 = 300;
        const QUEUE: usize = 8;
        let period = Duration::from_secs(1) / 30;
        let size = FrameSize::new(1920, 1080).expect("size");
        let config = VideoEncoderConfig {
            codec: Codec::H264,
            size,
            input_format: PixelFormat::Nv12,
            frame_period: Timebase::new(1, 30).expect("30 fps"),
            rate_control: RateControl::Cbr { kbps: 12_000 },
            keyframe_interval: 60,
            hardware: HardwarePreference::Require,
        };
        let gpu = WindowsGpu::new();
        let context = gpu.open_device().expect("open the media adapter's device");
        let opening = Instant::now();
        let mut enc = if gpu_path {
            MfCodecs::with_direct(policy)
                .on_context(&context)
                .expect("our context")
                .expect("MF has a GPU path")
                .video_encoder(&config)
        } else {
            MfCodecs::new().video_encoder(&config)
        }
        .unwrap_or_else(|e| panic!("a hardware H.264 encoder: {e}"));
        let opened = opening.elapsed();
        assert!(enc.info().hardware);
        assert_path(enc.as_ref(), policy);
        let making = Instant::now();
        let ring: Vec<_> = if gpu_path {
            (0..QUEUE + 2)
                .map(|_| gpu.encode_target(&context, size).expect("encode target"))
                .collect()
        } else {
            Vec::new()
        };
        let made = making.elapsed();
        let tb = Timebase::MPEG_90K;
        let mut out = Vec::new();
        let mut queue: VecDeque<(VideoSurface, Instant)> = VecDeque::new();
        let (mut accepted, mut dropped, mut busy, mut starved) = (0u32, 0u32, 0u32, 0u32);
        let (mut waited, mut longest_wait, mut late) = (Duration::ZERO, Duration::ZERO, 0u32);
        let (mut encoding, mut drawing, mut longest_draw) =
            (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let mut last_accept: Option<Instant> = None;
        let mut longest_gap = Duration::ZERO;
        let start = Instant::now();
        for i in 0..FRAMES {
            let due = start + period * i;
            // Feed the encoder until this frame is due, as an encode thread polls.
            loop {
                enc.poll(&mut out).expect("poll");
                while enc.can_accept() {
                    let Some((frame, queued)) = queue.pop_front() else {
                        break;
                    };
                    let began = Instant::now();
                    match enc.encode(frame) {
                        Ok(()) => {
                            accepted += 1;
                            let wait = began - queued;
                            waited += wait;
                            longest_wait = longest_wait.max(wait);
                            if began.elapsed() + wait > period {
                                late += 1;
                            }
                            if let Some(last) = last_accept {
                                longest_gap = longest_gap.max(began - last);
                            }
                            last_accept = Some(began);
                        }
                        Err(PlatformError::Busy { .. }) => busy += 1,
                        Err(e) => panic!("encode: {e}"),
                    }
                    encoding += began.elapsed();
                    enc.poll(&mut out).expect("poll");
                }
                if Instant::now() >= due {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let pts = MediaTime::new(i64::from(i) * 3000, tb);
            let drawn = Instant::now();
            let frame = if gpu_path {
                // A target only the ring holds: the encoder let go of it once copied.
                let Some(target) = ring.iter().find(|t| Arc::strong_count(t.sync()) == 1) else {
                    starved += 1;
                    continue;
                };
                draw_target(&context, target, f64::from(i % 30) / 30.0);
                VideoSurface::Gpu(target.clone().with_pts(pts))
            } else {
                let info = VideoFrameInfo {
                    size,
                    format: PixelFormat::Nv12,
                    color: ColorInfo::default(),
                    pts,
                };
                VideoSurface::Cpu(VideoFrame::zeroed(info).expect("frame"))
            };
            let draw = drawn.elapsed();
            drawing += draw;
            longest_draw = longest_draw.max(draw);
            if queue.len() == QUEUE {
                queue.pop_front();
                dropped += 1;
            }
            queue.push_back((frame, Instant::now()));
        }
        let ran = start.elapsed();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let per = |d: Duration, n: u32| ms(d) / f64::from(n.max(1));
        let report = format!(
            "{} path, {}: opened in {:.0} ms, ring made in {:.0} ms; over {:.1} s: {accepted} of \
             {FRAMES} frames encoded ({:.1} fps), {dropped} dropped at the full queue, {busy} \
             refused busy, {starved} with no free target, {late} late; a frame waited {:.1} ms \
             on average for the encoder ({:.0} ms at most), the longest gap between two frames \
             it took was {:.0} ms; encode calls {:.2} ms each; draws {:.2} ms each ({:.1} ms at \
             most); {} packets",
            if gpu_path { "GPU" } else { "CPU" },
            enc.info().name,
            ms(opened),
            ms(made),
            ran.as_secs_f64(),
            f64::from(accepted) / ran.as_secs_f64(),
            per(waited, accepted),
            ms(longest_wait),
            ms(longest_gap),
            per(encoding, accepted + busy),
            per(drawing, FRAMES - starved),
            ms(longest_draw),
            out.len(),
        );
        enc.finish(&mut out).expect("finish");
        eprintln!("{report}");
        assert!(
            accepted >= FRAMES * 95 / 100,
            "the hardware encoder fell behind at 1080p30: {report}"
        );
        // Release the encoder's textures before the context's device.
        drop(enc);
        drop(queue);
        drop(ring);
        drop(context);
    }

    fn encode_from_targets(codec: Codec, policy: Policy) {
        use std::sync::Arc;

        use jstream_platform::media::{FrameSize, MediaTime, PixelFormat, Timebase};
        use jstream_platform::{
            GpuInterop, HardwarePreference, PlatformError, RateControl, VideoEncoderConfig,
            VideoSurface,
        };

        use crate::WindowsGpu;

        let gpu = WindowsGpu::new();
        let context = gpu.open_device().expect("open the media adapter's device");
        let codecs = MfCodecs::with_direct(policy)
            .on_context(&context)
            .expect("our context")
            .expect("MF has a GPU path");
        let size = FrameSize::new(1280, 720).expect("size");
        let mut enc = codecs
            .video_encoder(&VideoEncoderConfig {
                codec,
                size,
                input_format: PixelFormat::Nv12,
                frame_period: Timebase::new(1, 30).expect("30 fps"),
                rate_control: RateControl::Cbr { kbps: 3000 },
                keyframe_interval: 30,
                hardware: HardwarePreference::Require,
            })
            .unwrap_or_else(|e| {
                panic!("a D3D11-aware hardware {codec:?} encoder on the context's adapter: {e}")
            });
        assert!(enc.info().hardware);
        assert_path(enc.as_ref(), policy);
        let ring: Vec<_> = (0..3)
            .map(|_| gpu.encode_target(&context, size).expect("encode target"))
            .collect();
        let tb = Timebase::MPEG_90K;
        let mut out = Vec::new();
        let mut sent = 0;
        for i in 0..60i64 {
            let target = &ring[i as usize % ring.len()];
            // The encoder dropped its clone after copying, so the ring holds the only one.
            assert_eq!(
                Arc::strong_count(target.sync()),
                1,
                "frame {i}: the target is still held"
            );
            // A moving shade, so the encoder has something to code.
            draw_target(&context, target, (i % 30) as f64 / 30.0);
            for _ in 0..1000 {
                enc.poll(&mut out).expect("poll");
                if enc.can_accept() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let frame = target.clone().with_pts(MediaTime::new(i * 3000, tb));
            enc.encode(VideoSurface::Gpu(frame)).expect("encode");
            sent += 1;
            enc.poll(&mut out).expect("poll");
        }
        // A CPU frame is refused on the GPU path, without ending the stream.
        let cpu =
            jstream_platform::media::VideoFrame::zeroed(jstream_platform::media::VideoFrameInfo {
                size,
                format: PixelFormat::Nv12,
                color: jstream_platform::media::ColorInfo::default(),
                pts: MediaTime::new(60 * 3000, tb),
            })
            .expect("frame");
        for _ in 0..1000 {
            enc.poll(&mut out).expect("poll");
            if enc.can_accept() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(matches!(
            enc.encode(VideoSurface::Cpu(cpu)),
            Err(PlatformError::Unsupported { .. })
        ));
        enc.finish(&mut out).expect("finish");
        assert!(
            out.len() >= sent - 2,
            "{} packets for {sent} frames",
            out.len()
        );
        assert!(out[0].is_keyframe(), "the first packet is a keyframe");
        assert_eq!(out[0].pts(), MediaTime::new(0, tb));
        for w in out.windows(2) {
            assert!(w[0].pts().ticks() < w[1].pts().ticks(), "pts increase");
        }
        assert_framing(codec, &out);
        // Release the encoder's textures before the context's device.
        drop(enc);
        drop(codecs);
        drop(ring);
        drop(context);
    }

    /// Encodes 30 frames of 720p from encode targets with a keyframe interval of 300,
    /// asks for a keyframe before frame 10, and checks that frame 10's packet is one,
    /// with its parameter sets in-band.
    fn forced_keyframe(policy: Policy) {
        use std::sync::Arc;

        use jstream_platform::media::{FrameSize, MediaTime, PixelFormat, Timebase};
        use jstream_platform::{
            GpuInterop, HardwarePreference, RateControl, VideoEncoderConfig, VideoSurface,
        };

        use crate::WindowsGpu;

        let gpu = WindowsGpu::new();
        let context = gpu.open_device().expect("open the media adapter's device");
        let codecs = MfCodecs::with_direct(policy)
            .on_context(&context)
            .expect("our context")
            .expect("MF has a GPU path");
        let size = FrameSize::new(1280, 720).expect("size");
        let mut enc = codecs
            .video_encoder(&VideoEncoderConfig {
                codec: Codec::H264,
                size,
                input_format: PixelFormat::Nv12,
                frame_period: Timebase::new(1, 30).expect("30 fps"),
                rate_control: RateControl::Cbr { kbps: 3000 },
                keyframe_interval: 300,
                hardware: HardwarePreference::Require,
            })
            .unwrap_or_else(|e| panic!("a hardware H.264 encoder: {e}"));
        assert_path(enc.as_ref(), policy);
        let ring: Vec<_> = (0..3)
            .map(|_| gpu.encode_target(&context, size).expect("encode target"))
            .collect();
        let tb = Timebase::MPEG_90K;
        let mut out = Vec::new();
        for i in 0..30i64 {
            let target = &ring[i as usize % ring.len()];
            assert_eq!(Arc::strong_count(target.sync()), 1, "frame {i}: still held");
            draw_target(&context, target, (i % 30) as f64 / 30.0);
            for _ in 0..1000 {
                enc.poll(&mut out).expect("poll");
                if enc.can_accept() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            if i == 10 {
                enc.request_keyframe().expect("request a keyframe");
            }
            let frame = target.clone().with_pts(MediaTime::new(i * 3000, tb));
            enc.encode(VideoSurface::Gpu(frame)).expect("encode");
            enc.poll(&mut out).expect("poll");
        }
        enc.finish(&mut out).expect("finish");
        let keyframes: Vec<i64> = out
            .iter()
            .filter(|p| p.is_keyframe())
            .map(|p| p.pts().ticks() / 3000)
            .collect();
        assert_eq!(keyframes, [0, 10], "keyframes at frames {keyframes:?}");
        let forced = out
            .iter()
            .find(|p| p.pts() == MediaTime::new(10 * 3000, tb))
            .expect("frame 10's packet");
        assert!(
            nal_types(forced.data(), |b| b & 0x1F).contains(&7),
            "the forced keyframe carries an SPS"
        );
        drop(enc);
        drop(codecs);
        drop(ring);
        drop(context);
    }
}
