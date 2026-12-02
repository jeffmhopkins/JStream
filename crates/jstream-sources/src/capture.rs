//! The `display`, `window`, `webcam` and `spout` sources: what the platform captures.
//!
//! Their frames don't come from [`Source::frame`]. The platform's capture backend (for
//! `webcam`, its video-device backend) delivers them, on its own thread, to the engine's
//! render thread, as CPU frames or as textures shared with the compositor. A capture source only says what to capture
//! ([`Source::capture`]); the engine starts and reads the capture.
//!
//! A `webcam` source has audio too (ADR-0140: a video capture device comes with its
//! paired audio stream): the input the platform pairs with its device, a webcam's
//! microphone or a capture card's HDMI audio. The engine records it as it records an
//! audio input ([`webcam_device`] says which device's pair).

use crate::describe::{kind, param};
use crate::source::{changed_non_live, setting};
use crate::{Context, Source, SourceError, SourceKind};
use jstream_media::{MediaTime, VideoFrame};
use jstream_protocol::{
    CaptureFormatPart, CaptureTargetKind, EnumOption, KindDescriptor, ParamType, Settings,
    parse_resolution,
};
use serde_json::json;
use std::sync::Arc;

/// The longest `target` setting, in characters. A Windows target ID is under 300.
const MAX_TARGET: u32 = 1024;

/// The `webcam` kind's ID.
const WEBCAM: &str = "webcam";

/// The video device a source of `kind_id` with these settings captures, whose paired
/// audio input is the source's sound: `Some(Some(id))` for the device with that ID,
/// `Some(None)` for the first device the platform lists, and `None` when `kind_id` is
/// not `webcam`. Settings are complete, as the graph stores them; a missing or mistyped
/// `device` reads as its default, the first device.
pub fn webcam_device(kind_id: &str, settings: &Settings) -> Option<Option<String>> {
    if kind_id != WEBCAM {
        return None;
    }
    let device = settings
        .get("device")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim();
    Some((!device.is_empty()).then(|| device.to_owned()))
}

/// What a capture source shows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CaptureSpec {
    /// A whole display: the one whose capture-backend target ID is given, or the
    /// primary display when `None`.
    Display(Option<String>),
    /// One top-level window: the one whose capture-backend target ID is given, or
    /// nothing when `None`.
    Window(Option<String>),
    /// A video capture device, such as a webcam or a capture card: the one whose
    /// video-device ID is given, or the first one listed when `None`, opened in a format
    /// with what the [`DeviceFormatWant`] asks for.
    Device(Option<String>, DeviceFormatWant),
    /// A device's camera fed over its protocol connection, for a `remote_camera`
    /// source (ADR-0283): the engine's feed for the source it is captured for.
    Remote,
    /// A Spout sender, another Windows program's video shared as a GPU texture
    /// (ADR-0317): the one whose capture-backend target ID is given, or the active sender
    /// when `None`, its alpha read as the [`SpoutAlpha`] says.
    Spout(Option<String>, SpoutAlpha),
}

/// How a `spout` source reads its sender's alpha (ADR-0317).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpoutAlpha {
    /// Ignored: every pixel is opaque, as other captures are.
    #[default]
    Opaque,
    /// Straight alpha: the colour as it is, with its alpha beside it.
    Straight,
    /// Premultiplied alpha: the colour already multiplied by its alpha, as TouchDesigner
    /// and other compositors send it.
    Premultiplied,
}

impl SpoutAlpha {
    /// The `alpha` setting's value for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opaque => "opaque",
            Self::Straight => "straight",
            Self::Premultiplied => "premultiplied",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        [Self::Opaque, Self::Straight, Self::Premultiplied]
            .into_iter()
            .find(|a| a.as_str() == value)
    }
}

/// What a `webcam` source asks of the format its device opens in: each part `None`
/// leaves it to the engine.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceFormatWant {
    /// The frame size, width by height.
    pub size: Option<(u32, u32)>,
    /// Frames per second, in hundredths (`2997` for 29.97).
    pub fps_centi: Option<u32>,
    /// The pixel format, as `capture.targets` names it (`mjpeg`, `nv12`, …).
    pub pixel_format: Option<String>,
    /// The program's frame rate, which the engine's choice of rate follows while
    /// `fps_centi` is `None`: a device faster than the canvas captures frames the program
    /// never shows. `None` when the source names a rate.
    pub canvas_fps: Option<u32>,
}

impl DeviceFormatWant {
    /// Whether it asks nothing of the format itself: no size, rate or pixel format.
    /// [`canvas_fps`](Self::canvas_fps) only guides the engine's choice.
    pub fn is_any(&self) -> bool {
        self.size.is_none() && self.fps_centi.is_none() && self.pixel_format.is_none()
    }
}

