//! A `browser` source's page API:
//! what its settings grant ([`Grant`]) and what its page is sent ([`Feed`]). The engine
//! hands the source a [`PageView`] when what the page may see changes, and the time on
//! each look; the feed turns them into updates holding only what changed and what the
//! grant covers.
//!
//! The grants: `page_api` gives the page `window.jstream` with the engine's clock and
//! whether the source is shown on program and preview; `page_api_scenes` adds the two
//! scenes; `page_api_shared_values` adds the shared values `page_api_values` names
//! (names or prefixes ending in `.*`, at most 1 KiB); `page_api_audio` adds
//! `jstream.levels()` for the bus `page_api_bus` names (post-fader peak and RMS per
//! channel, and 64 log-spaced bands from 20 Hz to 20 kHz, each 0 to 1 on the dB scale
//! from -90 to 0 dBFS, or `null` while no mixer runs or the bus is gone);
//! `page_api_tempo` adds the `tempo.*` values, which no values entry covers without it;
//! `page_api_midi` adds `jstream.midi()` for `page_api_midi_input` (tempo, held notes,
//! non-zero controllers, bend and pressure, and the last two seconds' note-ons, at most
//! 128 notes, 256 controllers and 32 recent notes, never raw bytes or SysEx);
//! `page_api_data` adds `jstream.data()` and a `data` event per changed key for
//! `page_api_data_input`.
//!
//! The feed sends a clock anchor first, then every 250 ms, and at once when the clock
//! goes back or jumps more than a second; the anchor's lead is one frame of `fps` plus
//! the mean age of the page's latest frame. Updates go at most once per frame of `fps`:
//! what changes sooner is merged, held and sent once the frame has passed. While a
//! granted bus has a reading, a granted MIDI input moves, or live data is granted, the
//! next page frame is always due; at rest the source looks again every quarter second.
//! With nothing waiting, the next look is a page frame after the last look, never one
//! timed from an update long past. Live data is read only when the store's `changes()`
//! moved, and a key is sent as the message's shared text only when its message changed,
//! so many pages on one busy sender encode each message once (`benches/page_data.rs`
//! measures it).

use std::collections::BTreeMap;
use std::sync::Arc;

use jstream_browser::{PageApi, PageData};
use jstream_media::MediaTime;
use jstream_protocol::{BusId, Reference, Settings, check_value_name};
use serde_json::{Value, json};

use crate::SourceError;
use crate::data::{DataText, LiveData};
use crate::midi::{CHANNELS, KEYS, MidiState, NoteEvent};
use crate::scope::{AudioMeter, AudioScope, METER_BANDS};

/// The most held notes a page's MIDI reading lists.
const MAX_MIDI_NOTES: usize = 128;
/// The most controllers a page's MIDI reading lists.
const MAX_MIDI_CONTROLLERS: usize = 256;
/// The most recent note-ons a page's MIDI reading lists, and how far back it looks.
const MAX_MIDI_RECENT: usize = 32;
const MIDI_RECENT_MS: u64 = 2000;
/// How often a page granted MIDI is looked at while its input rests, in seconds.
const MIDI_IDLE: f64 = 0.25;

/// The longest `page_api_data_input`, in bytes: a JTunnel tunnel's name.
pub(crate) const MAX_DATA_INPUT: usize = 63;

/// The prefix of the engine's tempo values, which only `page_api_tempo`
/// grants.
const TEMPO: &str = "tempo";

/// The longest `page_api_values` setting, in bytes.
pub(crate) const MAX_VALUES_GRANT_BYTES: usize = 1024;

/// How often a page is sent a clock anchor while the engine looks at it, in seconds.
const ANCHOR_EVERY: f64 = 0.25;

/// A clock that moves back, or on by more than this since the last anchor, has jumped:
/// the page is sent an anchor at once.
const JUMP: f64 = 1.0;

/// How much of each new frame age the lead's mean takes.
const AGE_WEIGHT: f64 = 0.1;

/// What the engine shows a granted page now.
#[derive(Clone, Copy, Debug)]
pub struct PageView<'a> {
    /// The media clock now, which the animation clock reads.
    pub now: MediaTime,
    /// Whether any item showing the source is visible on program, nested scenes
    /// included.
    pub program: bool,
    /// The same on preview, in studio mode.
    pub preview: bool,
    /// The program scene's ID and name.
    pub program_scene: Option<(&'a str, &'a str)>,
    /// The preview scene's ID and name, in studio mode.
    pub preview_scene: Option<(&'a str, &'a str)>,
    /// Every shared value, by name.
    pub values: &'a BTreeMap<String, Value>,
    /// Each bus's levels after its fader, the master's included; empty while no mixer
    /// runs.
    pub buses: &'a BTreeMap<BusId, BusLevels>,
}

/// A bus's levels as the mixer meters them after its fader, linear
/// full scale (1.0 is 0 dBFS), left then right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BusLevels {
    /// The largest absolute sample since the meters were last read (`meters.tick`).
    pub peak: [f32; 2],
    /// The RMS level over the most recent mixed block.
    pub rms: [f32; 2],
}

