//! Kind descriptors: what the engine reports about each source or filter kind, so every
//! client can render and validate settings without code per kind (ADR-0025,
//! docs/adr/0025-typed-settings-kind-descriptors.md).
//!
//! The protocol defines these shapes once and never a type per kind. The checks on one
//! value ([`ParamDescriptor::check`]) are pure functions here, so the engine's graph and
//! any other implementation share them.

use crate::query::CaptureTargetKind;
use crate::settings::{AssetRoot, Reference};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// What a kind is: a source kind, or a filter kind for video or audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum KindCategory {
    /// A source kind (`source.create` with `builtin { kind }`).
    Source,
    /// A video filter kind.
    VideoFilter,
    /// An audio filter kind.
    AudioFilter,
    /// A transition kind, which a transition preset names (ADR-0037).
    Transition,
    /// A category this version of the protocol doesn't know. Never sent; produced only
    /// when parsing a `kind.list` from a newer server.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// One kind in a `kind.list` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KindSummary {
    /// The kind's ID: a bare name for a built-in kind (`image`), `<pack>/<effect>` for a
    /// pack kind.
    pub kind_id: String,
    /// What the kind is.
    pub category: KindCategory,
    /// Display name.
    pub name: String,
    /// The descriptor's version. Stored settings record the version they were written
    /// with.
    pub version: u32,
    /// An effect-pack kind the engine quarantined after a GPU device loss was blamed on
    /// it (0.61, `gpu.device_lost`), or after it ran too long on the GPU (0.102,
    /// `gpu.effect_slow`): its filters are bypassed until a person re-enables it
    /// (`effect.enable`). Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quarantined: bool,
}

/// Everything a client needs to show and edit one kind's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KindDescriptor {
    /// The kind's ID, as in [`KindSummary::kind_id`].
    pub kind_id: String,
    /// What the kind is.
    pub category: KindCategory,
    /// Display name.
    pub name: String,
    /// The descriptor's version.
    pub version: u32,
    /// Whether the kind produces video.
    pub video: bool,
    /// Whether the kind produces audio.
    pub audio: bool,
    /// The parameters, in display order. Their IDs are unique within the kind.
    pub params: Vec<ParamDescriptor>,
    /// For a `video_filter` kind that draws outside its input (a drop shadow, a glow, an
    /// outline): the most it can draw beyond each edge, in pixels, at any settings
    /// (ADR-0065 §5, since 0.43). An item's effects layer is padded by the sum over its
    /// enabled effects, so a live edit never resizes it. On a source's or a scene's chain
    /// it is ignored, since the output there is the input's size. Omitted for none,
    /// and for every other category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_outset_px: Option<u32>,
}

impl KindDescriptor {
    /// The summary `kind.list` reports.
    pub fn summary(&self) -> KindSummary {
        KindSummary {
            kind_id: self.kind_id.clone(),
            category: self.category,
            name: self.name.clone(),
            version: self.version,
            quarantined: false,
        }
    }

    /// The parameter with this ID.
    pub fn param(&self, id: &str) -> Option<&ParamDescriptor> {
        self.params.iter().find(|p| p.id == id)
    }

    /// A JSON Schema (draft 2020-12) of a complete settings map of this kind, generated
    /// from the parameters. `kind.describe` returns it beside the descriptor.
    ///
    /// It describes the stored map. A `source.set_settings` patch may also send `null`
    /// for any parameter, to reset it to its default.
    pub fn settings_schema(&self) -> Value {
        let properties: Map<String, Value> = self
            .params
            .iter()
            .map(|p| (p.id.clone(), p.value_schema()))
            .collect();
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": format!("{} settings", self.name),
            "type": "object",
            "properties": properties,
            "additionalProperties": false,
        })
    }
}

/// One parameter of a kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ParamDescriptor {
    /// Unique within the kind, and stable across versions.
    pub id: String,
    /// The value's type and its constraints, flattened into this object under the `type`
    /// tag.
    #[serde(flatten)]
    pub ty: ParamType,
    /// The value a new source gets when it doesn't set this parameter.
    pub default: Value,
    /// Display label.
    pub label: String,
    /// A longer explanation for UIs and agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// One line a client shows beside the control, not only in a tooltip: what setting
    /// it gives away (0.93, ADR-0124). A client that predates it ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// UI hint: the group to show it in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// UI hint: shown only among advanced settings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advanced: bool,
    /// UI hint: shown only while another parameter has a given value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_if: Option<VisibleIf>,
    /// Whether a change applies without restarting the source or filter (a colour), or
    /// restarts it (a capture device). `live.set` may override a live parameter during a
    /// gesture (ADR-0032).
    #[serde(default)]
    pub live: bool,
}

/// A UI hint: show a parameter only while parameter `param` equals `equals`. Hints never
/// affect validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VisibleIf {
    /// The parameter whose value decides.
    pub param: String,
    /// The value it must have.
    pub equals: Value,
}

