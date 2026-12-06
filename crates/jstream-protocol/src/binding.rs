//! Bindings of controller triggers (since 0.96): a MIDI note, control change or program
//! change bound to a protocol action, kept in the collection beside the hotkeys.
//!
//! A key chord stays a hotkey (`hotkey.set`, [`HotkeyBinding`](crate::HotkeyBinding)),
//! so a client that registers chords with the OS reads the same `hotkeys` list it always
//! did. Every other trigger is a binding, set with `binding.set`. Unlike a chord, which a
//! client listens for and answers with an `action` call, a MIDI trigger comes from an
//! input the engine reads itself, so the engine runs the action. Every binding runs a
//! protocol action, so a controller can do nothing an agent can't (R-ARCH-001).

use crate::command::Action;
use crate::filter::FilterOwner;
use crate::finite::Finite32;
use crate::id::{BusId, FilterId, ItemId, SceneId, SourceId};
use crate::motion::{
    MAX_DATA_FIELD_LEN, MAX_DATA_KEY_LEN, MAX_MOTION_PARAM_LEN, MotionKind, MotionMeasure,
    check_motion_id,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The longest input name a trigger may name, in bytes.
pub const MAX_INPUT_NAME_LEN: usize = 64;

/// What fires a binding: one MIDI message, from one input or any, on one channel or any.
///
/// - A note fires on note-on (a note-on with velocity 0 is a note-off, and never fires).
/// - A control change fires when its value crosses the middle upward, from 63 or below
///   to 64 or above, so a button that sends 127 then 0 fires once per press.
/// - A program change fires each time it arrives.
///
/// `channel` is 1 to 16, as a MIDI device's panel shows it, or missing for any channel.
/// `input` is the name of the input (a MIDI port, or a JTunnel sender), or missing for
/// any. Two triggers are the same exactly when they are equal, so `channel: 1` and any
/// channel are two triggers: a message that matches both fires both.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trigger {
    /// A note-on.
    MidiNote {
        /// The note number, 0 to 127 (60 is middle C).
        note: u8,
        /// The channel, 1 to 16, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<u8>,
        /// The input, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
    },
    /// A control change crossing the middle upward.
    MidiCc {
        /// The controller number, 0 to 127.
        controller: u8,
        /// The channel, 1 to 16, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<u8>,
        /// The input, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
    },
    /// A program change.
    MidiProgram {
        /// The program number, 0 to 127, as sent (a device that shows programs from 1
        /// sends its program 1 as 0).
        program: u8,
        /// The channel, 1 to 16, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<u8>,
        /// The input, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
    },
    /// One field of a JTunnel sender's live data meeting a condition (since 0.189): a Bitwig scene
    /// selected or launched, a Mod crossing a level. It reads what a `data` motion modifier reads,
    /// only from a sender whose state is used.
    Data {
        /// The sender, or missing for any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        /// The message's key: `grid`, `params`, `track/3`. A `*` segment matches any
        /// one segment, so `track/*` listens to every track, and the condition holds
        /// while it holds for any of them.
        key: String,
        /// A dotted path into the message (`selectedScene`, `values.19`), or empty for
        /// the whole message.
        #[serde(default)]
        field: String,
        /// When it fires.
        on: DataOn,
    },
    /// A level of the sound crossing a level in dBFS (since 0.236): the program mix, a
    /// bus or one source, measured as an `audio` motion modifier measures it, after a
    /// 10 ms attack and a 250 ms release. Each fires when its level is crossed and
    /// releases when it is crossed back; what it hears when the engine starts following
    /// it is where it starts from and fires nothing.
    Audio {
        /// The bus it hears, after its fader. Omitted for the program mix.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<BusId>,
        /// A source to hear instead of the bus, after its own filters, fader and mute.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio_source: Option<SourceId>,
        /// What it measures. Default `level`. An `onset` reads 0 dBFS on a jump of the
        /// level and silence otherwise, so `rises` fires on each beat.
        #[serde(default)]
        measure: MotionMeasure,
        /// A `band` measure's lowest frequency, in hertz, `20..=20000`. Only with `band`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        low_hz: Option<u16>,
        /// A `band` measure's highest frequency, in hertz, above `low_hz` and at most
        /// 20000. Only with `band`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        high_hz: Option<u16>,
        /// When it fires: `rises` or `falls`, with `level` in dBFS, `-90..=0`.
        on: DataOn,
    },
    /// A pilot meeting an item of the scene it walks or flies (since 0.235): looking at it
    /// within reach and pressing use, or its body coming into or out of the item's box.
    /// An item no piloted scene draws never fires it. What it runs, it runs as a MIDI
    /// binding does, credited to the engine.
    Pilot {
        /// The item.
        item_id: ItemId,
        /// When it fires.
        on: PilotOn,
    },
}