/// What a source's settings grant its page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    pub(crate) scenes: bool,
    /// The shared values it may read: whole names, and prefixes (`status.` for
    /// `status.*`) that cover every name below them.
    pub(crate) values: Vec<Covered>,
    /// The bus whose levels it may read (`page_api_bus`).
    pub(crate) bus: Option<BusId>,
    /// The MIDI input it may read (`page_api_midi_input`; empty for every input), while
    /// `page_api_midi` is on.
    pub(crate) midi: Option<String>,
    /// Whether it may read the tempo (`page_api_tempo`): the engine's
    /// `tempo.*` values, and a MIDI reading's `tempo`. No values grant covers them.
    pub(crate) tempo: bool,
    /// The JTunnel sender whose live data it may read (`page_api_data_input`; empty for
    /// whichever sender has each key), while `page_api_data` is on.
    pub(crate) data: Option<String>,
}

/// One entry of `page_api_values`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Covered {
    Name(String),
    /// Every name below this one: `status` for `status.*`.
    Below(String),
}

impl Grant {
    /// The grant `settings` make: `None` when `page_api` is off or absent (a kind built on
    /// `browser` without it never grants anything).
    ///
    /// # Errors
    /// [`SourceError::Setting`] for a `page_api_values` that isn't names or prefixes.
    pub(crate) fn of(settings: &Settings) -> Result<Option<Self>, SourceError> {
        if !settings
            .get("page_api")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(None);
        }
        let scenes = settings
            .get("page_api_scenes")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let on = |param: &str| {
            settings
                .get(param)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        // Each kind of data is read only while its own checkbox is on.
        let values = if on("page_api_shared_values") {
            parse_values(
                settings
                    .get("page_api_values")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )?
        } else {
            Vec::new()
        };
        let bus_setting = if on("page_api_audio") {
            settings.get("page_api_bus").unwrap_or(&Value::Null)
        } else {
            &Value::Null
        };
        let bus = match bus_setting {
            Value::Null => None,
            value => match Reference::from_value(value) {
                Some(Reference::Bus { bus_id }) => Some(bus_id),
                _ => {
                    return Err(SourceError::Setting {
                        param: "page_api_bus".into(),
                        reason: "must be a bus reference or null".into(),
                    });
                }
            },
        };
        let midi = if on("page_api_midi") {
            let input = settings
                .get("page_api_midi_input")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if input.len() > crate::midi::MAX_INPUT_NAME {
                return Err(SourceError::Setting {
                    param: "page_api_midi_input".into(),
                    reason: format!("must be at most {} bytes", crate::midi::MAX_INPUT_NAME),
                });
            }
            Some(input.to_owned())
        } else {
            None
        };
        let data = if on("page_api_data") {
            let input = settings
                .get("page_api_data_input")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if input.len() > MAX_DATA_INPUT || input.chars().any(char::is_control) {
                return Err(SourceError::Setting {
                    param: "page_api_data_input".into(),
                    reason: format!(
                        "must be at most {MAX_DATA_INPUT} bytes, with no control characters"
                    ),
                });
            }
            Some(input.to_owned())
        } else {
            None
        };
        Ok(Some(Self {
            scenes,
            values,
            bus,
            midi,
            tempo: on("page_api_tempo"),
            data,
        }))
    }

    /// What the page's `window.jstream` has.
    pub(crate) fn api(&self) -> PageApi {
        PageApi {
            scenes: self.scenes,
            values: !self.values.is_empty() || self.tempo,
            levels: self.bus.is_some(),
            midi: self.midi.is_some(),
            data: self.data.is_some(),
        }
    }

    /// Whether the page may read the value `name`.
    pub(crate) fn covers(&self, name: &str) -> bool {
        if name == TEMPO
            || name
                .strip_prefix(TEMPO)
                .is_some_and(|rest| rest.starts_with('.'))
        {
            return self.tempo;
        }
        self.values.iter().any(|covered| match covered {
            Covered::Name(own) => own == name,
            Covered::Below(prefix) => name
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with('.')),
        })
    }
}

/// `page_api_values`: comma-separated names (`status.text`) or prefixes ending in `.*`
/// (`counter.*`), with spaces around them ignored.
fn parse_values(text: &str) -> Result<Vec<Covered>, SourceError> {
    let invalid = |reason: String| SourceError::Setting {
        param: "page_api_values".into(),
        reason,
    };
    if text.len() > MAX_VALUES_GRANT_BYTES {
        return Err(invalid(format!(
            "must be at most {MAX_VALUES_GRANT_BYTES} bytes"
        )));
    }
    let mut out = Vec::new();
    for entry in text
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let (name, covered) = match entry.strip_suffix(".*") {
            Some(prefix) => (prefix, Covered::Below(prefix.to_owned())),
            None => (entry, Covered::Name(entry.to_owned())),
        };
        check_value_name(name, "page_api_values").map_err(|_| {
            invalid(format!(
                "`{entry}` isn't a value's name (dotted segments of a-z, 0-9 and _) or a \
                 prefix ending in .*"
            ))
        })?;
        if !out.contains(&covered) {
            out.push(covered);
        }
    }
    Ok(out)
}