/// A parameter's type and constraints.
///
/// Serialized with an internal `type` tag. A client that meets a type it doesn't know
/// parses it as [`ParamType::Unknown`] and shows the parameter read-only, so adding a
/// type is a minor protocol change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ParamType {
    /// `true` or `false`.
    Bool,
    /// A whole number.
    Int {
        /// Smallest allowed value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        /// Largest allowed value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
        /// UI hint: the increment a control steps by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<i64>,
        /// Display unit (`px`, `ms`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// A finite number.
    Float {
        /// Smallest allowed value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        /// Largest allowed value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        /// UI hint: the increment a control steps by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
        /// Display unit (`dB`, `%`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// One of a fixed set of strings.
    Enum {
        /// The allowed values, in display order.
        options: Vec<EnumOption>,
    },
    /// A colour: `#rrggbb`, or `#rrggbbaa` when `alpha` is true.
    Color {
        /// Whether the value may carry an alpha byte.
        alpha: bool,
    },
    /// Text.
    String {
        /// UI hint: shown as multi-line text.
        #[serde(default)]
        multiline: bool,
        /// Longest allowed value, in characters.
        max_len: u32,
    },
    /// A file reference (`{"type":"asset","root":…,"path":…}`) or `null`.
    Asset {
        /// The accepted file extensions, lower case without the dot (`png`). Empty
        /// accepts any file.
        #[serde(default)]
        accept: Vec<String>,
    },
    /// A scene reference (`{"type":"scene","scene_id":…}`) or `null`.
    Scene,
    /// A source reference (`{"type":"source","source_id":…}`) or `null`.
    Source {
        /// Accept only sources that produce this. Omitted accepts any source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        media: Option<Media>,
    },
    /// A bus reference (`{"type":"bus","bus_id":…}`) or `null`. Since 0.24.
    Bus,
    /// The ID of a display or window, as `capture.targets` lists it, so a UI can offer
    /// the targets of that kind to pick from: a string, empty for the kind's default.
    /// Since 0.50.
    CaptureTarget {
        /// The kind of target it names.
        kind: CaptureTargetKind,
        /// Longest allowed value, in characters.
        max_len: u32,
    },
    /// One part of the format a video capture device is opened in, picked from the
    /// formats `capture.targets` lists for the device that parameter `target` names, so
    /// a UI can offer those. Since 0.90. Its value is `part`'s:
    /// [`CaptureFormatPart::Resolution`] a size as `<width>x<height>` (`1920x1080`),
    /// [`CaptureFormatPart::Fps`] frames per second, [`CaptureFormatPart::PixelFormat`]
    /// one of [`PIXEL_FORMATS`]. Its default, `""` or `0`, leaves that part to the
    /// engine.
    CaptureFormat {
        /// Which part of the format.
        part: CaptureFormatPart,
        /// The ID of the parameter naming the device, a
        /// [`ParamType::CaptureTarget`] of kind `device`.
        target: String,
    },
    /// The camera controls set on a video capture device (exposure, focus, white
    /// balance and the like), each picked from the controls `capture.targets` lists
    /// for the device that parameter `target` names, so a UI can offer those with their
    /// ranges. Since 0.105. Its value is an object from a control's `name` to an
    /// integer, which sets it by hand, or `"auto"`, which hands it to the device; a
    /// control not in the object is left as the device has it. Its default is `{}`.
    CameraControls {
        /// The ID of the parameter naming the device, a
        /// [`ParamType::CaptureTarget`] of kind `device`.
        target: String,
    },
    /// The camera controls set on the device that feeds a `remote_camera` source (zoom,
    /// exposure, focus, white balance, torch and the like), each picked from the
    /// controls `camera.controls` lists for that source, so a UI can offer those with
    /// their ranges (0.215, ADR-0289). Its value is a [`ParamType::CameraControls`]
    /// value: an object from a control's `name` to an integer, which sets it by hand,
    /// or `"auto"`, which hands it to the device; a control not in the object is left as
    /// the device has it. Its default is `{}`.
    RemoteCameraControls,
    /// How a `grid` source draws a cell in each state it reads (ADR-0171 decision 9), so a
    /// UI can offer a table of them. Since 0.156. Its value is an object from a state's
    /// text (1 to [`MAX_LOOK_NAME`] bytes, no control characters) to a look:
    /// `{"color": "#rrggbb" | "cell", "brightness": 0..1, "blink_hz": 0..16}`, where
    /// `"cell"` is the cell's own colour from the data, `brightness` defaults to 1 and
    /// `blink_hz` to 0 (steady). At most [`MAX_LOOKS`] entries; [`LOOK_ABSENT`] names the
    /// look of a cell the data doesn't have. Its default names only that one.
    Looks,
    /// Where a 3D model's named objects stand within it (since 0.206), so a UI can move
    /// and turn each one on its own. Its value is an object from an object's name, as
    /// `source.sizes` lists the model's `objects`, to a pose:
    /// `{"offset": [x, y, z], "rotation": [x, y, z]}`. `offset` moves the object in the
    /// model's own space (x right, y down, z toward the viewer), in the pixels
    /// `source.sizes` reports the model's size and depth in, each at most
    /// [`MAX_OBJECT_OFFSET`] either way; `rotation` turns it about the centre of its box
    /// by degrees about z, then y, then x, as an item's `rotation_deg`, `turn_deg` and
    /// `tilt_deg` turn it (x is its tilt, y its turn, z its roll), each from −360 to 360.
    /// Either may be omitted for zeros. At most [`MAX_OBJECT_POSES`] entries, each name
    /// 1 to [`MAX_OBJECT_NAME`] bytes. A name the model doesn't have is kept and draws
    /// nothing. Its default, `{}`, leaves every object where the file puts it.
    ObjectPoses,
    /// A type this version of the protocol doesn't know. Never sent; produced only when
    /// parsing a descriptor from a newer server.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// The most entries a [`ParamType::ObjectPoses`] value holds: as many objects as
/// `source.sizes` lists for a model.
pub const MAX_OBJECT_POSES: usize = 256;

/// The longest object name a [`ParamType::ObjectPoses`] value takes, in bytes.
pub const MAX_OBJECT_NAME: usize = 256;

/// The furthest a [`ParamType::ObjectPoses`] entry moves an object along an axis, in
/// the model's pixels.
pub const MAX_OBJECT_OFFSET: f64 = 100_000.0;

/// The most a [`ParamType::ObjectPoses`] entry turns an object about an axis, in degrees.
pub const MAX_OBJECT_ROTATION: f64 = 360.0;

/// Checks a [`ParamType::ObjectPoses`] value.
fn check_object_poses(value: &Value) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err("must be an object of object names to poses".into());
    };
    if object.len() > MAX_OBJECT_POSES {
        return Err(format!("poses more than {MAX_OBJECT_POSES} objects"));
    }
    let triple = |v: &Value, limit: f64| {
        v.as_array().is_some_and(|parts| {
            parts.len() == 3
                && parts.iter().all(|p| {
                    p.as_f64()
                        .is_some_and(|n| n.is_finite() && n.abs() <= limit)
                })
        })
    };
    for (name, pose) in object {
        if name.is_empty() || name.len() > MAX_OBJECT_NAME {
            return Err(format!(
                "has an object name that isn't 1 to {MAX_OBJECT_NAME} bytes"
            ));
        }
        let Some(pose) = pose.as_object() else {
            return Err(format!("the pose of `{name}` must be an object"));
        };
        for (field, v) in pose {
            let ok = match field.as_str() {
                "offset" => triple(v, MAX_OBJECT_OFFSET),
                "rotation" => triple(v, MAX_OBJECT_ROTATION),
                _ => {
                    return Err(format!(
                        "the pose of `{name}` has `{field}`; a pose takes `offset` and `rotation`"
                    ));
                }
            };
            if !ok {
                return Err(format!(
                    "the pose of `{name}`: `offset` must be three numbers within ±{MAX_OBJECT_OFFSET}, `rotation` three within ±{MAX_OBJECT_ROTATION}"
                ));
            }
        }
    }
    Ok(())
}

