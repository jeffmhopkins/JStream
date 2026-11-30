//! Codecs on Linux (ADR-0060 §6, §7).
//!
//! Video encode goes through VA-API, H.264, HEVC or AV1. Software H.264 is Cisco's OpenH264
//! binary, once the user has downloaded it (`crate::openh264`, ADR-0140): it serves
//! [`HardwarePreference::Avoid`], and `Prefer` on a machine with no VA-API H.264
//! encoder. There is no software HEVC or AV1 encoder: those are VA-API's alone.
//! H.264 decode, for the streams the engine encodes itself (the quality probe), is the
//! same OpenH264 library's decoder (ADR-0140); nothing else decodes here.
//! Audio encode is JStream's own AAC-LC encoder (`crate::aac`, ADR-0140 and ADR-0062),
//! unless the `aac-encoder` feature is off.
//! [`VaapiCodecs`] lists the encoders the probe finds, picks one for a configuration
//! and opens a VA-API session on it. On the engine's GPU context
//! (`Codecs::on_context`) it keeps the encoders on that device's render node, whose
//! sessions take the context's encode targets.

use jstream_platform::media::Codec;
use jstream_platform::{HardwarePreference, PlatformError, VideoEncoderConfig};

use crate::VaEncoder;

/// The VA-API encoder to open for `config`, out of `encoders` (the probe's order): the
/// first that encodes its codec.
///
/// # Errors
/// [`PlatformError::Unsupported`] for a codec other than H.264, HEVC and AV1 and for
/// [`HardwarePreference::Avoid`] (software H.264 is OpenH264's, not VA-API's, and there
/// is no software HEVC or AV1); [`PlatformError::MissingComponent`], with the distributions'
/// remedy, when no driver encodes the codec (ADR-0060 §6).
pub fn choose_encoder<'a>(
    encoders: &'a [VaEncoder],
    config: &VideoEncoderConfig,
) -> Result<&'a VaEncoder, PlatformError> {
    let component = match config.codec {
        Codec::H264 => "a VA-API driver with H.264 encode",
        Codec::Hevc => "a VA-API driver with HEVC encode",
        Codec::Av1 => "a VA-API driver with AV1 encode",
        other => {
            return Err(PlatformError::Unsupported {
                what: format!("{other:?} encoding on Linux (H.264, HEVC and AV1 only, ADR-0060)"),
            });
        }
    };
    if config.hardware == HardwarePreference::Avoid {
        return Err(PlatformError::Unsupported {
            what: match config.codec {
                Codec::H264 => "a software H.264 encoder through VA-API (software H.264 on \
                                Linux is Cisco's OpenH264, ADR-0140)"
                    .into(),
                other => {
                    format!("a software {other:?} encoder (Linux encodes it through VA-API only)")
                }
            },
        });
    }
    encoders
        .iter()
        .find(|e| e.profile.codec() == config.codec)
        .ok_or_else(|| PlatformError::MissingComponent {
            component,
            remedy: "on Intel, install intel-media-va-driver-non-free (Debian, Ubuntu) or \
                 intel-media-driver (Fedora); on AMD with Fedora's Mesa, install \
                 mesa-va-drivers-freeworld from RPM Fusion."
                .into(),
        })
}

#[cfg(target_os = "linux")]
pub use backend::VaapiCodecs;

#[cfg(target_os = "linux")]
mod backend {
    use std::os::unix::fs::MetadataExt;
    use std::sync::Arc;

    use jstream_platform::media::Codec;
    use jstream_platform::{
        AudioEncoder, AudioEncoderConfig, CodecDownload, CodecInfo, CodecRole, Codecs, GpuContext,
        HardwarePreference, PlatformError, VideoDecoder, VideoDecoderConfig, VideoEncoder,
        VideoEncoderConfig,
    };

    use super::choose_encoder;
    use crate::gpu::Shared;
    use crate::gpu::export::device_number;
    use crate::openh264::{
        Fetch, HttpsFetch, OPENH264_COMPONENT, OPENH264_DOWNLOAD_ID, OpenH264Store,
        openh264_decoder_info, openh264_encoder_info, wants_software,
    };
    use crate::vaapi::VaapiEncoder;
    use crate::{VaEncoder, probe_encoders};

    /// The `(major, minor)` of the device file at `node`.
    fn node_number(node: &str) -> Option<(u64, u64)> {
        std::fs::metadata(node)
            .ok()
            .map(|m| device_number(m.rdev()))
    }