/// What a granted page was sent last, so each update holds only what changed.
#[derive(Debug)]
pub(crate) struct Feed {
    grant: Grant,
    /// The most frames a second the page paints: one frame is the lead's floor.
    fps: u32,
    source: Option<String>,
    scenes: Option<String>,
    /// The covered values as last sent.
    values: BTreeMap<String, Value>,
    program: bool,
    preview: bool,
    shown_at: Option<f64>,
    preview_shown_at: Option<f64>,
    /// The clock time of the last anchor sent.
    anchored: Option<f64>,
    /// The mean age of the page's frames when the engine looks at them, in seconds.
    age: Option<f64>,
    /// What is still to be sent, merged: updates go at most once per page frame.
    pending: PageData,
    /// The clock time the last update was sent.
    sent: Option<f64>,
    /// The granted bus's scope, and the meter that finds its bands.
    meter: Option<(Arc<AudioScope>, AudioMeter)>,
    /// The levels as last sent.
    levels: Option<String>,
    /// Whether the granted bus had a reading at the last look: while it does, a page
    /// frame is always due, for the next.
    metering: bool,
    /// The millisecond the meter last measured at: its clock only counts up.
    measured: u64,
    /// The granted MIDI input's state, and the reading as last sent.
    midi: Option<Arc<MidiState>>,
    midi_sent: Option<String>,
    /// The input's change count at the last look, and whether something moved then
    /// (a message, or a playing song): while it did, a page frame is always due.
    midi_seen: Option<u64>,
    midi_moving: bool,
    /// The clock time of the last look.
    looked: Option<f64>,
    /// The log, read at each look that needs it.
    events: Vec<NoteEvent>,
    /// The engine's live data, for a grant of it.
    data: Option<LiveData>,
    /// Its change count at the last look.
    data_seen: Option<u64>,
    /// Each key's message as last sent: a key is sent again only when its message is
    /// another. Its text is the store's, made once for every page.
    data_sent: BTreeMap<String, DataText>,
}

impl Feed {
    /// A feed for `grant`'s page painting `fps` frames a second, whose granted bus (if
    /// any) has its bands found in `scope`.
    pub(crate) fn new(grant: Grant, fps: u32, scope: Option<Arc<AudioScope>>) -> Self {
        let meter = grant
            .bus
            .as_ref()
            .and(scope)
            .map(|scope| (scope, AudioMeter::new()));
        Self {
            grant,
            fps: fps.max(1),
            source: None,
            scenes: None,
            values: BTreeMap::new(),
            program: false,
            preview: false,
            shown_at: None,
            preview_shown_at: None,
            anchored: None,
            age: None,
            pending: PageData::default(),
            sent: None,
            meter,
            levels: None,
            metering: false,
            measured: 0,
            midi: None,
            midi_sent: None,
            midi_seen: None,
            midi_moving: false,
            looked: None,
            events: Vec::new(),
            data: None,
            data_seen: None,
            data_sent: BTreeMap::new(),
        }
    }

    /// The feed with `data` as the live data its grant reads. Without a call, a grant of
    /// data reads a sender that never sends.
    pub(crate) fn with_data(mut self, data: LiveData) -> Self {
        if self.grant.data.is_some() {
            self.data = Some(data);
        }
        self
    }

    /// The feed with `state` as its granted MIDI input's. Without a call, a
    /// grant of MIDI reads an input that never plays.
    pub(crate) fn with_midi(mut self, state: Arc<MidiState>) -> Self {
        if self.grant.midi.is_some() {
            self.midi = Some(state);
        }
        self
    }