/// The most entries a [`ParamType::Looks`] value holds.
pub const MAX_LOOKS: usize = 32;

/// The longest state text a [`ParamType::Looks`] entry is named by, in bytes.
pub const MAX_LOOK_NAME: usize = 63;

/// The fastest a [`ParamType::Looks`] entry blinks, in blinks a second.
pub const MAX_BLINK_HZ: f64 = 16.0;

/// The [`ParamType::Looks`] entry for a cell the data doesn't have: no message for its
/// column, no list entry for its row, or no state text.
pub const LOOK_ABSENT: &str = "absent";

/// The `color` of a [`ParamType::Looks`] entry that takes the cell's own colour.
pub const LOOK_CELL_COLOR: &str = "cell";

/// Checks a [`ParamType::Looks`] value.
fn check_looks(value: &Value) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err("must be an object of state texts to looks".into());
    };
    if object.len() > MAX_LOOKS {
        return Err(format!("names more than {MAX_LOOKS} looks"));
    }
    for (name, look) in object {
        if name.is_empty() || name.len() > MAX_LOOK_NAME || name.chars().any(char::is_control) {
            return Err(format!(
                "has a state that isn't 1 to {MAX_LOOK_NAME} bytes without control characters"
            ));
        }
        let Some(look) = look.as_object() else {
            return Err(format!("look `{name}` must be an object"));
        };
        for (field, v) in look {
            let ok = match field.as_str() {
                "color" => v
                    .as_str()
                    .is_some_and(|c| c == LOOK_CELL_COLOR || is_hex_color(c)),
                "brightness" => v.as_f64().is_some_and(|b| (0.0..=1.0).contains(&b)),
                "blink_hz" => v
                    .as_f64()
                    .is_some_and(|b| (0.0..=MAX_BLINK_HZ).contains(&b)),
                _ => {
                    return Err(format!(
                        "look `{name}` has `{field}`; a look takes `color`, `brightness` and `blink_hz`"
                    ));
                }
            };
            if !ok {
                return Err(format!(
                    "look `{name}`: `color` must be `#rrggbb` or \"cell\", `brightness` 0 to 1, `blink_hz` 0 to {MAX_BLINK_HZ}"
                ));
            }
        }
    }
    Ok(())
}

/// Whether `c` is `#rrggbb`.
fn is_hex_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Which part of a video capture device's format a [`ParamType::CaptureFormat`]
/// parameter picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CaptureFormatPart {
    /// The frame size: `<width>x<height>`, or `""` for the engine's choice.
    Resolution,
    /// Frames per second: a number from 0 to [`MAX_CAPTURE_FPS`], `0` for the engine's
    /// choice.
    Fps,
    /// How the device encodes its frames: one of [`PIXEL_FORMATS`], or `""` for the
    /// engine's choice.
    PixelFormat,
    /// A part this version of the protocol doesn't know. Never sent.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// The `pixel_format` values a [`CaptureFormatPart::PixelFormat`] parameter takes
/// besides `""`, as a `capture.targets` format names them.
pub const PIXEL_FORMATS: [&str; 5] = ["mjpeg", "yuy2", "nv12", "bgra", "rgba"];

/// The highest frame rate a [`CaptureFormatPart::Fps`] parameter takes.
pub const MAX_CAPTURE_FPS: f64 = 1000.0;

/// The longest side a [`CaptureFormatPart::Resolution`] parameter takes, in pixels.
pub const MAX_CAPTURE_SIDE: u32 = 16384;

/// Parses a [`CaptureFormatPart::Resolution`] value: `Some(None)` for `""`,
/// `Some(Some((width, height)))` for `<width>x<height>` with each side from 1 to
/// [`MAX_CAPTURE_SIDE`], and `None` for anything else.
pub fn parse_resolution(value: &str) -> Option<Option<(u32, u32)>> {
    let value = value.trim();
    if value.is_empty() {
        return Some(None);
    }
    let (w, h) = value.split_once('x')?;
    let side = |s: &str| {
        let s = s.trim();
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
            .filter(|n| (1..=MAX_CAPTURE_SIDE).contains(n))
    };
    Some(Some((side(w)?, side(h)?)))
}

/// The most controls a [`ParamType::CameraControls`] value names.
pub const MAX_CAMERA_CONTROLS: usize = 32;

/// The longest control name a [`ParamType::CameraControls`] value takes, in bytes.
pub const MAX_CAMERA_CONTROL_NAME: usize = 64;

/// The value of a [`ParamType::CameraControls`] entry that hands a control to the
/// device.
pub const CAMERA_CONTROL_AUTO: &str = "auto";

/// Checks a [`ParamType::CameraControls`] value: an object of at most
/// [`MAX_CAMERA_CONTROLS`] entries, each named by lowercase letters, digits and `_` (at
/// most [`MAX_CAMERA_CONTROL_NAME`] bytes) and set to a 32-bit integer or `"auto"`.
/// Names the engine doesn't know pass, so a newer UI's controls stay storable; the
/// engine leaves them unset.
fn check_camera_controls(value: &Value) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err("must be an object of control names to integers or \"auto\"".into());
    };
    if object.len() > MAX_CAMERA_CONTROLS {
        return Err(format!("names more than {MAX_CAMERA_CONTROLS} controls"));
    }
    for (name, v) in object {
        let named = !name.is_empty()
            && name.len() <= MAX_CAMERA_CONTROL_NAME
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !named {
            return Err(format!(
                "has a control name that isn't 1 to {MAX_CAMERA_CONTROL_NAME} lowercase letters, digits or `_`"
            ));
        }
        let ok = v.as_str() == Some(CAMERA_CONTROL_AUTO)
            || v.as_i64().is_some_and(|n| i32::try_from(n).is_ok());
        if !ok {
            return Err(format!(
                "sets control `{name}` to something other than a 32-bit integer or \"auto\""
            ));
        }
    }
    Ok(())
}