/// When a [`Trigger::Pilot`] fires.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PilotOn {
    /// The pilot presses use (`PilotControls.use`) while the middle of its view meets
    /// the item's box within reach, about 2.5 m: a door, a switch, a parked vehicle.
    Use,
    /// The pilot's body comes into the item's box, or within its radius of it: a pad
    /// on the floor, a doorway, a zone.
    Enter,
    /// The pilot's body leaves the item's box, as `enter` came into it.
    Exit,
}

/// The quietest level an [`Trigger::Audio`] crosses, in dBFS: what it reads at silence.
pub const AUDIO_TRIGGER_FLOOR_DB: f32 = -90.0;

/// When a [`Trigger::Data`] fires. Each fires when its condition starts to
/// hold and releases when it stops, except `changes`, which only fires. What a field
/// holds when the engine starts listening, or when a key first arrives, is where it
/// starts from and fires nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DataOn {
    /// The field equals `value`: the same text, or a number or `true`/`false` that
    /// `value` spells.
    Equals {
        /// What it equals, at most [`MAX_DATA_VALUE_LEN`] bytes.
        value: String,
    },
    /// The field takes any other value.
    Changes,
    /// The field is a number at `level` or above.
    Rises {
        /// The level it crosses upward.
        level: Finite32,
    },
    /// The field is a number below `level`.
    Falls {
        /// The level it crosses downward.
        level: Finite32,
    },
}

// A level is finite, so its bits order and hash it as a whole trigger needs.
impl Eq for DataOn {}

impl std::hash::Hash for DataOn {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            DataOn::Equals { value } => value.hash(state),
            DataOn::Changes => {}
            DataOn::Rises { level } | DataOn::Falls { level } => level.get().to_bits().hash(state),
        }
    }
}

impl PartialOrd for DataOn {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DataOn {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let rank = |on: &DataOn| match on {
            DataOn::Equals { .. } => 0,
            DataOn::Changes => 1,
            DataOn::Rises { .. } => 2,
            DataOn::Falls { .. } => 3,
        };
        match (self, other) {
            (DataOn::Equals { value: a }, DataOn::Equals { value: b }) => a.cmp(b),
            (DataOn::Rises { level: a }, DataOn::Rises { level: b })
            | (DataOn::Falls { level: a }, DataOn::Falls { level: b }) => {
                a.get().total_cmp(&b.get())
            }
            _ => rank(self).cmp(&rank(other)),
        }
    }
}

/// The longest `value` a [`DataOn::Equals`] holds, in bytes.
pub const MAX_DATA_VALUE_LEN: usize = 255;

impl Trigger {
    /// Why this is not a valid trigger, as the field and the reason, or `None` if it is.
    /// The engine rejects a trigger with this reason, so every implementation gives the
    /// same one.
    pub fn problem(&self) -> Option<(&'static str, String)> {
        let (field, number, channel, input) = match self {
            Trigger::Data {
                input,
                key,
                field,
                on,
            } => return data_problem(input.as_deref(), key, field, on),
            Trigger::Audio {
                measure,
                low_hz,
                high_hz,
                on,
                ..
            } => return audio_problem(*measure, *low_hz, *high_hz, on),
            Trigger::Pilot { .. } => return None,
            Trigger::MidiNote {
                note,
                channel,
                input,
            } => ("note", *note, *channel, input),
            Trigger::MidiCc {
                controller,
                channel,
                input,
            } => ("controller", *controller, *channel, input),
            Trigger::MidiProgram {
                program,
                channel,
                input,
            } => ("program", *program, *channel, input),
        };
        if number > 127 {
            return Some((field, "must be 0 to 127".into()));
        }
        if let Some(c) = channel
            && !(1..=16).contains(&c)
        {
            return Some((
                "channel",
                "must be 1 to 16, or missing for any channel".into(),
            ));
        }
        if let Some(name) = input {
            if name.is_empty() {
                return Some((
                    "input",
                    "must not be empty: leave it out for any input".into(),
                ));
            }
            if name.len() > MAX_INPUT_NAME_LEN {
                return Some((
                    "input",
                    format!("must be at most {MAX_INPUT_NAME_LEN} bytes"),
                ));
            }
            if name.chars().any(char::is_control) {
                return Some(("input", "must not hold control characters".into()));
            }
        }
        None
    }