    /// Adds `data` to what is still to be sent: a later clock, visibility or scenes
    /// replaces the earlier, and a later value replaces the same name's.
    pub(crate) fn post(&mut self, data: PageData) {
        let pending = &mut self.pending;
        if data.clock.is_some() {
            pending.clock = data.clock;
        }
        if data.source.is_some() {
            pending.source = data.source;
        }
        if data.scenes.is_some() {
            pending.scenes = data.scenes;
        }
        if data.levels.is_some() {
            pending.levels = data.levels;
        }
        if data.midi.is_some() {
            pending.midi = data.midi;
        }
        for (key, value) in data.data {
            match pending.data.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = value,
                None => pending.data.push((key, value)),
            }
        }
        for (name, value) in data.values {
            match pending.values.iter_mut().find(|(n, _)| *n == name) {
                Some(entry) => entry.1 = value,
                None => pending.values.push((name, value)),
            }
        }
    }

    /// What is still to be sent, if a page frame has passed since the last update at
    /// `now` (or the clock went back), else `None`, keeping it. A clock anchor in it is
    /// moved to `now`.
    pub(crate) fn flush(&mut self, now: MediaTime) -> Option<PageData> {
        let now = now.as_secs_f64();
        if self.pending.is_empty() || !now.is_finite() {
            return None;
        }
        let ready = self
            .sent
            .is_none_or(|sent| now < sent || now - sent >= self.frame());
        if !ready {
            return None;
        }
        self.sent = Some(now);
        let mut data = std::mem::take(&mut self.pending);
        // A held anchor says what the clock reads as it is sent, not when it was made.
        if let Some((_, lead)) = data.clock {
            data.clock = Some((now, lead));
            self.anchored = Some(now);
        }
        Some(data)
    }

    /// When what is still to be sent may go, on the media clock, or `None` with nothing
    /// pending. While the granted bus has a reading, the granted MIDI input moves, or live
    /// data is granted, the
    /// next page frame is always due, for the reading then; while that input rests, a
    /// look every [`MIDI_IDLE`] sees it move again.
    pub(crate) fn due(&self) -> Option<MediaTime> {
        // With no MIDI state to read, there's nothing to look at. Live data lands at any
        // time, so a page granted it is looked at every page frame: one atomic load says
        // whether anything changed.
        let resting = self.midi.is_some() && !self.midi_moving;
        if self.pending.is_empty() && !self.metering && !self.midi_moving && self.data.is_none() {
            if !resting {
                return None;
            }
            let at = self.looked.unwrap_or(0.0) + MIDI_IDLE;
            return Some(micros(at));
        }
        // Something to send goes a page frame after the last update; with nothing to
        // send, the next look is a page frame after the last look. The last update can
        // be long past (live data granted but resting), and timing a look from it would
        // ask for one at once, every plan, so the sources thread re-planned without a
        // break.
        let last = if self.pending.is_empty() {
            self.looked
        } else {
            self.sent
        };
        let at = last.map_or(0.0, |last| last + self.frame());
        Some(micros(at))
    }

    /// One page frame, in seconds.
    fn frame(&self) -> f64 {
        1.0 / f64::from(self.fps)
    }

    /// The update `view` makes: what changed since the last, and a clock anchor when
    /// one is due.
    pub(crate) fn view(&mut self, view: &PageView<'_>) -> PageData {
        let now = view.now.as_secs_f64();
        if view.program && !self.program {
            self.shown_at = Some(now);
        }
        if view.preview && !self.preview {
            self.preview_shown_at = Some(now);
        }
        self.program = view.program;
        self.preview = view.preview;
        let source = json!({
            "shown": self.program,
            "previewShown": self.preview,
            "shownAt": self.shown_at,
            "previewShownAt": self.preview_shown_at,
        })
        .to_string();
        let mut data = PageData {
            clock: self.anchor(now),
            source: changed(&mut self.source, source),
            ..PageData::default()
        };
        if self.grant.scenes {
            let scene = |scene: Option<(&str, &str)>| {
                scene.map_or(Value::Null, |(id, name)| json!({ "id": id, "name": name }))
            };
            let scenes = json!({
                "program": scene(view.program_scene),
                "preview": scene(view.preview_scene),
            })
            .to_string();
            data.scenes = changed(&mut self.scenes, scenes);
        }
        if let Some(bus) = &self.grant.bus {
            let reading = view.buses.get(bus);
            self.metering = reading.is_some();
            let levels = reading.map_or_else(
                || "null".to_owned(),
                |levels| {
                    let secs = view.now.as_secs_f64();
                    let ms = if secs.is_finite() && secs > 0.0 {
                        (secs * 1000.0) as u64
                    } else {
                        0
                    }
                    .max(self.measured);
                    self.measured = ms;
                    let bands = self
                        .meter
                        .as_mut()
                        .map(|(scope, meter)| meter.measure(scope, ms).bands);
                    levels_json(levels, bands.as_ref().map(<[f32; METER_BANDS]>::as_slice))
                },
            );
            data.levels = changed(&mut self.levels, levels);
        }
        self.looked = Some(now);
        if let (Some(input), Some(state)) = (&self.grant.midi, &self.midi) {
            let changes = state.changes();
            let now_ms = if now.is_finite() && now > 0.0 {
                (now * 1000.0) as u64
            } else {
                0
            };
            let tempo = self.grant.tempo;
            let playing = tempo && state.tempo().is_some_and(|t| t.playing && t.clock(now_ms));
            self.midi_moving = self.midi_seen != Some(changes) || playing;
            if self.midi_moving || self.midi_sent.is_none() {
                self.midi_seen = Some(changes);
                let reading = midi_json(input, state, tempo, now_ms, &mut self.events);
                data.midi = changed(&mut self.midi_sent, reading);
            }
        }
        if let (Some(input), Some(live)) = (&self.grant.data, &self.data) {
            let changes = live.changes();
            if self.data_seen != Some(changes) {
                self.data_seen = Some(changes);
                let input = (!input.is_empty()).then_some(input.as_str());
                let now = live.texts(input);
                let sent = &mut self.data_sent;
                sent.retain(|key, _| {
                    let kept = now.iter().any(|(k, _)| k == key);
                    if !kept {
                        data.data.push((key.clone(), None));
                    }
                    kept
                });
                for (key, message) in now {
                    if sent.get(&key).is_none_or(|was| !was.same(&message)) {
                        data.data
                            .push((key.clone(), Some(String::from(&**message.text()))));
                        sent.insert(key, message);
                    }
                }
            }
        }
        if !self.grant.values.is_empty() || self.grant.tempo {
            let grant = &self.grant;
            let values = &mut self.values;
            values.retain(|name, _| {
                let kept = view.values.contains_key(name) && grant.covers(name);
                if !kept {
                    data.values.push((name.clone(), None));
                }
                kept
            });
            // Compared as values, so only a changed one is written out as text.
            for (name, value) in view.values.iter().filter(|(name, _)| grant.covers(name)) {
                if values.get(name) != Some(value) {
                    values.insert(name.clone(), value.clone());
                    data.values.push((name.clone(), Some(value.to_string())));
                }
            }
        }
        data
    }

    /// A clock anchor at `now` if one is due: the first, every [`ANCHOR_EVERY`] after
    /// that, and at once when the clock jumps. `age` is how old the page's latest frame
    /// is at `now`, if known, which the lead's mean takes in.
    pub(crate) fn clock(&mut self, now: MediaTime, age: Option<f64>) -> Option<(f64, f64)> {
        if let Some(age) = age.filter(|age| age.is_finite() && *age >= 0.0 && *age < JUMP) {
            self.age = Some(match self.age {
                Some(mean) => mean + AGE_WEIGHT * (age - mean),
                None => age,
            });
        }
        self.anchor(now.as_secs_f64())
    }

    fn anchor(&mut self, now: f64) -> Option<(f64, f64)> {
        let due = match self.anchored {
            None => true,
            Some(last) => now < last || now - last >= ANCHOR_EVERY || now - last > JUMP,
        };
        if !due || !now.is_finite() {
            return None;
        }
        self.anchored = Some(now);
        Some((now, self.lead()))
    }

    /// The page's delay from paint to program: one frame interval, plus the mean age of
    /// its frames when the engine samples them.
    fn lead(&self) -> f64 {
        1.0 / f64::from(self.fps) + self.age.unwrap_or(0.0)
    }
}