/// Checks a [`ParamType::CaptureFormat`] value.
fn check_capture_format(part: CaptureFormatPart, value: &Value) -> Result<(), String> {
    match part {
        CaptureFormatPart::Resolution => match value.as_str().map(parse_resolution) {
            Some(Some(_)) => Ok(()),
            _ => Err(format!(
                "must be a size as `<width>x<height>`, each side 1 to {MAX_CAPTURE_SIDE}, or \"\" for the engine's choice"
            )),
        },
        CaptureFormatPart::Fps => {
            let Some(n) = value.as_f64() else {
                return Err("must be a number".into());
            };
            check_range(n, Some(0.0), Some(MAX_CAPTURE_FPS))
        }
        CaptureFormatPart::PixelFormat => {
            let Some(s) = value.as_str() else {
                return Err("must be a string".into());
            };
            if s.is_empty() || PIXEL_FORMATS.contains(&s) {
                Ok(())
            } else {
                Err(format!(
                    "must be one of {}, or \"\" for the engine's choice",
                    PIXEL_FORMATS.join(", ")
                ))
            }
        }
        CaptureFormatPart::Unknown => Err("has a format part this engine can't check".into()),
    }
}

/// One option of an [`ParamType::Enum`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EnumOption {
    /// The value stored in settings.
    pub value: String,
    /// Display label.
    pub label: String,
}

/// What a source produces, for restricting a source reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Media {
    /// Pictures.
    Video,
    /// Sound.
    Audio,
}

impl ParamDescriptor {
    /// Whether the parameter holds a reference (asset, scene, source or bus), and so
    /// accepts `null` for "no reference".
    pub fn is_reference(&self) -> bool {
        matches!(
            self.ty,
            ParamType::Asset { .. } | ParamType::Scene | ParamType::Source { .. } | ParamType::Bus
        )
    }

    /// Checks `value` against this parameter's type and constraints, reading nothing
    /// else: whether a referenced scene, source or bus exists (and what it produces) is the
    /// graph's check. `null` passes only for a reference parameter. Values are never
    /// clamped. The error is the reason, for an `invalid_argument` that names the
    /// parameter.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        match &self.ty {
            ParamType::Bool => value
                .is_boolean()
                .then_some(())
                .ok_or_else(|| "must be true or false".to_owned()),
            ParamType::Int { min, max, .. } => {
                let Some(n) = value.as_i64() else {
                    return Err("must be a whole number".into());
                };
                check_range(n, *min, *max)
            }
            ParamType::Float { min, max, .. } => {
                let Some(n) = value.as_f64() else {
                    return Err("must be a number".into());
                };
                check_range(n, *min, *max)
            }
            ParamType::Enum { options } => {
                let Some(s) = value.as_str() else {
                    return Err("must be a string".into());
                };
                if options.iter().any(|o| o.value == s) {
                    Ok(())
                } else {
                    let names: Vec<&str> = options.iter().map(|o| o.value.as_str()).collect();
                    Err(format!("must be one of {}", names.join(", ")))
                }
            }
            ParamType::Color { alpha } => {
                let ok = value.as_str().is_some_and(|s| is_color(s, *alpha));
                ok.then_some(()).ok_or_else(|| {
                    if *alpha {
                        "must be a colour as `#rrggbb` or `#rrggbbaa`".to_owned()
                    } else {
                        "must be a colour as `#rrggbb`".to_owned()
                    }
                })
            }
            ParamType::String { max_len, .. } | ParamType::CaptureTarget { max_len, .. } => {
                let Some(s) = value.as_str() else {
                    return Err("must be a string".into());
                };
                let len = s.chars().count();
                if u64::try_from(len).unwrap_or(u64::MAX) > u64::from(*max_len) {
                    return Err(format!("must be at most {max_len} characters long"));
                }
                Ok(())
            }
            ParamType::Asset { accept } => match reference(value, "asset")? {
                None => Ok(()),
                Some(Reference::Asset { root, path }) => {
                    check_asset_path(root, &path)?;
                    check_extension(&path, accept)
                }
                Some(_) => Err(not_a_reference("asset")),
            },
            ParamType::Scene => match reference(value, "scene")? {
                None | Some(Reference::Scene { .. }) => Ok(()),
                Some(_) => Err(not_a_reference("scene")),
            },
            ParamType::Source { .. } => match reference(value, "source")? {
                None | Some(Reference::Source { .. }) => Ok(()),
                Some(_) => Err(not_a_reference("source")),
            },
            ParamType::Bus => match reference(value, "bus")? {
                None | Some(Reference::Bus { .. }) => Ok(()),
                Some(_) => Err(not_a_reference("bus")),
            },
            ParamType::CaptureFormat { part, .. } => check_capture_format(*part, value),
            ParamType::CameraControls { .. } | ParamType::RemoteCameraControls => {
                check_camera_controls(value)
            }
            ParamType::Looks => check_looks(value),
            ParamType::ObjectPoses => check_object_poses(value),
            ParamType::Unknown => Err("has a type this engine can't check".into()),
        }
    }

    /// The JSON Schema of one value of this parameter, with its label, description and
    /// default.
    fn value_schema(&self) -> Value {
        let null_or = |schema: Value| json!({"anyOf": [{"type": "null"}, schema]});
        let mut schema = match &self.ty {
            ParamType::Bool => json!({"type": "boolean"}),
            ParamType::Int { min, max, .. } => {
                bounded("integer", min.map(Value::from), max.map(Value::from))
            }
            ParamType::Float { min, max, .. } => {
                bounded("number", min.map(Value::from), max.map(Value::from))
            }
            ParamType::Enum { options } => {
                json!({"enum": options.iter().map(|o| o.value.clone()).collect::<Vec<_>>()})
            }
            ParamType::Color { alpha } => {
                let pattern = if *alpha {
                    "^#[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?$"
                } else {
                    "^#[0-9A-Fa-f]{6}$"
                };
                json!({"type": "string", "pattern": pattern})
            }
            ParamType::String { max_len, .. } | ParamType::CaptureTarget { max_len, .. } => {
                json!({"type": "string", "maxLength": max_len})
            }
            ParamType::Asset { .. } => null_or(json!({
                "type": "object",
                "properties": {
                    "type": {"const": "asset"},
                    "root": {"enum": ["collection", "app", "absolute"]},
                    "path": {"type": "string"},
                },
                "required": ["type", "root", "path"],
            })),
            ParamType::Scene => null_or(json!({
                "type": "object",
                "properties": {"type": {"const": "scene"}, "scene_id": {"type": "string"}},
                "required": ["type", "scene_id"],
            })),
            ParamType::Source { .. } => null_or(json!({
                "type": "object",
                "properties": {"type": {"const": "source"}, "source_id": {"type": "string"}},
                "required": ["type", "source_id"],
            })),
            ParamType::Bus => null_or(json!({
                "type": "object",
                "properties": {"type": {"const": "bus"}, "bus_id": {"type": "string"}},
                "required": ["type", "bus_id"],
            })),
            ParamType::CaptureFormat { part, .. } => match part {
                // A hint: the check (`parse_resolution`, sides to `MAX_CAPTURE_SIDE`) is
                // what holds.
                CaptureFormatPart::Resolution => json!({
                    "type": "string",
                    "pattern": "^([1-9][0-9]{0,4}x[1-9][0-9]{0,4})?$",
                }),
                CaptureFormatPart::Fps => bounded(
                    "number",
                    Some(Value::from(0)),
                    Some(Value::from(MAX_CAPTURE_FPS)),
                ),
                CaptureFormatPart::PixelFormat => {
                    let mut values = vec![""];
                    values.extend(PIXEL_FORMATS);
                    json!({"enum": values})
                }
                CaptureFormatPart::Unknown => json!({}),
            },
            ParamType::CameraControls { .. } | ParamType::RemoteCameraControls => json!({
                "type": "object",
                "maxProperties": MAX_CAMERA_CONTROLS,
                "propertyNames": {"pattern": "^[a-z0-9_]{1,64}$"},
                "additionalProperties": {"anyOf": [
                    {"type": "integer", "minimum": i32::MIN, "maximum": i32::MAX},
                    {"const": CAMERA_CONTROL_AUTO},
                ]},
            }),
            ParamType::Looks => json!({
                "type": "object",
                "maxProperties": MAX_LOOKS,
                "propertyNames": {
                    "minLength": 1,
                    "maxLength": MAX_LOOK_NAME,
                    "pattern": "^[^\\u0000-\\u001f\\u007f]+$",
                    "description": "A state's text: 1 to 63 bytes of UTF-8 (the server counts bytes), no control characters.",
                },
                "additionalProperties": {
                    "type": "object",
                    "properties": {
                        "color": {"anyOf": [
                            {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$"},
                            {"const": LOOK_CELL_COLOR},
                        ]},
                        "brightness": {"type": "number", "minimum": 0, "maximum": 1},
                        "blink_hz": {"type": "number", "minimum": 0, "maximum": MAX_BLINK_HZ},
                    },
                    "additionalProperties": false,
                },
            }),
            ParamType::ObjectPoses => {
                let triple = |limit: f64| {
                    json!({
                        "type": "array",
                        "items": {"type": "number", "minimum": -limit, "maximum": limit},
                        "minItems": 3,
                        "maxItems": 3,
                    })
                };
                json!({
                    "type": "object",
                    "maxProperties": MAX_OBJECT_POSES,
                    "propertyNames": {
                        "minLength": 1,
                        "maxLength": MAX_OBJECT_NAME,
                        "description": "An object's name, as source.sizes lists the model's objects: 1 to 256 bytes of UTF-8 (the server counts bytes).",
                    },
                    "additionalProperties": {
                        "type": "object",
                        "properties": {
                            "offset": triple(MAX_OBJECT_OFFSET),
                            "rotation": triple(MAX_OBJECT_ROTATION),
                        },
                        "additionalProperties": false,
                    },
                })
            }
            ParamType::Unknown => json!({}),
        };
        if let Some(object) = schema.as_object_mut() {
            object.insert("title".into(), Value::from(self.label.clone()));
            if let Some(description) = &self.description {
                object.insert("description".into(), Value::from(description.clone()));
            }
            object.insert("default".into(), self.default.clone());
        }
        schema
    }
}

