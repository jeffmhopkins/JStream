//! The `remote_camera` source: a phone's or tablet's camera, fed over the device's own
//! protocol connection
//! ([ADR-0283](../../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)).
//!
//! A paired device opens the source's page, `/camera/<source id>` on the network
//! listener, which sends `camera.attach` and then the camera's H.264 pictures and the
//! microphone's PCM sound as binary frames. Like a `webcam`, the source's pictures don't
//! come from [`Source::frame`]: the engine decodes the feed on a thread of its own and
//! the render thread reads it as a capture ([`CaptureSpec::Remote`]). Its sound is the
//! feed's, which the engine records as a source's own audio.
//!
//! Its settings say what the device is asked to send ([`remote_camera_format`]). They
//! are live: a change applies the next time a device attaches, and never interrupts the
//! picture. Its camera controls ([`remote_camera_controls`], ADR-0288) apply at once:
//! the engine sends the device each change.

use crate::SourceAudio;
use crate::capture::CaptureSpec;
use crate::describe::{kind, param};
use crate::source::{changed_non_live, setting};
use crate::{Context, Source, SourceError, SourceKind};
use jstream_browser::PageAudio;
use jstream_media::{AudioFormat, MediaTime, VideoFrame};
use jstream_platform::{AudioInputHandler, AudioStream};
use jstream_protocol::{
    CameraFacing, CameraFormat, EnumOption, KindDescriptor, ParamDescriptor, ParamType, Settings,
};
use serde_json::json;
use std::sync::Arc;

/// The `remote_camera` kind's ID.
pub const REMOTE_CAMERA: &str = "remote_camera";

/// The picture sizes a device may be asked for, as the `resolution` setting names them,
/// with their landscape width and height.
const RESOLUTIONS: [(&str, &str, u32, u32); 3] = [
    ("480p", "854 × 480", 854, 480),
    ("720p", "1280 × 720", 1280, 720),
    ("1080p", "1920 × 1080", 1920, 1080),
];

/// The frame rates a device may be asked for.
const FRAME_RATES: [(&str, &str, u32); 4] = [
    ("15", "15 fps", 15),
    ("24", "24 fps", 24),
    ("30", "30 fps", 30),
    ("60", "60 fps", 60),
];

/// The lowest and highest video bit rate, in kilobits per second.
const BITRATE_KBPS: (i64, i64) = (300, 20_000);

/// The `remote_camera` kind.
pub(crate) struct RemoteCameraKind(KindDescriptor);

impl RemoteCameraKind {
    pub(crate) fn new() -> Self {
        let options = |list: &mut dyn Iterator<Item = (&str, &str)>| ParamType::Enum {
            options: list
                .map(|(value, label)| EnumOption {
                    value: value.into(),
                    label: label.into(),
                })
                .collect(),
        };
        let p = |id: &str, label: &str, ty: ParamType, default, text: &str| ParamDescriptor {
            live: true,
            description: Some(text.into()),
            group: Some("Camera".into()),
            ..param(id, label, ty, default)
        };
        let params = vec![
            p(
                "resolution",
                "Resolution",
                options(&mut RESOLUTIONS.iter().map(|(v, l, ..)| (*v, *l))),
                json!("720p"),
                "The picture size the device is asked to send, for the device held \
                 sideways; held upright it sends the picture turned. A device that can't \
                 capture it sends the nearest size it can. Applies the next time a device \
                 connects.",
            ),
            p(
                "fps",
                "Frame rate",
                options(&mut FRAME_RATES.iter().map(|(v, l, _)| (*v, *l))),
                json!("30"),
                "The frames per second the device is asked to send. Applies the next time \
                 a device connects.",
            ),
            p(
                "bitrate_kbps",
                "Bit rate",
                ParamType::Int {
                    min: Some(BITRATE_KBPS.0),
                    max: Some(BITRATE_KBPS.1),
                    step: Some(100),
                    unit: Some("kbit/s".into()),
                },
                json!(4000),
                "The video bit rate the device encodes at. Higher looks better and needs \
                 a steadier Wi-Fi connection. Applies the next time a device connects.",
            ),
            p(
                "camera",
                "Camera",
                options(&mut [("back", "Back"), ("front", "Front")].into_iter()),
                json!("back"),
                "Which of the device's cameras the page starts with. The page can switch \
                 cameras while it sends.",
            ),
            p(
                "microphone",
                "Send microphone",
                ParamType::Bool,
                json!(true),
                "Whether the device sends its microphone's sound. Off, the device never \
                 asks for the microphone.",
            ),
            p(
                CAMERA_CONTROLS,
                "Camera controls",
                ParamType::RemoteCameraControls,
                json!({}),
                "The device camera's controls to set, by name, each to a number in the \
                 range `camera.controls` lists for it or to `\"auto\"` to let the camera \
                 set it: `{\"zoom\": 200, \"focus\": \"auto\"}`. A control left out keeps \
                 what the camera has. Applies at once while a device sends, and as the \
                 next one connects. Changing a control on the device sets it here too.",
            ),
        ];
        Self(KindDescriptor {
            params,
            ..kind(REMOTE_CAMERA, "Phone camera", true, true)
        })
    }
}