/// A bus reading as the page's `levels` JSON: `peak` and `rms` left then right, and
/// `bands` from the lowest, each to three decimals. Without a scope every band is 0.
fn levels_json(levels: &BusLevels, bands: Option<&[f32]>) -> String {
    let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let pair = |pair: [f32; 2]| [round(pair[0]), round(pair[1])];
    let silent = [0.0; METER_BANDS];
    let bands: Vec<f64> = bands.unwrap_or(&silent).iter().map(|&b| round(b)).collect();
    json!({
        "peak": pair(levels.peak),
        "rms": pair(levels.rms),
        "bands": bands,
    })
    .to_string()
}

/// A MIDI input's state at `now_ms` as the page's `midi` JSON: its `tempo` (`null` before
/// its clock or transport, or without `tempo`, the tempo grant), held `notes` and non-zero
/// `controllers` as `[channel, key or controller, value]` with channels 1 to 16, non-zero
/// `bend` and `pressure` as `[channel, value]`, and the `recent` note-ons of the last two
/// seconds as `[at, channel, key, velocity]`, oldest first. Times are seconds on the page's
/// clock.
fn midi_json(
    input: &str,
    state: &MidiState,
    tempo: bool,
    now_ms: u64,
    events: &mut Vec<NoteEvent>,
) -> String {
    let secs = |ms: u64| ms as f64 / 1000.0;
    let reading = if tempo { state.tempo() } else { None };
    let tempo = reading.map_or(Value::Null, |t| {
        json!({
            "bpm": t.bpm.map(|bpm| (bpm * 100.0).round() / 100.0),
            "playing": t.playing,
            "clock": t.clock(now_ms),
            "beat": (t.beat_at(now_ms) * 1000.0).round() / 1000.0,
            "at": secs(now_ms),
        })
    });
    let mut notes = Vec::new();
    let mut controllers = Vec::new();
    let mut bend = Vec::new();
    let mut pressure = Vec::new();
    for channel in 0..CHANNELS as u8 {
        let shown = channel + 1;
        for key in 0..KEYS as u8 {
            let velocity = state.held(channel, key);
            if velocity > 0 && notes.len() < MAX_MIDI_NOTES {
                notes.push(json!([shown, key, velocity]));
            }
            let value = state.controller(channel, key);
            if value > 0 && controllers.len() < MAX_MIDI_CONTROLLERS {
                controllers.push(json!([shown, key, value]));
            }
        }
        if state.bend(channel) != 0 {
            bend.push(json!([shown, state.bend(channel)]));
        }
        if state.pressure(channel) != 0 {
            pressure.push(json!([shown, state.pressure(channel)]));
        }
    }
    state.recent(events, crate::midi::LOG);
    let since = now_ms.saturating_sub(MIDI_RECENT_MS);
    let mut recent: Vec<Value> = events
        .iter()
        .rev()
        .filter(|e| e.velocity > 0 && e.at_ms >= since)
        .take(MAX_MIDI_RECENT)
        .map(|e| json!([secs(e.at_ms), e.channel + 1, e.key, e.velocity]))
        .collect();
    recent.reverse();
    json!({
        "input": input,
        "tempo": tempo,
        "notes": notes,
        "controllers": controllers,
        "bend": bend,
        "pressure": pressure,
        "recent": recent,
    })
    .to_string()
}

/// `at` seconds on the media clock, rounded up to a microsecond, so an update is never
/// early.
fn micros(at: f64) -> MediaTime {
    let micros = (at * 1e6).ceil();
    MediaTime::new(
        if micros.is_finite() {
            micros as i64
        } else {
            i64::MAX
        },
        jstream_media::Timebase::MICROS,
    )
}