    /// The input the trigger is limited to, if any.
    pub fn input(&self) -> Option<&str> {
        match self {
            Trigger::MidiNote { input, .. }
            | Trigger::MidiCc { input, .. }
            | Trigger::MidiProgram { input, .. }
            | Trigger::Data { input, .. } => input.as_deref(),
            Trigger::Audio { .. } => None,
            Trigger::Pilot { .. } => None,
        }
    }

    /// Whether a MIDI message fires it, rather than live data or the sound.
    pub fn is_midi(&self) -> bool {
        !matches!(
            self,
            Trigger::Data { .. } | Trigger::Audio { .. } | Trigger::Pilot { .. }
        )
    }

    /// The channel the trigger is limited to, 1 to 16, if any.
    pub fn channel(&self) -> Option<u8> {
        match self {
            Trigger::MidiNote { channel, .. }
            | Trigger::MidiCc { channel, .. }
            | Trigger::MidiProgram { channel, .. } => *channel,
            Trigger::Data { .. } | Trigger::Audio { .. } | Trigger::Pilot { .. } => None,
        }
    }
}

/// Why a data trigger isn't valid, as [`Trigger::problem`] gives it.
fn data_problem(
    input: Option<&str>,
    key: &str,
    field: &str,
    on: &DataOn,
) -> Option<(&'static str, String)> {
    if let Some(problem) = input.and_then(input_problem) {
        return Some(problem);
    }
    let printable = |s: &str| !s.chars().any(char::is_control);
    if key.is_empty() || key.len() > MAX_DATA_KEY_LEN || !printable(key) {
        return Some((
            "key",
            format!("must be 1 to {MAX_DATA_KEY_LEN} bytes with no control characters"),
        ));
    }
    if key.split('/').any(|seg| seg.contains('*') && seg != "*") {
        return Some(("key", "a `*` must be a whole segment: `track/*`".into()));
    }
    if field.len() > MAX_DATA_FIELD_LEN || !printable(field) {
        return Some((
            "field",
            format!("must be at most {MAX_DATA_FIELD_LEN} bytes with no control characters"),
        ));
    }
    if let DataOn::Equals { value } = on
        && (value.len() > MAX_DATA_VALUE_LEN || !printable(value))
    {
        return Some((
            "on.value",
            format!("must be at most {MAX_DATA_VALUE_LEN} bytes with no control characters"),
        ));
    }
    None
}

/// Why an audio trigger isn't valid, as [`Trigger::problem`] gives it.
fn audio_problem(
    measure: MotionMeasure,
    low_hz: Option<u16>,
    high_hz: Option<u16>,
    on: &DataOn,
) -> Option<(&'static str, String)> {
    if measure == MotionMeasure::Unknown {
        return Some((
            "measure",
            "must be `level`, `peak`, `onset` or `band`".into(),
        ));
    }
    if measure == MotionMeasure::Band {
        let (Some(low), Some(high)) = (low_hz, high_hz) else {
            return Some(("low_hz", "a `band` needs `low_hz` and `high_hz`".into()));
        };
        if !(20..=20_000).contains(&low) {
            return Some(("low_hz", "must be 20 to 20000".into()));
        }
        if high <= low || high > 20_000 {
            return Some(("high_hz", "must be above `low_hz` and at most 20000".into()));
        }
    } else if low_hz.is_some() || high_hz.is_some() {
        return Some((
            "low_hz",
            "only a `band` measure takes `low_hz` and `high_hz`".into(),
        ));
    }
    match on {
        DataOn::Rises { level } | DataOn::Falls { level }
            if (AUDIO_TRIGGER_FLOOR_DB..=0.0).contains(&level.get()) =>
        {
            None
        }
        DataOn::Rises { .. } | DataOn::Falls { .. } => {
            Some(("on.level", "must be -90 to 0 dBFS".into()))
        }
        _ => Some(("on", "must be `rises` or `falls`".into())),
    }
}