/// The `remote_camera` setting that holds its camera controls (ADR-0288).
pub const CAMERA_CONTROLS: &str = "camera_controls";

/// What a `remote_camera` source with these settings asks the device that feeds it to
/// set its camera's controls to: its `camera_controls` setting, or nothing when that
/// isn't an object. Unchecked: the descriptor checked it as it was stored.
pub fn remote_camera_controls(settings: &Settings) -> serde_json::Map<String, serde_json::Value> {
    settings
        .get(CAMERA_CONTROLS)
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// What a source of `kind_id` with these settings asks the device that feeds it to
/// send, or `None` when `kind_id` is not `remote_camera`. Settings are complete, as the
/// graph stores them; a missing or mistyped one reads as its default.
pub fn remote_camera_format(kind_id: &str, settings: &Settings) -> Option<CameraFormat> {
    if kind_id != REMOTE_CAMERA {
        return None;
    }
    let text = |id: &str| settings.get(id).and_then(serde_json::Value::as_str);
    let (_, _, width, height) = RESOLUTIONS
        .iter()
        .find(|(name, ..)| Some(*name) == text("resolution"))
        .unwrap_or(&RESOLUTIONS[1]);
    let (_, _, fps) = FRAME_RATES
        .iter()
        .find(|(name, ..)| Some(*name) == text("fps"))
        .unwrap_or(&FRAME_RATES[2]);
    let bitrate = settings
        .get("bitrate_kbps")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(4000)
        .clamp(BITRATE_KBPS.0, BITRATE_KBPS.1);
    let facing = text("camera")
        .and_then(CameraFacing::from_name)
        .unwrap_or_default();
    let microphone = settings
        .get("microphone")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    Some(
        CameraFormat::new(
            *width,
            *height,
            *fps,
            u32::try_from(bitrate).unwrap_or(4000),
        )
        .facing(facing)
        .microphone(microphone),
    )
}

/// A `remote_camera` source's sound, as its feed hands it on: 48 kHz stereo `f32`, the
/// mixer's own format, stamped on the media clock as it arrives, the way a browser
/// page's sound is (ADR-0283 decision 8). Mono sound is copied to both channels.
///
/// Pushing never waits and never allocates once its buffer has grown to the longest
/// packet: the feed's thread calls it as each packet arrives.
pub struct CameraSound {
    audio: Arc<PageAudio>,
    /// One packet's samples as `f32`, reused.
    scratch: std::sync::Mutex<Vec<f32>>,
}

impl std::fmt::Debug for CameraSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraSound").finish_non_exhaustive()
    }
}

impl CameraSound {
    /// Sound with no handler yet.
    pub fn new() -> Arc<Self> {
        Arc::new(CameraSound {
            audio: PageAudio::new(),
            scratch: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// Hands on one packet of interleaved signed 16-bit little-endian samples with
    /// `channels` channels (1 or 2), which arrived at `arrived` on the media clock. A
    /// trailing partial frame is ignored, and so is a packet of any other channel count.
    pub fn push_s16le(&self, bytes: &[u8], channels: u8, arrived: Option<MediaTime>) {
        if !matches!(channels, 1 | 2) {
            return;
        }
        let mut scratch = self
            .scratch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        scratch.clear();
        let frame_bytes = 2 * usize::from(channels);
        let whole = bytes.len() - bytes.len() % frame_bytes;
        scratch.extend(
            bytes[..whole]
                .chunks_exact(2)
                .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32_768.0),
        );
        if channels == 1 {
            let frames = scratch.len();
            self.audio.push_planar(&[&scratch[..]], frames, arrived);
        } else {
            self.audio.push_interleaved(&scratch, arrived);
        }
    }
}

impl SourceAudio for CameraSound {
    fn format(&self) -> AudioFormat {
        PageAudio::format()
    }

    fn open(&self, handler: Box<dyn AudioInputHandler>) -> Box<dyn AudioStream> {
        Box::new(self.audio.open(handler))
    }
}

impl SourceKind for RemoteCameraKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.0
    }

    fn create(&self, settings: &Settings, _: &Context) -> Result<Box<dyn Source>, SourceError> {
        // Checked here so a bad stored value is reported, not read as its default.
        for id in ["resolution", "fps", "camera"] {
            setting(settings, id)?
                .as_str()
                .ok_or_else(|| SourceError::Setting {
                    param: id.into(),
                    reason: "must be a string".into(),
                })?;
        }
        Ok(Box::new(RemoteCameraSource {
            descriptor: self.0.clone(),
            settings: settings.clone(),
            spec: CaptureSpec::Remote,
        }))
    }
}