fn bounded(ty: &str, min: Option<Value>, max: Option<Value>) -> Value {
    let mut schema = json!({ "type": ty });
    if let Some(object) = schema.as_object_mut() {
        if let Some(min) = min {
            object.insert("minimum".into(), min);
        }
        if let Some(max) = max {
            object.insert("maximum".into(), max);
        }
    }
    schema
}

fn check_range<T: PartialOrd + std::fmt::Display + Copy>(
    n: T,
    min: Option<T>,
    max: Option<T>,
) -> Result<(), String> {
    match (min, max) {
        (Some(lo), Some(hi)) if n < lo || n > hi => Err(format!("must be from {lo} to {hi}")),
        (Some(lo), None) if n < lo => Err(format!("must be at least {lo}")),
        (None, Some(hi)) if n > hi => Err(format!("must be at most {hi}")),
        _ => Ok(()),
    }
}

fn is_color(s: &str, alpha: bool) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 6 || (alpha && hex.len() == 8)) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `None` for `null`, the reference for an object tagged `want`, else an error.
fn reference(value: &Value, want: &str) -> Result<Option<Reference>, String> {
    if value.is_null() {
        return Ok(None);
    }
    Reference::from_value(value)
        .map(Some)
        .ok_or_else(|| not_a_reference(want))
}

/// The reason a value isn't the `want` reference a parameter takes: it names the
/// reference's shape, since a first try is often a bare path or id (#1021).
///
/// `want` is a reference's `type` tag: `"asset"`, `"scene"`, `"source"` or `"bus"`.
/// Sources share it for the checks they repeat after the graph has validated their
/// settings, so both give the same reason (#1081).
#[must_use]
pub fn not_a_reference(want: &str) -> String {
    match want {
        "asset" => "must be an asset reference or null: an object such as \
                    `{\"type\": \"asset\", \"root\": \"absolute\", \"path\": \"/path/to/file.png\"}` \
                    (`root` `collection` or `app` takes a path relative to that folder)"
            .to_owned(),
        _ => format!(
            "must be a {want} reference or null: an object such as \
             `{{\"type\": \"{want}\", \"{want}_id\": \"<id>\"}}`"
        ),
    }
}

/// Whether Win32 opens the path component `name` as a DOS device rather than a file.
///
/// The stem (the name before its first `.`, without trailing spaces, compared without
/// regard to ASCII case) is `CON`, `PRN`, `AUX`, `NUL`, `COM0`–`COM9`, `COM¹`–`COM³`,
/// `LPT0`–`LPT9`, `LPT¹`–`LPT³`, `CONIN$` or `CONOUT$`. So `nul`, `NUL `, `nul.`,
/// `Con.png` and `CON .png` are devices, and `CONSOLE.png`, `nul1.png` and `COM10.png`
/// are not. Only the last component matters, under any root: Win32 opens a device named
/// there in any folder (`C:\x\CON`, or `CON.png` joined to a root folder), while a
/// device name earlier in the path fails to open, and on other systems it is an
/// ordinary folder name.
fn is_dos_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => ["COM", "LPT"].iter().any(|port| {
            upper.strip_prefix(port).is_some_and(|n| {
                matches!(n.as_bytes(), [b'0'..=b'9']) || matches!(n, "\u{b9}" | "\u{b2}" | "\u{b3}")
            })
        }),
    }
}