    /// How an encoder is listed and reported.
    fn info(e: &VaEncoder) -> CodecInfo {
        let codec = e.profile.codec();
        let label = match codec {
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
            _ => "H.264",
        };
        CodecInfo {
            name: format!("VA-API {label} ({}, {})", e.vendor, e.node),
            codec,
            role: CodecRole::VideoEncoder,
            hardware: true,
        }
    }

    /// What downloads Cisco's OpenH264: HTTPS to Cisco's server unless a test gave
    /// its own.
    #[derive(Clone)]
    struct Fetcher(Option<Arc<dyn Fetch + Send + Sync>>);

    impl std::fmt::Debug for Fetcher {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(if self.0.is_some() {
                "Fetcher(given)"
            } else {
                "Fetcher(https)"
            })
        }
    }

    /// Codecs through VA-API (ADR-0060 §6): H.264, HEVC and AV1 encode sessions on the
    /// probe's encoders, on CPU frames, or on the GPU context's encode targets for the backend
    /// [`Codecs::on_context`] returns. And the Rust AAC-LC encoder.
    #[derive(Clone, Debug)]
    pub struct VaapiCodecs {
        /// What the probe found, or why it couldn't run (libva missing).
        encoders: Result<Vec<VaEncoder>, PlatformError>,
        /// Where Cisco's OpenH264 is kept once downloaded; `None` without a data folder.
        openh264: Option<OpenH264Store>,
        /// What downloads OpenH264 on a person's request.
        fetch: Fetcher,
        /// On the GPU context: its state. Encoders then take its encode targets only.
        gpu: Option<Arc<Shared>>,
    }

    impl VaapiCodecs {
        /// Probes the render nodes once. A missing libva isn't an error here: it is
        /// reported when an encoder is asked for.
        pub fn new() -> Self {
            Self {
                encoders: probe_encoders(),
                openh264: OpenH264Store::in_data_dir(),
                fetch: Fetcher(None),
                gpu: None,
            }
        }

        /// The same backend with Cisco's OpenH264 kept in `store`, not the data folder.
        pub fn with_openh264(mut self, store: OpenH264Store) -> Self {
            self.openh264 = Some(store);
            self
        }

        /// The same backend downloading OpenH264 through `fetch`, not HTTPS to Cisco's
        /// server, for tests (R-TEST-004).
        pub fn with_fetch(mut self, fetch: Arc<dyn Fetch + Send + Sync>) -> Self {
            self.fetch = Fetcher(Some(fetch));
            self
        }

        /// The OpenH264 store, for the download `id` names.
        ///
        /// # Errors
        /// [`PlatformError::Unsupported`] for any other `id`, and for OpenH264 when
        /// there is no data folder to keep it in.
        fn store_for(&self, id: &str) -> Result<&OpenH264Store, PlatformError> {
            if id != OPENH264_DOWNLOAD_ID {
                return Err(PlatformError::Unsupported {
                    what: format!("downloading the codec `{id}` (Linux downloads `openh264` only)"),
                });
            }
            self.openh264
                .as_ref()
                .ok_or_else(|| PlatformError::Unsupported {
                    what: "downloading OpenH264: JStream has no data folder to keep it in".into(),
                })
        }

        /// The software H.264 encoder (ADR-0140): Cisco's OpenH264, if downloaded.
        fn software_encoder(
            &self,
            config: &VideoEncoderConfig,
            hardware: usize,
        ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
            let mut result = match &self.openh264 {
                Some(store) => store.video_encoder(config),
                None => Err(PlatformError::MissingComponent {
                    component: OPENH264_COMPONENT,
                    remedy: "JStream has no data folder to download it to".into(),
                }),
            };
            // With no hardware encoder either, say both ways out (ADR-0060 §6).
            if hardware == 0
                && let Err(PlatformError::MissingComponent { remedy, .. }) = &mut result
            {
                remedy.push_str(
                    "; or, for hardware encoding, install a VA-API driver with H.264 encode",
                );
            }
            result
        }
    }

    impl Default for VaapiCodecs {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Codecs for VaapiCodecs {
        fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
            let encoders = self.encoders.as_deref().unwrap_or_default();
            let installed = self
                .openh264
                .as_ref()
                .is_some_and(OpenH264Store::is_installed);
            let software = installed
                .then(|| [openh264_encoder_info(), openh264_decoder_info()])
                .into_iter()
                .flatten();
            let video = encoders.iter().map(info).chain(software);
            #[cfg(feature = "aac-encoder")]
            let list = video.chain([crate::aac::aac_encoder_info()]).collect();
            #[cfg(not(feature = "aac-encoder"))]
            let list = video.collect();
            Ok(list)
        }

        fn video_encoder(
            &self,
            config: &VideoEncoderConfig,
        ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
            // OpenH264 stands in for the VA-API H.264 encoders only.
            let hardware = self.encoders.as_ref().map_or(0, |e| {
                e.iter()
                    .filter(|e| e.profile.codec() == Codec::H264)
                    .count()
            });
            if self.gpu.is_some() && config.hardware == HardwarePreference::Avoid {
                // OpenH264 reads CPU frames; the engine opens it on the CPU backend.
                return Err(PlatformError::Unsupported {
                    what: format!("a software {:?} encoder on GPU frames", config.codec),
                });
            }
            if self.gpu.is_none() && wants_software(hardware, config) {
                return self.software_encoder(config, hardware);
            }
            let encoders = self.encoders.as_ref().map_err(Clone::clone)?;
            let encoder = choose_encoder(encoders, config)?;
            Ok(Box::new(VaapiEncoder::open_on(
                encoder,
                config,
                info(encoder),
                self.gpu.clone(),
            )?))
        }

        fn audio_encoder(
            &self,
            config: &AudioEncoderConfig,
        ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
            #[cfg(feature = "aac-encoder")]
            {
                crate::aac::RustAacEncoder::open(config)
                    .map(|e| Box::new(e) as Box<dyn AudioEncoder>)
            }
            #[cfg(not(feature = "aac-encoder"))]
            {
                Err(PlatformError::Unsupported {
                    what: format!(
                        "{:?} encoding on Linux (this build has the AAC encoder switched \
                         off, ADR-0062)",
                        config.codec
                    ),
                })
            }
        }

        fn video_decoder(
            &self,
            config: &VideoDecoderConfig,
        ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
            if config.codec != Codec::H264 {
                return Err(PlatformError::Unsupported {
                    what: format!(
                        "{:?} decoding on Linux (H.264 only, through Cisco's OpenH264, \
                         ADR-0140)",
                        config.codec
                    ),
                });
            }
            match &self.openh264 {
                Some(store) => store.video_decoder(config),
                None => Err(PlatformError::MissingComponent {
                    component: OPENH264_COMPONENT,
                    remedy: "JStream has no data folder to download it to".into(),
                }),
            }
        }

        /// Never Cisco's OpenH264, which decodes only the engine's own streams, nor
        /// FFmpeg, which decodes only media files (ADR-0140, ADR-0072). VA-API decoding of
        /// a received stream is still to come, so a received stream doesn't decode on
        /// Linux yet (ADR-0283).
        fn received_video_decoder(
            &self,
            config: &VideoDecoderConfig,
        ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
            Err(PlatformError::Unsupported {
                what: format!(
                    "decoding {:?} received from another device on Linux (VA-API decoding of \
                     a received stream is not built yet, ADR-0283)",
                    config.codec
                ),
            })
        }

        /// Cisco's OpenH264, when there is a data folder to keep it in (ADR-0140).
        fn downloads(&self) -> Vec<CodecDownload> {
            self.openh264
                .iter()
                .map(OpenH264Store::download_info)
                .collect()
        }

        /// Downloads Cisco's OpenH264 from Cisco's server and checks it against the
        /// pin (`OpenH264Store::install`). Only on a person's request (ADR-0140).
        fn download(&self, id: &str) -> Result<(), PlatformError> {
            let store = self.store_for(id)?;
            match &self.fetch.0 {
                Some(fetch) => store.install(fetch.as_ref()),
                None => store.install(&HttpsFetch::new()?),
            }
        }

        fn delete_download(&self, id: &str) -> Result<(), PlatformError> {
            self.store_for(id)?.remove()
        }

        /// These codecs on `context`, when it can export encode targets and a VA-API
        /// encoder runs on its device: the encoders whose render node is the context's
        /// (VA-API and Vulkan must share the GPU for the DMA-BUF to import). `Ok(None)`
        /// otherwise, and the engine keeps CPU frames.
        fn on_context(
            &self,
            context: &GpuContext,
        ) -> Result<Option<Arc<dyn Codecs>>, PlatformError> {
            let shared = Shared::of(context, "VaapiCodecs::on_context")?;
            let Some(node) = shared.export.as_ref().map(|e| e.render_node) else {
                return Ok(None);
            };
            let Ok(encoders) = &self.encoders else {
                return Ok(None);
            };
            let on_device: Vec<VaEncoder> = encoders
                .iter()
                .filter(|e| node_number(&e.node) == Some(node))
                .cloned()
                .collect();
            if on_device.is_empty() {
                return Ok(None);
            }
            Ok(Some(Arc::new(Self {
                encoders: Ok(on_device),
                openh264: self.openh264.clone(),
                fetch: self.fetch.clone(),
                gpu: Some(shared),
            })))
        }
    }
}