/// Frames per second in hundredths, rounded: how a frame rate is compared.
pub fn fps_centi(fps: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to a non-negative value well inside u32"
    )]
    let centi = (fps.clamp(0.0, 1.0e7) * 100.0).round() as u32;
    centi
}

/// Which of the capture kinds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    Display,
    Window,
    Device,
    Spout,
}

/// The `display`, `window`, `webcam` or `spout` kind.
pub(crate) struct CaptureKind {
    descriptor: KindDescriptor,
    flavor: Flavor,
}

impl CaptureKind {
    /// The `display` kind. An empty `target` captures the primary display, which is
    /// what a `display` source showed before it had settings.
    pub(crate) fn display() -> Self {
        Self::new("display", "Display capture", Flavor::Display)
    }

    /// The `window` kind. An empty `target` captures nothing.
    pub(crate) fn window() -> Self {
        Self::new("window", "Window capture", Flavor::Window)
    }

    /// The `webcam` kind: a webcam or capture card. An empty `device` captures the
    /// first device the platform lists.
    pub(crate) fn webcam() -> Self {
        Self::new(WEBCAM, "Webcam", Flavor::Device)
    }

    /// The `spout` kind (ADR-0317): a Spout sender on Windows. An empty `target`
    /// receives the active sender.
    pub(crate) fn spout() -> Self {
        Self::new("spout", "Spout input", Flavor::Spout)
    }

    fn new(id: &str, name: &str, flavor: Flavor) -> Self {
        let (param_id, label) = match flavor {
            Flavor::Display => ("target", "Display"),
            Flavor::Window => ("target", "Window"),
            Flavor::Device => ("device", "Device"),
            Flavor::Spout => ("target", "Sender"),
        };
        // A display or window names a `capture.targets` entry, so a UI can list them.
        let ty = match flavor {
            Flavor::Display => ParamType::CaptureTarget {
                kind: CaptureTargetKind::Display,
                max_len: MAX_TARGET,
            },
            Flavor::Window => ParamType::CaptureTarget {
                kind: CaptureTargetKind::Window,
                max_len: MAX_TARGET,
            },
            // Since protocol 0.90 a device is one too; before, it was a plain string.
            Flavor::Device => ParamType::CaptureTarget {
                kind: CaptureTargetKind::Device,
                max_len: MAX_TARGET,
            },
            Flavor::Spout => ParamType::CaptureTarget {
                kind: CaptureTargetKind::Spout,
                max_len: MAX_TARGET,
            },
        };
        let mut target = param(param_id, label, ty, json!(""));
        target.description = Some(match flavor {
            Flavor::Window => "The ID of the window to capture, as `capture.targets` lists \
                               it. Empty captures nothing."
                .into(),
            Flavor::Display => "The ID of the display to capture, as `capture.targets` lists \
                                it. Empty captures the primary display."
                .into(),
            Flavor::Device => "The ID of the webcam or capture card, as `capture.targets` \
                               lists it. Empty captures the first device listed."
                .into(),
            Flavor::Spout => "The ID of the Spout sender to receive, as `capture.targets` \
                              lists it (`spout:` and the sender's name). Empty receives the \
                              active sender. Spout runs on Windows only."
                .into(),
        });
        let mut params = vec![target];
        if flavor == Flavor::Spout {
            params.push(alpha_param());
        }
        if flavor == Flavor::Device {
            params.push(keep_open_param());
            params.extend(format_params(param_id));
            params.push(controls_param(param_id));
        }
        // A webcam or Spout sender has no pointer to show; a display or window capture
        // may leave it out.
        if matches!(flavor, Flavor::Display | Flavor::Window) {
            let mut show_cursor = param("show_cursor", "Show cursor", ParamType::Bool, json!(true));
            show_cursor.description = Some("Whether the pointer shows in the capture.".into());
            params.push(show_cursor);
        }
        Self {
            descriptor: KindDescriptor {
                params,
                // A webcam's paired audio is its sound; a display or window has none.
                ..kind(id, name, true, flavor == Flavor::Device)
            },
            flavor,
        }
    }

    /// What the settings say to capture. A device whose rate is the engine's choice
    /// follows `program_fps`, the program's frame rate.
    fn spec(&self, settings: &Settings, program_fps: u32) -> Result<CaptureSpec, SourceError> {
        let target = self.target(settings)?;
        Ok(match self.flavor {
            Flavor::Display => CaptureSpec::Display(target),
            Flavor::Window => CaptureSpec::Window(target),
            Flavor::Device => CaptureSpec::Device(target, format_want(settings, program_fps)?),
            Flavor::Spout => CaptureSpec::Spout(target, spout_alpha(settings)?),
        })
    }