/// The path rules of an asset reference under `root`.
///
/// Under `collection` and `app` the path is relative: `/` separators, and no empty or
/// `..` segment, drive letter, leading `/`, backslash or `:`. Under `absolute` it must be
/// absolute (`/…`, `\…`, `C:/…` or `C:\…`) and still has no `..` segment. It must not
/// start with two separators, which on Windows name a UNC share (`\\host\share\…`) or a
/// device (`\\.\…`, `\\?\…`): opening one would send the engine's credentials to that
/// host. Nor may it contain `:` other than a drive letter's, or `?` or `*`, which
/// Win32 never allows in a file name and which name an NT object path (`\??\UNC\…`,
/// `\??\GLOBALROOT\Device\…`). Under every root, the last component must not name a
/// DOS device, which Win32 opens in place of a file in any folder: a stem (the name
/// before its first `.`, without trailing spaces, in any ASCII case) of `CON`, `PRN`,
/// `AUX`, `NUL`, `COM0`–`COM9`, `COM¹`–`COM³`, `LPT0`–`LPT9`, `LPT¹`–`LPT³`, `CONIN$` or
/// `CONOUT$`.
pub fn check_asset_path(root: AssetRoot, path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("the asset path must not be empty".into());
    }
    let segments = || path.split(['/', '\\']);
    if segments().any(|s| s == "..") {
        return Err("the asset path must not contain a `..` segment".into());
    }
    let drive =
        path.len() >= 2 && path.as_bytes()[1] == b':' && path.as_bytes()[0].is_ascii_alphabetic();
    match root {
        AssetRoot::Absolute => {
            let rest = if drive { &path[2..] } else { path };
            let separator = |c: char| c == '/' || c == '\\';
            if !rest.starts_with(separator) {
                Err("an `absolute` asset path must be absolute".into())
            } else if rest[1..].starts_with(separator) {
                Err("an `absolute` asset path must not start with two separators".into())
            } else if rest.contains(':') {
                // On Windows `C:\a.png:s` names an NTFS alternate data stream of `a.png`.
                Err("an `absolute` asset path must not contain `:` but a drive letter's".into())
            } else if rest.contains(['?', '*']) {
                // Win32 never allows `?` or `*` in a file name; `\??\…` is an NT object
                // path (`\??\UNC\host\…`, `\??\GLOBALROOT\Device\…`).
                Err("an `absolute` asset path must not contain `?` or `*`".into())
            } else if segments().next_back().is_some_and(is_dos_device_name) {
                Err("an `absolute` asset path must not end in a DOS device name".into())
            } else {
                Ok(())
            }
        }
        _ => {
            if path.contains('\\') {
                Err("a relative asset path uses `/` separators".into())
            } else if path.starts_with('/') || drive {
                Err("a relative asset path must not start with `/` or a drive letter".into())
            } else if path.contains(':') {
                // On Windows `a.png:s` names an NTFS alternate data stream of `a.png`.
                Err("a relative asset path must not contain `:`".into())
            } else if segments().any(str::is_empty) {
                Err("a relative asset path must not have an empty segment".into())
            } else if segments().next_back().is_some_and(is_dos_device_name) {
                // Joined to the root folder, `CON.png` still opens the device on Windows.
                Err("a relative asset path must not end in a DOS device name".into())
            } else {
                Ok(())
            }
        }
    }
}