#[cfg(test)]
mod tests {
    use jstream_platform::media::{Codec, FrameSize, PixelFormat, Timebase};
    use jstream_platform::{HardwarePreference, PlatformError, RateControl, VideoEncoderConfig};

    use super::choose_encoder;
    use crate::{H264Profile, VaEncoder, VaEntrypoint, VaProfile};

    fn config(codec: Codec, hardware: HardwarePreference) -> VideoEncoderConfig {
        VideoEncoderConfig {
            codec,
            size: FrameSize::new(1920, 1080).expect("valid size"),
            input_format: PixelFormat::Nv12,
            frame_period: Timebase::new(1, 60).expect("valid period"),
            rate_control: RateControl::Cbr { kbps: 6000 },
            keyframe_interval: 120,
            hardware,
        }
    }

    fn intel() -> VaEncoder {
        VaEncoder {
            node: "/dev/dri/renderD128".into(),
            vendor: "Intel iHD driver".into(),
            profile: VaProfile::H264(H264Profile::High),
            entrypoint: VaEntrypoint::EncSliceLp,
        }
    }

    fn intel_hevc() -> VaEncoder {
        VaEncoder {
            profile: VaProfile::HevcMain,
            ..intel()
        }
    }

    fn amd_hevc() -> VaEncoder {
        VaEncoder {
            node: "/dev/dri/renderD129".into(),
            vendor: "Mesa Gallium driver".into(),
            profile: VaProfile::HevcMain,
            entrypoint: VaEntrypoint::EncSlice,
        }
    }