/// Why an input name isn't valid, as a trigger names one.
fn input_problem(name: &str) -> Option<(&'static str, String)> {
    if name.is_empty() {
        return Some((
            "input",
            "must not be empty: leave it out for any input".into(),
        ));
    }
    if name.len() > MAX_INPUT_NAME_LEN {
        return Some((
            "input",
            format!("must be at most {MAX_INPUT_NAME_LEN} bytes"),
        ));
    }
    if name.chars().any(char::is_control) {
        return Some(("input", "must not hold control characters".into()));
    }
    None
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Trigger::Audio {
            audio,
            audio_source,
            measure,
            low_hz,
            high_hz,
            on,
        } = self
        {
            match (audio_source, audio) {
                (Some(source), _) => write!(f, "audio of source {source}")?,
                (None, Some(bus)) => write!(f, "audio of bus {bus}")?,
                (None, None) => f.write_str("audio of the program mix")?,
            }
            match (measure, low_hz, high_hz) {
                (MotionMeasure::Band, Some(low), Some(high)) => {
                    write!(f, " band {low} to {high} Hz")?
                }
                (MotionMeasure::Peak, ..) => f.write_str(" peak")?,
                (MotionMeasure::Onset, ..) => f.write_str(" onset")?,
                _ => {}
            }
            return match on {
                DataOn::Rises { level } => write!(f, " rising to {} dBFS", level.get()),
                DataOn::Falls { level } => write!(f, " falling below {} dBFS", level.get()),
                _ => Ok(()),
            };
        }
        if let Trigger::Pilot { item_id, on } = self {
            return match on {
                PilotOn::Use => write!(f, "using {item_id}"),
                PilotOn::Enter => write!(f, "walking into {item_id}"),
                PilotOn::Exit => write!(f, "walking out of {item_id}"),
            };
        }
        if let Trigger::Data {
            input,
            key,
            field,
            on,
        } = self
        {
            let path = if field.is_empty() {
                key.clone()
            } else {
                format!("{key} {field}")
            };
            match on {
                DataOn::Equals { value } => write!(f, "data {path} equal to {value}")?,
                DataOn::Changes => write!(f, "data {path} changing")?,
                DataOn::Rises { level } => write!(f, "data {path} rising to {}", level.get())?,
                DataOn::Falls { level } => write!(f, "data {path} falling below {}", level.get())?,
            }
            return match input {
                Some(input) => write!(f, " from {input}"),
                None => Ok(()),
            };
        }
        let (what, n) = match self {
            Trigger::MidiNote { note, .. } => ("note", note),
            Trigger::MidiCc { controller, .. } => ("CC", controller),
            Trigger::MidiProgram { program, .. } => ("program", program),
            Trigger::Data { .. } | Trigger::Audio { .. } | Trigger::Pilot { .. } => return Ok(()),
        };
        write!(f, "MIDI {what} {n}")?;
        match self.channel() {
            Some(c) => write!(f, " on channel {c}")?,
            None => f.write_str(" on any channel")?,
        }
        if let Some(input) = self.input() {
            write!(f, " from {input}")?;
        }
        Ok(())
    }
}

/// One binding, as `state.get`, `delete.plan` and a batch result report it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Binding {
    /// What fires it.
    pub trigger: Trigger,
    /// The action request it runs, as `binding.set` bound it. Read as plain JSON, so a
    /// client older than an action type still reads the collection: it keeps the
    /// binding and can't run it. [`Binding::action`] parses it.
    #[schemars(with = "Action")]
    pub action: serde_json::Value,
}

impl Binding {
    /// A binding of `trigger` to `action`.
    pub fn new(trigger: Trigger, action: &Action) -> Self {
        Binding {
            trigger,
            // An action is plain data: IDs, strings and a secret string, which always
            // serialize. A stream key is never bound, so none is copied here.
            action: serde_json::to_value(action).expect("invariant: an Action serializes to JSON"),
        }
    }

    /// The bound action, or `None` when it is one this version doesn't know.
    pub fn action(&self) -> Option<Action> {
        serde_json::from_value(self.action.clone()).ok()
    }
}

/// One MIDI input's latest control change, in `midi.last_controls` (since 0.168).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MidiControlInfo {
    /// The input, a MIDI port or a JTunnel sender by name, as a binding names it.
    pub input: String,
    /// Its channel, 1 to 16.
    pub channel: u8,
    /// Its controller number, 0 to 127.
    pub controller: u8,
    /// The controller's value now, 0 to 127.
    pub value: u8,
    /// How many control changes the input has sent since the engine started: a client
    /// learning a controller waits for it to change.
    pub count: u64,
}

/// One MIDI input's latest note-on, in `midi.last_notes` (since 0.189).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MidiNoteInfo {
    /// The input, a MIDI port or a JTunnel sender by name, as a binding names it.
    pub input: String,
    /// Its channel, 1 to 16.
    pub channel: u8,
    /// The note number, 0 to 127.
    pub note: u8,
    /// Its velocity, 1 to 127.
    pub velocity: u8,
    /// How many note events (on and off) the input has sent since the engine started:
    /// a client learning a note waits for it to grow.
    pub count: u64,
}