/// A running `remote_camera` source.
struct RemoteCameraSource {
    descriptor: KindDescriptor,
    settings: Settings,
    spec: CaptureSpec,
}

impl Source for RemoteCameraSource {
    fn frame(&mut self, _: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        Err(SourceError::Captured {
            kind_id: REMOTE_CAMERA.into(),
        })
    }

    fn next_change(&self, _: MediaTime) -> Option<MediaTime> {
        None
    }

    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        if let Some(param) = changed_non_live(&self.descriptor, &self.settings, settings) {
            return Err(SourceError::NotLive {
                param: param.to_owned(),
            });
        }
        self.settings = settings.clone();
        Ok(())
    }

    fn capture(&self) -> Option<&CaptureSpec> {
        Some(&self.spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Settings {
        RemoteCameraKind::new()
            .0
            .params
            .iter()
            .map(|p| (p.id.clone(), p.default.clone()))
            .collect()
    }

    #[test]
    fn the_defaults_ask_for_720p30_from_the_back_camera_with_sound() {
        let format = remote_camera_format(REMOTE_CAMERA, &defaults()).unwrap();
        assert_eq!((format.width, format.height, format.fps), (1280, 720, 30));
        assert_eq!(format.bitrate_kbps, 4000);
        assert_eq!(format.facing, CameraFacing::Back);
        assert!(format.microphone);
        assert_eq!(remote_camera_format("webcam", &defaults()), None);
    }

    #[test]
    fn settings_name_the_format() {
        let mut settings = defaults();
        settings.insert("resolution", json!("1080p"));
        settings.insert("fps", json!("60"));
        settings.insert("bitrate_kbps", json!(999_999));
        settings.insert("camera", json!("front"));
        settings.insert("microphone", json!(false));
        let format = remote_camera_format(REMOTE_CAMERA, &settings).unwrap();
        assert_eq!((format.width, format.height, format.fps), (1920, 1080, 60));
        assert_eq!(format.bitrate_kbps, 20_000);
        assert_eq!(format.facing, CameraFacing::Front);
        assert!(!format.microphone);
    }

    #[test]
    fn the_camera_controls_are_the_setting_as_stored() {
        let mut settings = defaults();
        assert!(remote_camera_controls(&settings).is_empty());
        settings.insert(CAMERA_CONTROLS, json!({"zoom": 200, "focus": "auto"}));
        let controls = remote_camera_controls(&settings);
        assert_eq!(controls.get("zoom"), Some(&json!(200)));
        assert_eq!(controls.get("focus"), Some(&json!("auto")));
        settings.insert(CAMERA_CONTROLS, json!("zoom"));
        assert!(remote_camera_controls(&settings).is_empty());
    }

    /// Records what the sound hands on.
    struct Heard(std::sync::Arc<std::sync::Mutex<Vec<f32>>>);

    impl AudioInputHandler for Heard {
        fn on_packet(&mut self, packet: &jstream_platform::AudioPacket<'_>) {
            self.0.lock().unwrap().extend_from_slice(packet.samples);
        }
        fn on_error(&mut self, _: &jstream_platform::PlatformError) {}
    }

    #[test]
    fn sound_is_handed_on_as_stereo_f32() {
        let sound = CameraSound::new();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let _stream = sound.open(Box::new(Heard(std::sync::Arc::clone(&heard))));
        let mono: Vec<u8> = [16_384i16, -32_768]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        sound.push_s16le(&mono, 1, None);
        assert_eq!(*heard.lock().unwrap(), [0.5, 0.5, -1.0, -1.0]);
        heard.lock().unwrap().clear();
        let stereo: Vec<u8> = [16_384i16, 0, 0]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        sound.push_s16le(&stereo, 2, None);
        assert_eq!(
            *heard.lock().unwrap(),
            [0.5, 0.0],
            "a partial frame is left out"
        );
        sound.push_s16le(&stereo, 3, None);
        assert_eq!(heard.lock().unwrap().len(), 2, "3 channels are refused");
    }

    #[test]
    fn a_source_is_captured_and_its_settings_are_live() {
        let kind = RemoteCameraKind::new();
        let mut source = kind.create(&defaults(), &Context::default()).unwrap();
        assert_eq!(source.capture(), Some(&CaptureSpec::Remote));
        assert!(
            source
                .frame(MediaTime::new(0, jstream_media::Timebase::MILLIS))
                .is_err()
        );
        let mut changed = defaults();
        changed.insert("resolution", json!("480p"));
        assert!(source.update(&changed).is_ok());
    }
}