    #[test]
    fn h264_picks_the_first_encoder() {
        let encoders = [intel()];
        let chosen = choose_encoder(&encoders, &config(Codec::H264, HardwarePreference::Prefer))
            .expect("an encoder");
        assert_eq!(chosen.node, "/dev/dri/renderD128");
        assert!(
            choose_encoder(&encoders, &config(Codec::H264, HardwarePreference::Require)).is_ok()
        );
    }

    #[test]
    fn each_codec_picks_its_first_encoder() {
        // The probe lists a node's H.264 encoder before its HEVC one.
        let encoders = [intel(), intel_hevc(), amd_hevc()];
        let h264 = choose_encoder(&encoders, &config(Codec::H264, HardwarePreference::Prefer))
            .expect("an H.264 encoder");
        assert_eq!(h264, &intel());
        let hevc = choose_encoder(&encoders, &config(Codec::Hevc, HardwarePreference::Require))
            .expect("an HEVC encoder");
        assert_eq!(hevc, &intel_hevc());
        let other_node = [intel(), amd_hevc()];
        let hevc = choose_encoder(
            &other_node,
            &config(Codec::Hevc, HardwarePreference::Prefer),
        )
        .expect("an HEVC encoder");
        assert_eq!(hevc.node, "/dev/dri/renderD129");
        let amd_av1 = VaEncoder {
            profile: VaProfile::Av1Main,
            ..amd_hevc()
        };
        let with_av1 = [intel(), intel_hevc(), amd_hevc(), amd_av1.clone()];
        let av1 = choose_encoder(&with_av1, &config(Codec::Av1, HardwarePreference::Prefer))
            .expect("an AV1 encoder");
        assert_eq!(av1, &amd_av1);
        // An HEVC-only machine has no H.264 encoder to give.
        assert!(matches!(
            choose_encoder(
                &[amd_hevc()],
                &config(Codec::H264, HardwarePreference::Prefer)
            ),
            Err(PlatformError::MissingComponent { .. })
        ));
    }

    #[test]
    fn refusals_say_why() {
        let encoders = [intel(), intel_hevc()];
        for (codec, hw) in [
            (Codec::Aac, HardwarePreference::Prefer),
            (Codec::H264, HardwarePreference::Avoid),
            // There is no software HEVC or AV1 encoder on Linux.
            (Codec::Hevc, HardwarePreference::Avoid),
            (Codec::Av1, HardwarePreference::Avoid),
        ] {
            assert!(matches!(
                choose_encoder(&encoders, &config(codec, hw)),
                Err(PlatformError::Unsupported { .. })
            ));
        }
        // No encode driver for the codec is something to install (ADR-0060 §6).
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            let refused = choose_encoder(&[], &config(codec, HardwarePreference::Prefer));
            assert!(matches!(
                refused,
                Err(PlatformError::MissingComponent { .. })
            ));
        }
        match choose_encoder(&[intel()], &config(Codec::Hevc, HardwarePreference::Prefer)) {
            Err(PlatformError::MissingComponent { component, .. }) => {
                assert_eq!(component, "a VA-API driver with HEVC encode");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