/// How many value bindings a collection holds. One more is `invalid_argument`.
pub const MAX_VALUE_BINDINGS: usize = 256;

/// The number a value binding drives (since 0.168): one setting anywhere in
/// the collection that isn't an item's or a camera's, which their own motion modifiers
/// drive, or since 0.187 a switch: a mute, or whether a placement shows its item,
/// and since 0.199 whether a filter runs. Serialized with an internal `type`
/// tag.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ValueTarget {
    /// A `live` number or `bool` setting of a source, which every place that draws it
    /// shows, or since 0.231 an `enum` one, which takes the index of an option from 0.
    SourceSetting {
        /// The source.
        source_id: SourceId,
        /// The setting, by its ID in the kind's descriptor.
        param: String,
    },
    /// A `live` number, `bool` or (since 0.231) `enum` setting of a filter, on any chain:
    /// a source's, a scene's, an item's effects, a keyframe's, the master stage's or an
    /// output's, video or audio.
    FilterSetting {
        /// What owns the filter.
        owner: FilterOwner,
        /// The filter.
        filter_id: FilterId,
        /// The setting, by its ID in the kind's descriptor.
        param: String,
    },
    /// An audio source's fader, in dB.
    SourceGain {
        /// The source.
        source_id: SourceId,
    },
    /// A bus's fader, in dB, the master's included.
    BusGain {
        /// The bus.
        bus_id: BusId,
    },
    /// The gain of a source's send into a bus, in dB.
    SendGain {
        /// The source sending.
        source_id: SourceId,
        /// The bus it sends into.
        bus_id: BusId,
    },
    /// An audio source's mute, a switch: muted at one half or more (since 0.187). A `scene` source
    /// has none.
    SourceMute {
        /// The source.
        source_id: SourceId,
    },
    /// A bus's mute, the master's included, a switch: muted at one half or more
    /// (since 0.187).
    BusMute {
        /// The bus.
        bus_id: BusId,
    },
    /// Whether a placement shows its item, a switch: shown at one half or more
    /// (since 0.187), as `item.set_visible` would set it, so it cuts, with no
    /// appear or disappear effect.
    ItemVisible {
        /// The item.
        item_id: ItemId,
        /// The scene whose placement of the item it drives, as `item.set_visible`'s
        /// `scene_id`: omitted for the item's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scene_id: Option<SceneId>,
    },
    /// Whether a filter runs, a switch like a mute: on at one half or more (since
    /// 0.199), as `filter.set_enabled` would set it, on any chain `filter_setting`
    /// reaches. A filter switched off this way is bypassed and keeps its settings.
    FilterEnabled {
        /// What owns the filter.
        owner: FilterOwner,
        /// The filter.
        filter_id: FilterId,
    },
    /// One axis of a PTZ camera's position (since 0.182), in the head's own
    /// counts: the engine aims the head there as the value moves. The
    /// camera is named as `ptz.*` actions and shots name it, so a collection carries
    /// the mapping to a machine that lists a camera by that name; on a machine that
    /// doesn't, it drives nothing.
    PtzAxis {
        /// The camera's name on the machine's PTZ camera list.
        camera: String,
        /// Which axis.
        axis: PtzAxis,
    },
}

/// An axis of a PTZ head's position that a value binding drives (since 0.182).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PtzAxis {
    /// The pan position, -524287 to 524287.
    Pan,
    /// The tilt position, -32767 to 32767.
    Tilt,
    /// The zoom position, 0 (the widest) to 65535.
    Zoom,
    /// The focus position, 0 to 65535. Driving it puts the head's focus in manual.
    Focus,
}

impl PtzAxis {
    /// Every axis, in this order.
    pub const ALL: [PtzAxis; 4] = [PtzAxis::Pan, PtzAxis::Tilt, PtzAxis::Zoom, PtzAxis::Focus];

    /// The lowest and highest counts the protocol carries for it. A head's own range is
    /// usually narrower: a mapping's `from` and `to` pick the part it uses.
    pub fn range(self) -> (i32, i32) {
        match self {
            PtzAxis::Pan => (-crate::ptz::MAX_PTZ_PAN, crate::ptz::MAX_PTZ_PAN),
            PtzAxis::Tilt => (-crate::ptz::MAX_PTZ_TILT, crate::ptz::MAX_PTZ_TILT),
            PtzAxis::Zoom | PtzAxis::Focus => (0, i32::from(u16::MAX)),
        }
    }

    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            PtzAxis::Pan => "pan",
            PtzAxis::Tilt => "tilt",
            PtzAxis::Zoom => "zoom",
            PtzAxis::Focus => "focus",
        }
    }
}