/// `now` if it differs from what `last` holds, which then holds it.
fn changed(last: &mut Option<String>, now: String) -> Option<String> {
    if last.as_ref() == Some(&now) {
        return None;
    }
    *last = Some(now.clone());
    Some(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_media::Timebase;

    static NO_BUSES: BTreeMap<BusId, BusLevels> = BTreeMap::new();

    fn at(ms: i64) -> MediaTime {
        MediaTime::new(ms, Timebase::MILLIS)
    }

    fn settings(pairs: &[(&str, Value)]) -> Settings {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    #[test]
    fn the_grant_follows_the_settings() {
        assert_eq!(Grant::of(&settings(&[])).unwrap(), None);
        assert_eq!(
            Grant::of(&settings(&[
                ("page_api", json!(false)),
                ("page_api_scenes", json!(true))
            ]))
            .unwrap(),
            None
        );
        let names = (
            "page_api_values",
            json!(" status.text, counter.* ,,counter.*"),
        );
        // Without its checkbox, the names grant nothing.
        let unchecked = Grant::of(&settings(&[("page_api", json!(true)), names.clone()]))
            .unwrap()
            .unwrap();
        assert!(unchecked.values.is_empty());
        let grant = Grant::of(&settings(&[
            ("page_api", json!(true)),
            ("page_api_shared_values", json!(true)),
            names,
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(
            grant.values,
            [
                Covered::Name("status.text".into()),
                Covered::Below("counter".into())
            ]
        );
        assert_eq!(
            grant.api(),
            PageApi {
                scenes: false,
                values: true,
                levels: false,
                midi: false,
                data: false,
            }
        );
        let values_on = ("page_api_shared_values", json!(true));
        assert!(grant.covers("status.text"));
        assert!(grant.covers("counter.a.b"));
        assert!(!grant.covers("counter"));
        assert!(!grant.covers("counterx.a"));
        assert!(!grant.covers("status"));
        for bad in ["Status", "a..b", "*", "a.*.b", ".*"] {
            assert!(
                Grant::of(&settings(&[
                    ("page_api", json!(true)),
                    values_on.clone(),
                    ("page_api_values", json!(bad))
                ]))
                .is_err(),
                "{bad}"
            );
        }
        let long = "a,".repeat(MAX_VALUES_GRANT_BYTES);
        assert!(
            Grant::of(&settings(&[
                ("page_api", json!(true)),
                values_on,
                ("page_api_values", json!(long))
            ]))
            .is_err()
        );
    }

    #[test]
    fn a_feed_sends_what_changed_and_only_what_the_grant_covers() {
        let grant = Grant {
            scenes: true,
            values: vec![Covered::Below("status".into())],
            bus: None,
            midi: None,
            tempo: false,
            data: None,
        };
        let mut feed = Feed::new(grant, 50, None);
        let mut values = BTreeMap::new();
        values.insert("status.text".to_owned(), json!("On air"));
        values.insert("secret".to_owned(), json!(1));
        fn view(values: &BTreeMap<String, Value>, program: bool, ms: i64) -> PageView<'_> {
            PageView {
                now: at(ms),
                program,
                preview: false,
                program_scene: Some(("scn_1", "Main")),
                preview_scene: None,
                values,
                buses: &NO_BUSES,
            }
        }
        let first = feed.view(&view(&values, false, 1000));
        assert_eq!(first.clock, Some((1.0, 0.02)));
        assert_eq!(
            first.source.as_deref(),
            Some(r#"{"previewShown":false,"previewShownAt":null,"shown":false,"shownAt":null}"#)
        );
        assert_eq!(
            first.scenes.as_deref(),
            Some(r#"{"preview":null,"program":{"id":"scn_1","name":"Main"}}"#)
        );
        assert_eq!(
            first.values,
            [("status.text".to_owned(), Some(r#""On air""#.to_owned()))]
        );
        // Nothing changed, and no anchor is due yet.
        assert!(feed.view(&view(&values, false, 1100)).is_empty());
        // Shown: its time is the clock's then.
        let shown = feed.view(&view(&values, true, 2000));
        assert_eq!(
            shown.source.as_deref(),
            Some(r#"{"previewShown":false,"previewShownAt":null,"shown":true,"shownAt":2.0}"#)
        );
        assert_eq!(shown.scenes, None);
        values.remove("status.text");
        let removed = feed.view(&view(&values, true, 2100));
        assert_eq!(removed.values, [("status.text".to_owned(), None)]);
    }

    #[test]
    fn a_feed_sends_each_live_data_key_that_changed_from_its_sender() {
        let grant = Grant {
            scenes: false,
            values: Vec::new(),
            bus: None,
            midi: None,
            tempo: false,
            data: Some("Bitwig".into()),
        };
        let live = LiveData::new();
        live.put("Bitwig", "transport", br#"{"playing":true}"#, 0)
            .expect("taken");
        live.put("Other", "meters", br#"{"master":[1,1]}"#, 0)
            .expect("taken");
        let mut feed = Feed::new(grant, 50, None).with_data(live.clone());
        assert!(feed.grant.api().data);
        let values = BTreeMap::new();
        let view = |ms: i64| PageView {
            now: at(ms),
            program: false,
            preview: false,
            program_scene: None,
            preview_scene: None,
            values: &values,
            buses: &NO_BUSES,
        };
        let first = feed.view(&view(1000));
        assert_eq!(
            first.data,
            [(
                "transport".to_owned(),
                Some(r#"{"playing":true}"#.to_owned())
            )],
            "only its own sender's"
        );
        assert!(feed.due().is_some(), "it keeps looking");
        assert!(feed.view(&view(1100)).data.is_empty(), "nothing new");
        // Resting data is looked at again a page frame (20 ms) after the last look, not
        // a page frame after the last update, which would be due at once.
        assert!(feed.view(&view(5000)).data.is_empty(), "still nothing new");
        assert_eq!(
            feed.due(),
            Some(MediaTime::new(5_020_000, Timebase::MICROS)),
            "a page frame after the last look"
        );
        live.put("Bitwig", "clock", br#"{"bar":2}"#, 0)
            .expect("taken");
        let next = feed.view(&view(1200));
        assert_eq!(
            next.data,
            [("clock".to_owned(), Some(r#"{"bar":2}"#.to_owned()))]
        );
        live.restart("Bitwig");
        let mut gone = feed.view(&view(1300)).data;
        gone.sort();
        assert_eq!(
            gone,
            [("clock".to_owned(), None), ("transport".to_owned(), None)]
        );
    }

    #[test]
    fn pages_on_the_same_key_share_one_text_made_once() {
        let grant = Grant {
            scenes: false,
            values: Vec::new(),
            bus: None,
            midi: None,
            tempo: false,
            data: Some("Bitwig".into()),
        };
        let live = LiveData::new();
        live.put("Bitwig", "transport", br#"{ "playing" : true }"#, 0)
            .expect("taken");
        let mut one = Feed::new(grant.clone(), 50, None).with_data(live.clone());
        let mut two = Feed::new(grant, 50, None).with_data(live.clone());
        let values = BTreeMap::new();
        let view = PageView {
            now: at(1000),
            program: false,
            preview: false,
            program_scene: None,
            preview_scene: None,
            values: &values,
            buses: &NO_BUSES,
        };
        let sent = |feed: &mut Feed| feed.view(&view).data;
        let expected = [(
            "transport".to_owned(),
            Some(r#"{"playing":true}"#.to_owned()),
        )];
        assert_eq!(sent(&mut one), expected);
        assert_eq!(sent(&mut two), expected, "the same text as before");
        let text = |feed: &Feed| Arc::clone(feed.data_sent["transport"].text());
        // One text, so one encode: a second would have made another.
        assert!(Arc::ptr_eq(&text(&one), &text(&two)));
        let (_, stored) = live.texts(Some("Bitwig")).remove(0);
        assert!(Arc::ptr_eq(stored.text(), &text(&one)), "the store's own");
        // A new message is a new text, which both pages share again.
        live.put("Bitwig", "transport", br#"{"playing":false}"#, 0)
            .expect("taken");
        let view = PageView {
            now: at(1100),
            ..view
        };
        let again = |feed: &mut Feed| feed.view(&view).data;
        assert_eq!(
            again(&mut one),
            [(
                "transport".to_owned(),
                Some(r#"{"playing":false}"#.to_owned())
            )]
        );
        assert_eq!(again(&mut two).len(), 1);
        assert!(Arc::ptr_eq(&text(&one), &text(&two)));
        assert!(!Arc::ptr_eq(&text(&one), stored.text()));
    }

    #[test]
    fn a_feed_sends_at_most_one_update_per_page_frame() {
        let grant = Grant {
            scenes: false,
            values: vec![Covered::Below("counter".into())],
            bus: None,
            midi: None,
            tempo: false,
            data: None,
        };
        // 50 a second: one page frame is 20 ms.
        let mut feed = Feed::new(grant, 50, None);
        let value = |n: i64| PageData {
            values: vec![("counter.a".to_owned(), Some(n.to_string()))],
            ..PageData::default()
        };
        assert_eq!(feed.due(), None, "nothing pending");
        feed.post(value(1));
        assert_eq!(
            feed.flush(at(1000)),
            Some(value(1)),
            "the first goes at once"
        );
        // Three more within the frame merge into one, the latest winning.
        feed.post(value(2));
        feed.post(PageData {
            source: Some("{}".to_owned()),
            ..PageData::default()
        });
        feed.post(value(3));
        assert_eq!(feed.flush(at(1010)), None);
        assert_eq!(
            feed.due(),
            Some(MediaTime::new(1_020_000, Timebase::MICROS))
        );
        let merged = feed.flush(at(1020)).expect("a frame has passed");
        assert_eq!(merged.source.as_deref(), Some("{}"));
        assert_eq!(merged.values, value(3).values);
        assert_eq!(feed.due(), None);
        // A held anchor goes out as the clock reads when it is sent.
        feed.post(PageData {
            clock: Some((1.03, 0.02)),
            ..PageData::default()
        });
        assert_eq!(feed.flush(at(1030)), None);
        assert_eq!(
            feed.flush(at(1045)).and_then(|data| data.clock),
            Some((1.045, 0.02))
        );
        // A clock that went back sends at once.
        feed.post(value(4));
        assert_eq!(feed.flush(at(500)), Some(value(4)));
    }

    #[test]
    fn a_page_given_a_bus_reads_its_levels_each_frame() {
        let vod = BusId::new("vod");
        let bus = (
            "page_api_bus",
            Reference::Bus {
                bus_id: vod.clone(),
            }
            .to_value(),
        );
        // Without its checkbox, the bus grants nothing.
        let unchecked = Grant::of(&settings(&[("page_api", json!(true)), bus.clone()]))
            .unwrap()
            .unwrap();
        assert_eq!(unchecked.bus, None);
        assert!(!unchecked.api().levels);
        let grant = Grant::of(&settings(&[
            ("page_api", json!(true)),
            ("page_api_audio", json!(true)),
            bus,
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(grant.bus, Some(vod.clone()));
        assert!(grant.api().levels);
        assert!(
            Grant::of(&settings(&[
                ("page_api", json!(true)),
                ("page_api_audio", json!(true)),
                ("page_api_bus", json!("vod"))
            ]))
            .is_err()
        );
        let scope = Arc::new(AudioScope::new());
        let mut feed = Feed::new(grant, 50, Some(Arc::clone(&scope)));
        let values = BTreeMap::new();
        let mut buses = BTreeMap::new();
        fn view<'a>(
            values: &'a BTreeMap<String, Value>,
            buses: &'a BTreeMap<BusId, BusLevels>,
            ms: i64,
        ) -> PageView<'a> {
            PageView {
                now: at(ms),
                program: true,
                preview: false,
                program_scene: None,
                preview_scene: None,
                values,
                buses,
            }
        }
        // No mixer: null, and no frame is due for it.
        let none = feed.view(&view(&values, &buses, 1000));
        assert_eq!(none.levels.as_deref(), Some("null"));
        feed.post(none);
        assert!(feed.flush(at(1000)).is_some());
        assert_eq!(feed.due(), None);
        // A 1 kHz tone on the bus: levels and bands, and the next frame is always due.
        let tone: Vec<f32> = (0..4800)
            .flat_map(|n| {
                let v = 0.5 * (std::f32::consts::TAU * 1000.0 * n as f32 / 48_000.0).sin();
                [v, v]
            })
            .collect();
        scope.push(48_000, &tone);
        buses.insert(
            vod.clone(),
            BusLevels {
                peak: [0.5, 0.25],
                rms: [0.3536, 0.1768],
            },
        );
        let reading = feed.view(&view(&values, &buses, 1020));
        let levels: Value = serde_json::from_str(reading.levels.as_deref().unwrap()).unwrap();
        assert_eq!(levels["peak"], json!([0.5, 0.25]));
        assert_eq!(levels["rms"], json!([0.354, 0.177]));
        let bands = levels["bands"].as_array().unwrap();
        assert_eq!(bands.len(), METER_BANDS);
        assert!(bands.iter().any(|b| b.as_f64().unwrap() > 0.5), "{bands:?}");
        feed.post(reading);
        assert!(feed.flush(at(1020)).is_some());
        assert_eq!(
            feed.due(),
            Some(MediaTime::new(1_040_000, Timebase::MICROS))
        );
        // The bus goes: null once.
        buses.clear();
        assert_eq!(
            feed.view(&view(&values, &buses, 1040)).levels.as_deref(),
            Some("null")
        );
        assert_eq!(feed.view(&view(&values, &buses, 1060)).levels, None);
    }

    #[test]
    fn a_page_without_scenes_or_values_gets_neither() {
        let mut feed = Feed::new(
            Grant {
                scenes: false,
                values: Vec::new(),
                bus: None,
                midi: None,
                tempo: false,
                data: None,
            },
            30,
            None,
        );
        let mut values = BTreeMap::new();
        values.insert("status.text".to_owned(), json!("x"));
        let data = feed.view(&PageView {
            now: at(0),
            program: true,
            preview: false,
            program_scene: Some(("scn_1", "Main")),
            preview_scene: None,
            values: &values,
            buses: &NO_BUSES,
        });
        assert_eq!(data.scenes, None);
        assert!(data.values.is_empty());
        assert!(data.source.is_some());
    }

    #[test]
    fn anchors_come_every_quarter_second_and_when_the_clock_jumps() {
        let mut feed = Feed::new(
            Grant {
                scenes: false,
                values: Vec::new(),
                bus: None,
                midi: None,
                tempo: false,
                data: None,
            },
            25,
            None,
        );
        assert_eq!(feed.clock(at(1000), None), Some((1.0, 0.04)));
        assert_eq!(feed.clock(at(1200), None), None);
        assert_eq!(feed.clock(at(1250), Some(0.01)).map(|c| c.0), Some(1.25));
        // Backwards: a jump.
        assert_eq!(feed.clock(at(900), None).map(|c| c.0), Some(0.9));
        // The lead takes in the frames' mean age.
        let (_, lead) = feed.clock(at(5000), Some(0.03)).unwrap();
        assert!((lead - (0.04 + 0.012)).abs() < 1e-9, "{lead}");
    }
}