    /// The target or device the settings name, `None` for the default.
    fn target(&self, settings: &Settings) -> Result<Option<String>, SourceError> {
        let param = &self.descriptor.params[0].id;
        let value = setting(settings, param)?;
        let target = value.as_str().ok_or_else(|| SourceError::Setting {
            param: param.clone(),
            reason: "must be a string".into(),
        })?;
        Ok((!target.is_empty()).then(|| target.to_owned()))
    }
}

/// A `spout` source's `alpha`: how the sender's alpha is read.
fn alpha_param() -> jstream_protocol::ParamDescriptor {
    let option = |a: SpoutAlpha, label: &str| EnumOption {
        value: a.as_str().into(),
        label: label.into(),
    };
    let mut p = param(
        "alpha",
        "Alpha",
        ParamType::Enum {
            options: vec![
                option(SpoutAlpha::Opaque, "Ignore (opaque)"),
                option(SpoutAlpha::Straight, "Straight"),
                option(SpoutAlpha::Premultiplied, "Premultiplied"),
            ],
        },
        json!(SpoutAlpha::Opaque.as_str()),
    );
    p.description = Some(
        "How the sender's alpha is read. `opaque` ignores it, so the picture shows as the \
         sender draws it on its own screen. `straight` keeps it, for a sender that sends \
         its colours as they are; `premultiplied` keeps it for one that sends them already \
         multiplied by their alpha, as TouchDesigner does. Picking the wrong one of the \
         two darkens or brightens soft edges."
            .into(),
    );
    p
}

/// A `spout` source's `alpha` setting.
fn spout_alpha(settings: &Settings) -> Result<SpoutAlpha, SourceError> {
    setting(settings, "alpha")?
        .as_str()
        .and_then(SpoutAlpha::parse)
        .ok_or_else(|| SourceError::Setting {
            param: "alpha".into(),
            reason: "must be `opaque`, `straight` or `premultiplied`".into(),
        })
}

/// The `webcam` setting that keeps its device open from the moment the project opens.
const KEEP_OPEN: &str = "keep_open";

/// A `webcam`'s `keep_open`: on, the engine opens the device as soon as the project
/// opens and keeps it running, so the first time the source is shown starts nothing; off,
/// the device opens only while the source is shown or in a warm scene. Live: turning it
/// off closes an unshown device at once, without building the source again.
fn keep_open_param() -> jstream_protocol::ParamDescriptor {
    let mut p = param(
        KEEP_OPEN,
        "Keep the device open",
        ParamType::Bool,
        json!(true),
    );
    p.description = Some(
        "Open the webcam or capture card as soon as the project opens, and keep it \
         running while the project is open, so the source shows at once the first time \
         it is shown. Off, the device opens only while the source is shown, and its \
         light stays off until then."
            .into(),
    );
    p.live = true;
    p
}

/// Whether a source of `kind_id` with these settings keeps its device open from the
/// moment the project opens: `None` when `kind_id` is not `webcam`. A missing or
/// mistyped `keep_open` reads as its default, on.
pub fn webcam_keeps_open(kind_id: &str, settings: &Settings) -> Option<bool> {
    (kind_id == WEBCAM).then(|| {
        settings
            .get(KEEP_OPEN)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    })
}

/// A `webcam`'s format parameters: its resolution, frame rate and pixel format, each
/// picked from what `capture.targets` lists for the device that `target` names.
fn format_params(target: &str) -> Vec<jstream_protocol::ParamDescriptor> {
    let part = |id: &str, label: &str, part, default, description: &str| {
        let mut p = param(
            id,
            label,
            ParamType::CaptureFormat {
                part,
                target: target.into(),
            },
            default,
        );
        p.description = Some(description.into());
        p.group = Some("Format".into());
        p
    };
    vec![
        part(
            "resolution",
            "Resolution",
            CaptureFormatPart::Resolution,
            json!(""),
            "The frame size to capture, as `<width>x<height>` (`1920x1080`), one the \
             device lists in `capture.targets`. Empty lets the engine choose: the largest \
             up to 1920x1080.",
        ),
        part(
            "fps",
            "Frame rate",
            CaptureFormatPart::Fps,
            json!(0),
            "The frames per second to capture, one the device lists for the resolution. \
             0 lets the engine choose: the program's frame rate, else the smallest \
             whole multiple of it, else the nearest faster rate, else the fastest.",
        ),
        part(
            "pixel_format",
            "Video format",
            CaptureFormatPart::PixelFormat,
            json!(""),
            "How the device sends its frames: `mjpeg` (compressed, decoded by the \
             engine), `yuy2`, `nv12`, `bgra` or `rgba`. Empty lets the engine \
             choose: uncompressed when it can, NV12 first.",
        ),
    ]
}