impl ValueTarget {
    /// The parameter it names, for a setting.
    pub fn param(&self) -> Option<&str> {
        match self {
            ValueTarget::SourceSetting { param, .. } | ValueTarget::FilterSetting { param, .. } => {
                Some(param)
            }
            ValueTarget::SourceGain { .. }
            | ValueTarget::BusGain { .. }
            | ValueTarget::SendGain { .. }
            | ValueTarget::SourceMute { .. }
            | ValueTarget::BusMute { .. }
            | ValueTarget::ItemVisible { .. }
            | ValueTarget::FilterEnabled { .. }
            | ValueTarget::PtzAxis { .. } => None,
        }
    }
}

impl fmt::Display for ValueTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValueTarget::SourceSetting { source_id, param } => {
                write!(f, "setting {param} of source {source_id}")
            }
            ValueTarget::FilterSetting {
                filter_id, param, ..
            } => write!(f, "setting {param} of filter {filter_id}"),
            ValueTarget::SourceGain { source_id } => write!(f, "the fader of source {source_id}"),
            ValueTarget::BusGain { bus_id } => write!(f, "the fader of bus {bus_id}"),
            ValueTarget::SendGain { source_id, bus_id } => {
                write!(f, "the send of source {source_id} into bus {bus_id}")
            }
            ValueTarget::SourceMute { source_id } => write!(f, "the mute of source {source_id}"),
            ValueTarget::BusMute { bus_id } => write!(f, "the mute of bus {bus_id}"),
            ValueTarget::ItemVisible {
                item_id,
                scene_id: None,
            } => write!(f, "whether item {item_id} shows"),
            ValueTarget::ItemVisible {
                item_id,
                scene_id: Some(scene_id),
            } => write!(f, "whether item {item_id} shows in scene {scene_id}"),
            ValueTarget::FilterEnabled { filter_id, .. } => {
                write!(f, "whether filter {filter_id} runs")
            }
            ValueTarget::PtzAxis { camera, axis } => {
                write!(f, "the {} of PTZ camera {camera}", axis.name())
            }
        }
    }
}

/// A value binding (since 0.168): a MIDI controller or a
/// field of a sender's live data, read as a `midi` or `data` motion modifier reads it
/// (smoothed, bent and mapped onto `from..to`), driving one number anywhere in the
/// collection. Its value replaces the stored one as it is drawn and heard, kept within
/// the setting's range (rounded for a whole number, on at one half or more for a
/// `bool`), from the moment the control first moves after the engine starts or the
/// binding is set, so a collection opens as it was saved. Nothing is stored and no
/// undo history fills.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ValueBinding {
    /// Its ID, unique among the collection's value bindings: 1 to 64 bytes of ASCII
    /// letters, digits, `_` and `-`.
    pub binding_id: String,
    /// What it reads: a `midi`, `data`, (since 0.169) `channel` or (since 0.186) `audio` modifier's
    /// kind and parameters.
    #[serde(flatten)]
    pub input: MotionKind,
    /// What it drives.
    pub target: ValueTarget,
    /// A channel whose value, 0 to 1, sets how much it drives (since 0.169): its mapped value is
    /// pulled toward `from` as `from + (value - from) * amount`. A channel the collection doesn't
    /// hold drives it fully. Omitted for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    /// Whether it replaces its target's value or adds to it (since 0.186).
    /// Default `replace`, omitted. Each target takes its stored value, or the last moved
    /// `replace` binding's by ID, plus every moved `add` binding's, kept in its range.
    #[serde(
        default = "crate::MappingMode::replace",
        skip_serializing_if = "crate::MappingMode::is_replace"
    )]
    pub mode: crate::MappingMode,
    /// Whether it drives (since 0.186): false bypasses it, its target showing
    /// what the others give. Default `true`, omitted.
    #[serde(default = "enabled", skip_serializing_if = "is_true")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