fn check_extension(path: &str, accept: &[String]) -> Result<(), String> {
    if accept.is_empty() {
        return Ok(());
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    if ext.as_ref().is_some_and(|e| accept.contains(e)) {
        return Ok(());
    }
    let takes: Vec<String> = accept.iter().map(|e| format!(".{e}")).collect();
    let takes = match takes.as_slice() {
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
        [] => String::new(),
    };
    Err(match ext {
        Some(ext) => format!(
            "`{name}` is a .{ext} file, which this setting doesn't read: it takes {takes} files"
        ),
        None => format!("`{name}` has no file extension: this setting takes {takes} files"),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CaptureFormatPart, EnumOption, KindCategory, KindDescriptor, KindSummary, ParamDescriptor,
        ParamType, parse_resolution,
    };
    use crate::query::CaptureTargetKind;
    use crate::settings::AssetRoot;
    use serde_json::{Value, json};

    fn param(id: &str, ty: ParamType, default: Value) -> ParamDescriptor {
        ParamDescriptor {
            warning: None,
            id: id.into(),
            ty,
            default,
            label: id.into(),
            description: None,
            group: None,
            advanced: false,
            visible_if: None,
            live: true,
        }
    }

    #[test]
    fn param_type_is_flattened_under_the_type_tag() {
        let p = param(
            "size",
            ParamType::Int {
                min: Some(1),
                max: Some(8),
                step: None,
                unit: Some("px".into()),
            },
            json!(4),
        );
        let wire = serde_json::to_value(&p).expect("serializes");
        assert_eq!(
            wire,
            json!({"id": "size", "type": "int", "min": 1, "max": 8, "unit": "px",
                   "default": 4, "label": "size", "live": true})
        );
        assert_eq!(
            serde_json::from_value::<ParamDescriptor>(wire).ok(),
            Some(p)
        );
    }

    #[test]
    fn unknown_param_types_from_a_newer_server_parse() {
        let parsed = serde_json::from_value::<ParamDescriptor>(json!({
            "id": "m", "type": "matrix", "rows": 3, "default": null, "label": "M"
        }))
        .expect("parses");
        assert_eq!(parsed.ty, ParamType::Unknown);
        assert_eq!(parsed.id, "m");
    }

    #[test]
    fn unknown_kind_categories_from_a_newer_server_parse() {
        let parsed = serde_json::from_value::<KindSummary>(json!({
            "kind_id": "x", "category": "midi_filter", "name": "X", "version": 1
        }))
        .expect("parses");
        assert_eq!(parsed.category, KindCategory::Unknown);
    }

    #[test]
    fn values_are_checked_not_clamped() {
        let int = param(
            "n",
            ParamType::Int {
                min: Some(0),
                max: Some(10),
                step: None,
                unit: None,
            },
            json!(0),
        );
        assert!(int.check(&json!(10)).is_ok());
        assert_eq!(int.check(&json!(11)), Err("must be from 0 to 10".into()));
        assert!(int.check(&json!(1.5)).is_err());
        assert!(int.check(&json!(null)).is_err());

        let color = param("c", ParamType::Color { alpha: false }, json!("#000000"));
        assert!(color.check(&json!("#a0B1c2")).is_ok());
        assert!(color.check(&json!("#a0B1c2ff")).is_err());
        assert!(color.check(&json!("red")).is_err());

        let choice = param(
            "e",
            ParamType::Enum {
                options: vec![EnumOption {
                    value: "a".into(),
                    label: "A".into(),
                }],
            },
            json!("a"),
        );
        assert_eq!(choice.check(&json!("b")), Err("must be one of a".into()));

        let text = param(
            "t",
            ParamType::String {
                multiline: false,
                max_len: 3,
            },
            json!(""),
        );
        assert!(text.check(&json!("héé")).is_ok());
        assert!(text.check(&json!("four")).is_err());
    }

    /// A capture target is a string on the wire and in settings, named by its kind, and
    /// checked as text: whether the target exists is the engine's business.
    #[test]
    fn a_capture_target_is_a_bounded_string_of_one_kind() {
        let window = param(
            "target",
            ParamType::CaptureTarget {
                kind: CaptureTargetKind::Window,
                max_len: 4,
            },
            json!(""),
        );
        let wire = serde_json::to_value(&window).expect("serializes");
        assert_eq!(wire["type"], "capture_target");
        assert_eq!(wire["kind"], "window");
        assert_eq!(wire["max_len"], 4);
        assert_eq!(
            serde_json::from_value::<ParamDescriptor>(wire).ok(),
            Some(window.clone())
        );
        assert!(window.check(&json!("")).is_ok());
        assert!(window.check(&json!("w:42")).is_ok());
        assert!(window.check(&json!("w:420")).is_err());
        assert!(window.check(&json!(42)).is_err());
        assert!(window.check(&Value::Null).is_err());
        assert!(!window.is_reference());
        // A target kind from a newer server still parses.
        let newer = serde_json::from_value::<ParamDescriptor>(json!({
            "id": "app", "type": "capture_target", "kind": "application", "max_len": 8,
            "default": "", "label": "App"
        }))
        .expect("parses");
        assert_eq!(
            newer.ty,
            ParamType::CaptureTarget {
                kind: CaptureTargetKind::Unknown,
                max_len: 8
            }
        );
        assert_eq!(
            window.value_schema(),
            json!({"type": "string", "maxLength": 4, "title": "target", "default": ""})
        );
    }

    #[test]
    fn references_accept_null_and_only_their_own_tag() {
        let scene = param("mask", ParamType::Scene, Value::Null);
        assert!(scene.is_reference());
        assert!(scene.check(&Value::Null).is_ok());
        assert!(
            scene
                .check(&json!({"type": "scene", "scene_id": "s"}))
                .is_ok()
        );
        assert!(
            scene
                .check(&json!({"type": "source", "source_id": "s"}))
                .is_err()
        );
        assert!(scene.check(&json!("s")).is_err());

        let bus = param("audio", ParamType::Bus, Value::Null);
        assert!(bus.is_reference());
        assert!(bus.check(&Value::Null).is_ok());
        assert!(bus.check(&json!({"type": "bus", "bus_id": "vod"})).is_ok());
        assert!(
            bus.check(&json!({"type": "source", "source_id": "vod"}))
                .is_err()
        );
        assert!(bus.check(&json!("vod")).is_err());

        let file = param(
            "file",
            ParamType::Asset {
                accept: vec!["png".into()],
            },
            Value::Null,
        );
        let asset = |root: &str, path: &str| json!({"type": "asset", "root": root, "path": path});
        assert!(file.check(&asset("collection", "img/a.PNG")).is_ok());
        assert!(file.check(&asset("absolute", "C:\\img\\a.png")).is_ok());
        assert!(file.check(&asset("collection", "img/a.jpg")).is_err());
        for bad in [
            "../a.png",
            "/a.png",
            "C:/a.png",
            "a\\b.png",
            "a//b.png",
            "",
            "img/a.png:stream",
            "a:b/c.png",
        ] {
            assert!(file.check(&asset("collection", bad)).is_err(), "{bad}");
        }
        assert!(file.check(&asset("absolute", "img/a.png")).is_err());
        assert!(super::check_asset_path(AssetRoot::App, "x/y.png").is_ok());
    }

    /// Issue #1021: a bare string where a reference goes is refused with a reason that
    /// names the reference's shape, with the right article.
    #[test]
    fn a_bare_string_for_a_reference_names_the_shape() {
        let file = param(
            "file",
            ParamType::Asset {
                accept: vec!["png".into()],
            },
            Value::Null,
        );
        let reason = file.check(&json!("/pics/a.png")).expect_err("a bare path");
        assert!(
            reason.starts_with("must be an asset reference or null"),
            "{reason}"
        );
        assert!(
            reason.contains(r#"{"type": "asset", "root": "absolute", "path": "#),
            "{reason}"
        );
        let wrong = file
            .check(&json!({"type": "scene", "scene_id": "s"}))
            .expect_err("another reference");
        assert_eq!(wrong, reason);

        let scene = param("mask", ParamType::Scene, Value::Null);
        assert_eq!(
            scene.check(&json!("s")).expect_err("a bare id"),
            r#"must be a scene reference or null: an object such as `{"type": "scene", "scene_id": "<id>"}`"#
        );
    }

    /// Issue #403: under `collection` and `app`, a relative path whose last component
    /// names a DOS device is refused; a device name earlier in the path is not.
    #[test]
    fn relative_asset_paths_refuse_a_dos_device_name_last() {
        for root in [AssetRoot::Collection, AssetRoot::App] {
            let check = |path: &str| super::check_asset_path(root, path);
            for good in [
                "CONSOLE.png",
                "media/nul1.png",
                "COM10.png",
                "LPT.png",
                "COM\u{b9}0.png",
                "icon.png",
                "a.con",
                "con/a.png",
                "media/AUX/x/a.png",
            ] {
                assert!(check(good).is_ok(), "{root:?} {good}");
            }
            for bad in [
                "CON",
                "CON.png",
                "media/nul",
                "x/Con.png",
                "aux.tar.gz",
                "prn.",
                "NUL ",
                "CON .png",
                "com1.png",
                "img/COM9",
                "com0.png",
                "LPT1.png",
                "lpt9",
                "COM\u{b9}.png",
                "LPT\u{b3}",
                "CONIN$",
                "a/conout$.png",
            ] {
                assert!(check(bad).is_err(), "{root:?} {bad}");
            }
        }
    }

    /// Issues #345 and #384: UNC, device, stream and DOS device paths are refused under
    /// `absolute`.
    #[test]
    fn absolute_asset_paths_refuse_unc_device_and_stream_forms() {
        let check = |path: &str| super::check_asset_path(AssetRoot::Absolute, path);
        for good in [
            "/home/a.png",
            "\\home\\a.png",
            "C:\\a.png",
            "C:/a.png",
            "c:\\img/a.png",
            // Near misses of a DOS device name, and device names before the last component.
            "C:\\x\\CONSOLE.png",
            "C:\\x\\nul1.png",
            "C:\\x\\COM10.png",
            "C:\\x\\LPT.png",
            "C:\\x\\COM\u{b9}0.png",
            "C:\\x\\icon.png",
            "C:\\x\\a.con",
            "C:\\CON\\a.png",
            "/mnt/aux/a.png",
        ] {
            assert!(check(good).is_ok(), "{good}");
        }
        for bad in [
            "\\\\host\\share\\a.png",
            "//host/share/a.png",
            "\\/host/share/a.png",
            "/\\host\\share\\a.png",
            "\\\\.\\pipe\\x.png",
            "\\\\?\\C:\\a.png",
            "\\\\?\\UNC\\host\\share\\a.png",
            "//./pipe/x.png",
            "C:\\\\host\\a.png",
            "C://a.png",
            "C:a.png",
            "C:\\a.png:stream",
            "/home/a:b.png",
            "\\C:\\a.png",
            "\\??\\UNC\\attacker.example\\share\\a.png",
            "\\??\\GLOBALROOT\\Device\\NamedPipe\\x",
            "/img/a?.png",
            "/img/*.png",
            // Issue #384: a DOS device name as the last component.
            "C:\\x\\CON",
            "\\NUL",
            "/x/nul",
            "C:\\x\\Con.png",
            "C:\\x\\aux.tar.gz",
            "C:\\x\\prn.",
            "C:\\x\\NUL ",
            "C:\\x\\CON .png",
            "C:\\x\\com1.png",
            "C:\\x\\COM9",
            "C:\\x\\com0.png",
            "C:\\x\\LPT1.png",
            "C:\\x\\lpt9",
            "C:\\x\\COM\u{b9}.png",
            "C:\\x\\LPT\u{b3}",
            "C:\\x\\CONIN$",
            "C:\\x\\conout$.png",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_schema_lists_every_parameter() {
        let kind = KindDescriptor {
            kind_id: "color".into(),
            category: KindCategory::Source,
            name: "Colour".into(),
            version: 1,
            video: true,
            audio: false,
            max_outset_px: None,
            params: vec![
                param(
                    "color",
                    ParamType::Color { alpha: true },
                    json!("#000000ff"),
                ),
                param("mask", ParamType::Scene, Value::Null),
            ],
        };
        let schema = kind.settings_schema();
        assert_eq!(schema["additionalProperties"], json!(false));
        assert_eq!(schema["properties"]["color"]["default"], json!("#000000ff"));
        assert_eq!(
            schema["properties"]["mask"]["anyOf"][0],
            json!({"type": "null"})
        );
    }

    #[test]
    fn capture_format_values_are_checked_by_part() {
        let part = |part| {
            param(
                "p",
                ParamType::CaptureFormat {
                    part,
                    target: "device".into(),
                },
                Value::Null,
            )
        };
        let resolution = part(CaptureFormatPart::Resolution);
        assert!(resolution.check(&json!("")).is_ok());
        assert!(resolution.check(&json!("1920x1080")).is_ok());
        for bad in [
            json!("1920"),
            json!("0x10"),
            json!("20000x10"),
            json!("1x1x1"),
            json!(5),
        ] {
            assert!(resolution.check(&bad).is_err(), "{bad}");
        }
        let fps = part(CaptureFormatPart::Fps);
        assert!(fps.check(&json!(0)).is_ok());
        assert!(fps.check(&json!(29.97)).is_ok());
        assert!(fps.check(&json!(-1)).is_err());
        assert!(fps.check(&json!(1001)).is_err());
        assert!(fps.check(&json!("30")).is_err());
        let pixel = part(CaptureFormatPart::PixelFormat);
        assert!(pixel.check(&json!("")).is_ok());
        assert!(pixel.check(&json!("mjpeg")).is_ok());
        assert!(pixel.check(&json!("h264")).is_err());
        assert_eq!(parse_resolution(" 640x480 "), Some(Some((640, 480))));
        assert_eq!(parse_resolution(""), Some(None));
        assert_eq!(parse_resolution("640X480"), None);
        // A newer server's part parses as unknown.
        let unknown: ParamType = serde_json::from_value(
            json!({"type": "capture_format", "part": "hdr", "target": "device"}),
        )
        .unwrap();
        assert!(matches!(
            unknown,
            ParamType::CaptureFormat {
                part: CaptureFormatPart::Unknown,
                ..
            }
        ));
    }

    #[test]
    fn object_poses_take_an_offset_and_a_rotation_per_name() {
        let poses = param("object_poses", ParamType::ObjectPoses, json!({}));
        assert!(poses.check(&json!({})).is_ok());
        assert!(
            poses
                .check(&json!({"Door": {"offset": [0, -20.5, 3], "rotation": [0, 90, 0]}}))
                .is_ok()
        );
        assert!(poses.check(&json!({"Door": {}})).is_ok());
        assert!(
            poses
                .check(&json!({"Door": {"rotation": [0, 0, 361]}}))
                .is_err()
        );
        assert!(poses.check(&json!({"Door": {"offset": [0, 0]}})).is_err());
        assert!(
            poses
                .check(&json!({"Door": {"offset": [0, 0, 1e9]}}))
                .is_err()
        );
        assert!(poses.check(&json!({"Door": {"scale": [1, 1, 1]}})).is_err());
        assert!(poses.check(&json!({"": {}})).is_err());
        assert!(poses.check(&json!([])).is_err());
        let many: serde_json::Map<String, Value> = (0..=super::MAX_OBJECT_POSES)
            .map(|i| (format!("o{i}"), json!({})))
            .collect();
        assert!(poses.check(&Value::Object(many)).is_err());
        let schema = poses.value_schema();
        assert_eq!(schema["maxProperties"], json!(super::MAX_OBJECT_POSES));
    }
}