/// A `webcam`'s camera controls (#1196): set on the device as they change, live, so a
/// change never restarts the capture.
fn controls_param(target: &str) -> jstream_protocol::ParamDescriptor {
    let mut p = param(
        CAMERA_CONTROLS,
        "Camera controls",
        ParamType::CameraControls {
            target: target.into(),
        },
        json!({}),
    );
    p.description = Some(
        "The device's camera controls to set, by name, each to a number in the range \
         `capture.targets` lists for it or to `\"auto\"` to let the device set it: \
         `{\"exposure\": -6, \"white_balance\": \"auto\"}`. A control left out keeps what \
         the device has. Applied while the device captures, without restarting it."
            .into(),
    );
    p.group = Some("Camera".into());
    p.live = true;
    p
}

/// The `webcam` setting that holds its camera controls.
const CAMERA_CONTROLS: &str = "camera_controls";

/// What a `webcam` source's `camera_controls` setting sets one control to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraControlSetting {
    /// This value, by hand.
    Manual(i32),
    /// The device's automatic mode.
    Auto,
}

/// The camera controls a source of `kind_id` with these settings sets, by control name,
/// with its device as [`webcam_device`] gives it; `None` when `kind_id` is not
/// `webcam`. Entries that aren't an integer or `"auto"` are left out, as is a setting
/// that isn't an object (settings are checked before they are stored, so neither
/// happens to a stored one).
pub fn webcam_controls(
    kind_id: &str,
    settings: &Settings,
) -> Option<(
    Option<String>,
    std::collections::BTreeMap<String, CameraControlSetting>,
)> {
    let device = webcam_device(kind_id, settings)?;
    let controls = settings
        .get(CAMERA_CONTROLS)
        .and_then(serde_json::Value::as_object)
        .map(|object| {
            object
                .iter()
                .filter_map(|(name, v)| {
                    let setting = if v.as_str() == Some(jstream_protocol::CAMERA_CONTROL_AUTO) {
                        CameraControlSetting::Auto
                    } else {
                        CameraControlSetting::Manual(i32::try_from(v.as_i64()?).ok()?)
                    };
                    Some((name.clone(), setting))
                })
                .collect()
        })
        .unwrap_or_default();
    Some((device, controls))
}

/// What a `webcam`'s format settings ask, its rate following `program_fps` when the
/// `fps` setting is 0. A device that offers no format matching them opens in the
/// engine's choice, so they never stop a capture.
fn format_want(settings: &Settings, program_fps: u32) -> Result<DeviceFormatWant, SourceError> {
    let bad = |param: &str, reason: &str| SourceError::Setting {
        param: param.into(),
        reason: reason.into(),
    };
    let size = setting(settings, "resolution")?
        .as_str()
        .and_then(parse_resolution)
        .ok_or_else(|| bad("resolution", "must be `<width>x<height>` or empty"))?;
    let fps = setting(settings, "fps")?
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or_else(|| bad("fps", "must be a number of at least 0"))?;
    let pixel_format = setting(settings, "pixel_format")?
        .as_str()
        .ok_or_else(|| bad("pixel_format", "must be a string"))?
        .trim();
    Ok(DeviceFormatWant {
        size,
        fps_centi: (fps > 0.0).then(|| fps_centi(fps)),
        pixel_format: (!pixel_format.is_empty()).then(|| pixel_format.to_owned()),
        canvas_fps: (fps == 0.0).then_some(program_fps),
    })
}

impl SourceKind for CaptureKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.descriptor
    }

    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
        let show_cursor = match self.flavor {
            Flavor::Device | Flavor::Spout => true,
            Flavor::Display | Flavor::Window => setting(settings, "show_cursor")?
                .as_bool()
                .ok_or_else(|| SourceError::Setting {
                    param: "show_cursor".into(),
                    reason: "must be a boolean".into(),
                })?,
        };
        Ok(Box::new(CaptureSource {
            kind_id: self.descriptor.kind_id.clone(),
            descriptor: self.descriptor.clone(),
            settings: settings.clone(),
            spec: self.spec(settings, ctx.program_fps())?,
            show_cursor,
        }))
    }
}

/// A running `display`, `window`, `webcam` or `spout` source.
struct CaptureSource {
    kind_id: String,
    descriptor: KindDescriptor,
    settings: Settings,
    spec: CaptureSpec,
    show_cursor: bool,
}

impl Source for CaptureSource {
    fn frame(&mut self, _: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        Err(SourceError::Captured {
            kind_id: self.kind_id.clone(),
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

    fn show_cursor(&self) -> bool {
        self.show_cursor
    }
}