impl ValueBinding {
    /// Why this is not a valid value binding, as the field and the reason, or `None` if
    /// it is. Whether its target exists and takes a number is the collection's to check.
    pub fn problem(&self) -> Option<(String, String)> {
        if let Err(reason) = check_motion_id(&self.binding_id) {
            return Some(("binding_id".into(), reason.into()));
        }
        if !matches!(
            self.input,
            MotionKind::Midi { .. }
                | MotionKind::Data { .. }
                | MotionKind::Channel { .. }
                | MotionKind::Audio { .. }
        ) {
            return Some((
                "kind".into(),
                "a value binding reads a `midi` control, a `data` field, a `channel` or an `audio` level".into(),
            ));
        }
        if self.mode == crate::MappingMode::Unknown {
            return Some((
                "mode".into(),
                "is not one this version of the protocol knows".into(),
            ));
        }
        if let Some(reason) = crate::motion::amount_problem(self.amount.as_deref()) {
            return Some(("amount".into(), reason.into()));
        }
        if let Some((field, reason)) = self.input.problem() {
            return Some((field.into(), reason.into()));
        }
        if let ValueTarget::PtzAxis { camera, .. } = &self.target
            && let Some(reason) = crate::ptz::camera_name_problem(camera)
        {
            return Some(("target.camera".into(), reason));
        }
        if let Some(param) = self.target.param()
            && (param.is_empty()
                || param.len() > MAX_MOTION_PARAM_LEN
                || !param
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Some((
                "target.param".into(),
                "must be 1 to 64 bytes of ASCII letters, digits and `_`".into(),
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Binding, MAX_INPUT_NAME_LEN, Trigger};
    use crate::command::Action;
    use crate::id::SceneId;
    use serde_json::json;

    fn note(note: u8, channel: Option<u8>, input: Option<&str>) -> Trigger {
        Trigger::MidiNote {
            note,
            channel,
            input: input.map(str::to_owned),
        }
    }

    #[test]
    fn triggers_have_one_spelling_on_the_wire() {
        assert_eq!(
            serde_json::to_value(note(60, None, None)).expect("serializes"),
            json!({"kind": "midi_note", "note": 60})
        );
        let cc = Trigger::MidiCc {
            controller: 64,
            channel: Some(10),
            input: Some("Launch Control".into()),
        };
        let wire = json!({"kind": "midi_cc", "controller": 64, "channel": 10,
                          "input": "Launch Control"});
        assert_eq!(serde_json::to_value(&cc).expect("serializes"), wire);
        assert_eq!(serde_json::from_value::<Trigger>(wire).ok(), Some(cc));
        assert_eq!(
            note(36, Some(10), Some("Pads")).to_string(),
            "MIDI note 36 on channel 10 from Pads"
        );
    }

    #[test]
    fn invalid_triggers_say_why() {
        assert_eq!(note(127, Some(16), Some("x")).problem(), None);
        let long = "x".repeat(MAX_INPUT_NAME_LEN + 1);
        let cases = [
            (note(128, None, None), "note", "must be 0 to 127"),
            (
                Trigger::MidiProgram {
                    program: 200,
                    channel: None,
                    input: None,
                },
                "program",
                "must be 0 to 127",
            ),
            (
                note(1, Some(0), None),
                "channel",
                "must be 1 to 16, or missing for any channel",
            ),
            (
                note(1, Some(17), None),
                "channel",
                "must be 1 to 16, or missing for any channel",
            ),
            (
                note(1, None, Some("")),
                "input",
                "must not be empty: leave it out for any input",
            ),
            (
                note(1, None, Some(&long)),
                "input",
                "must be at most 64 bytes",
            ),
            (
                note(1, None, Some("Pads\n")),
                "input",
                "must not hold control characters",
            ),
        ];
        for (trigger, field, reason) in cases {
            assert_eq!(
                trigger.problem(),
                Some((field, reason.to_owned())),
                "{trigger:?}"
            );
        }
    }

    #[test]
    fn an_audio_trigger_crosses_a_level_in_dbfs() {
        use crate::{DataOn, Finite32, MotionMeasure};
        let level = |db: f32| Finite32::new(db).expect("finite");
        let audio = |measure, low_hz, high_hz, on| Trigger::Audio {
            audio: None,
            audio_source: None,
            measure,
            low_hz,
            high_hz,
            on,
        };
        let loud = audio(
            MotionMeasure::Level,
            None,
            None,
            DataOn::Rises {
                level: level(-12.0),
            },
        );
        assert_eq!(
            serde_json::to_value(&loud).expect("serializes"),
            json!({"kind": "audio", "measure": "level", "on": {"type": "rises", "level": -12.0}})
        );
        assert_eq!(
            serde_json::from_value::<Trigger>(
                json!({"kind": "audio", "on": {"type": "rises", "level": -12.0}})
            )
            .ok(),
            Some(loud.clone()),
            "the program mix's level by default"
        );
        assert_eq!(loud.problem(), None);
        assert_eq!(
            loud.to_string(),
            "audio of the program mix rising to -12 dBFS"
        );
        assert!(!loud.is_midi());
        let kick = audio(
            MotionMeasure::Band,
            Some(40),
            Some(120),
            DataOn::Falls {
                level: level(-30.0),
            },
        );
        assert_eq!(kick.problem(), None);
        assert_eq!(
            kick.to_string(),
            "audio of the program mix band 40 to 120 Hz falling below -30 dBFS"
        );
        let cases = [
            (
                audio(MotionMeasure::Level, None, None, DataOn::Changes),
                "on",
                "must be `rises` or `falls`",
            ),
            (
                audio(
                    MotionMeasure::Level,
                    None,
                    None,
                    DataOn::Rises { level: level(3.0) },
                ),
                "on.level",
                "must be -90 to 0 dBFS",
            ),
            (
                audio(
                    MotionMeasure::Band,
                    Some(200),
                    Some(100),
                    DataOn::Rises { level: level(-6.0) },
                ),
                "high_hz",
                "must be above `low_hz` and at most 20000",
            ),
            (
                audio(
                    MotionMeasure::Peak,
                    Some(200),
                    None,
                    DataOn::Rises { level: level(-6.0) },
                ),
                "low_hz",
                "only a `band` measure takes `low_hz` and `high_hz`",
            ),
        ];
        for (trigger, field, reason) in cases {
            assert_eq!(
                trigger.problem(),
                Some((field, reason.to_owned())),
                "{trigger:?}"
            );
        }
    }

    #[test]
    fn a_binding_reads_back_its_action_and_tolerates_unknown_ones() {
        let switch = Action::SceneSwitch {
            scene_id: SceneId::new("intro"),
            preset_id: None,
            via: Vec::new(),
        };
        let binding = Binding::new(note(60, None, None), &switch);
        assert_eq!(
            serde_json::to_value(&binding).expect("serializes"),
            json!({"trigger": {"kind": "midi_note", "note": 60},
                   "action": {"type": "scene.switch", "scene_id": "intro"}})
        );
        assert_eq!(binding.action(), Some(switch));
        let later: Binding = serde_json::from_value(json!({
            "trigger": {"kind": "midi_note", "note": 1},
            "action": {"type": "studio.later"}
        }))
        .expect("an unknown action still parses");
        assert_eq!(later.action(), None);
    }

    /// A PTZ axis target names a camera and an axis, on the wire as
    /// `ptz_axis`, and its camera name is checked as `ptz.*` checks one.
    #[test]
    fn a_value_binding_can_aim_a_ptz_axis() {
        use super::{PtzAxis, ValueBinding, ValueTarget};
        let target = ValueTarget::PtzAxis {
            camera: "wide".into(),
            axis: PtzAxis::Zoom,
        };
        assert_eq!(
            serde_json::to_value(&target).expect("serializes"),
            json!({"type": "ptz_axis", "camera": "wide", "axis": "zoom"})
        );
        assert_eq!(target.to_string(), "the zoom of PTZ camera wide");
        assert_eq!(target.param(), None);
        let binding: ValueBinding = serde_json::from_value(json!({
            "binding_id": "zoom_knob", "kind": "midi", "controller": 1,
            "from": 0, "to": 16384,
            "target": {"type": "ptz_axis", "camera": "wide", "axis": "zoom"}
        }))
        .expect("parses");
        assert_eq!(binding.problem(), None);
        let unnamed = ValueBinding {
            target: ValueTarget::PtzAxis {
                camera: String::new(),
                axis: PtzAxis::Pan,
            },
            ..binding
        };
        assert_eq!(
            unnamed.problem().map(|p| p.0),
            Some("target.camera".to_owned())
        );
        assert_eq!(PtzAxis::Pan.range(), (-0x7_FFFF, 0x7_FFFF));
        assert_eq!(PtzAxis::Focus.range(), (0, 65535));
    }

    /// Whether a filter runs is a switch target, on the wire as
    /// `filter_enabled` with the filter's owner, and names no setting.
    #[test]
    fn a_value_binding_can_switch_a_filter() {
        use super::ValueTarget;
        use crate::filter::FilterOwner;
        use crate::id::{FilterId, SourceId};
        let target = ValueTarget::FilterEnabled {
            owner: FilterOwner::Source {
                source_id: SourceId::new("cam"),
            },
            filter_id: FilterId::new("blur"),
        };
        let wire = serde_json::to_value(&target).expect("serializes");
        assert_eq!(wire["type"], "filter_enabled");
        assert_eq!(wire["filter_id"], "blur");
        assert_eq!(
            serde_json::from_value::<ValueTarget>(wire).expect("parses"),
            target
        );
        assert_eq!(target.to_string(), "whether filter blur runs");
        assert_eq!(target.param(), None);
    }
}
