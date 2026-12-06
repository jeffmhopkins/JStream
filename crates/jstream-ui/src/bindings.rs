//! Keys and the triggers the engine hears, and the actions they run:
//! the model behind the trigger list, the action picker and Settings › Keys & MIDI.
//!
//! A trigger is a key chord, a MIDI note, control change or program change, a field of a
//! sender's live data, an audio level crossing a level, or a pilot meeting an item. Each runs
//! one or more actions, in the order they were bound. This module is pure: it lists the
//! collection's triggers with what they run ([`rows`]), describes them for people
//! ([`When::label`], [`describe`]), names every kind of action a person can bind
//! ([`Pick`], [`Pick::ALL`]) and builds the edits that add and remove them.

use crate::store::Collection;
use jstream_control::protocol::{
    Action, BusId, ChannelSwitch, Chord, Edit, Finite32, ItemId, MotionMeasure, MuteTo, OutputId,
    OutputKind, SceneId, ShowId, SourceId, TimelineId, Trigger,
};

/// What fires a row: a key chord, or a MIDI trigger.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum When {
    /// A key chord, heard while JStream has the focus or, in the desktop app, anywhere.
    Key(Chord),
    /// A MIDI note, control change or program change, or a live-data, audio or pilot
    /// trigger, which the engine hears.
    Midi(Trigger),
}

impl When {
    /// How people read it: `Ctrl+1`, or `Note 36 · ch 10 · Pads`.
    pub fn label(&self) -> String {
        match self {
            When::Key(chord) => crate::hotkeys::label(chord),
            When::Midi(trigger) => midi_label(trigger),
        }
    }

    /// The edit that binds `action` to it, adding it after what it runs already.
    pub fn bind(&self, action: Action) -> Edit {
        match self {
            When::Key(chord) => Edit::HotkeySet {
                chord: chord.clone(),
                action,
            },
            When::Midi(trigger) => Edit::BindingSet {
                trigger: trigger.clone(),
                action,
            },
        }
    }

    /// The edit that unbinds `action` from it, or, with `None`, every action it runs.
    pub fn unbind(&self, action: Option<Action>) -> Edit {
        match self {
            When::Key(chord) => Edit::HotkeyClear {
                chord: chord.clone(),
                action,
            },
            When::Midi(trigger) => Edit::BindingClear {
                trigger: trigger.clone(),
                action,
            },
        }
    }

    /// Whether `filter`, lowercased, is in its label or what it runs.
    fn matches(&self, filter: &str) -> bool {
        self.label().to_lowercase().contains(filter)
    }
}

/// A MIDI trigger as people read it: its kind and number, then its channel and input
/// when it names them.
pub fn midi_label(trigger: &Trigger) -> String {
    let what = match trigger {
        Trigger::MidiNote { note, .. } => format!("Note {note}"),
        Trigger::MidiCc { controller, .. } => format!("CC {controller}"),
        Trigger::MidiProgram { program, .. } => format!("Program {program}"),
        // A live-data, audio or pilot trigger says what it reads as the protocol writes it.
        Trigger::Data { .. } | Trigger::Audio { .. } | Trigger::Pilot { .. } => {
            return trigger.to_string();
        }
    };
    let mut parts = vec![what];
    parts.push(match trigger.channel() {
        Some(channel) => format!("ch {channel}"),
        None => "any channel".into(),
    });
    parts.push(trigger.input().unwrap_or("any input").to_owned());
    parts.join(" · ")
}

/// One trigger and every action it runs, in the order they run.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What fires it.
    pub when: When,
    /// What it runs, in order: only the actions this version knows.
    pub does: Vec<Action>,
}

/// Every key and MIDI trigger in the collection with what it runs: keys first, in chord
/// order, then MIDI triggers in trigger order.
pub fn rows(collection: &Collection) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut push = |when: When, action: Option<Action>| {
        let Some(action) = action else {
            return;
        };
        match rows.last_mut() {
            Some(row) if row.when == when => row.does.push(action),
            _ => rows.push(Row {
                when,
                does: vec![action],
            }),
        }
    };
    for binding in &collection.hotkeys {
        push(When::Key(binding.chord.clone()), binding.action());
    }
    for binding in &collection.bindings {
        push(When::Midi(binding.trigger.clone()), binding.action());
    }
    rows
}

/// The rows whose trigger or actions mention `filter`, ignoring case; all of them for an
/// empty filter.
pub fn filtered(rows: Vec<Row>, collection: &Collection, filter: &str) -> Vec<Row> {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return rows;
    }
    rows.into_iter()
        .filter(|row| {
            row.when.matches(&filter)
                || row
                    .does
                    .iter()
                    .any(|a| describe(a, collection).to_lowercase().contains(&filter))
        })
        .collect()
}

/// What `action` does, as people read it: "Switch to Intro", "Start or stop Twitch".
pub fn describe(action: &Action, c: &Collection) -> String {
    let scene = |id: &SceneId| {
        c.scene(id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let item = |id: &ItemId| {
        c.item(id)
            .map(|(_, item)| c.source_name(&item.source_id))
            .unwrap_or_else(|| id.to_string())
    };
    let output = |id: &OutputId| output_name(c, id);
    let timeline = |id: &TimelineId| {
        c.timeline(id)
            .map(|(_, t)| t.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.to_string())
    };
    let show = |id: &ShowId| show_name(c, id);
    let bookmark = |show_id: &ShowId, id: &str| {
        c.shows
            .iter()
            .find(|s| &s.show_id == show_id)
            .and_then(|s| bookmark_name(s, id))
            .unwrap_or_else(|| id.to_owned())
    };
    match action {
        Action::SceneSwitch { scene_id, .. } => format!("Switch to {}", scene(scene_id)),
        Action::StudioSetPreview { scene_id } => format!("Preview {}", scene(scene_id)),
        Action::SceneWarm { scene_id } => format!("Warm {}", scene(scene_id)),
        Action::SceneCool { scene_id } => format!("Stop warming {}", scene(scene_id)),
        Action::OutputStart { output_id } => format!("Start {}", output(output_id)),
        Action::OutputStop { output_id } => format!("Stop {}", output(output_id)),
        Action::OutputToggle { output_id } => format!("Start or stop {}", output(output_id)),
        Action::ItemShow { item_id, .. } => format!("Show {}", item(item_id)),
        Action::ItemHide { item_id, .. } => format!("Hide {}", item(item_id)),
        Action::ItemToggle { item_id, .. } => format!("Show or hide {}", item(item_id)),
        Action::ChannelSwitch { channel_id, to } => format!(
            "{} {}",
            match to {
                ChannelSwitch::On => "Switch on",
                ChannelSwitch::Off => "Switch off",
                ChannelSwitch::Toggle => "Switch on or off",
                ChannelSwitch::HoldOn => "Hold on",
                ChannelSwitch::HoldOff => "Hold off",
            },
            c.channel_name(channel_id)
        ),
        Action::ChannelSetValue {
            channel_id, value, ..
        } => format!(
            "Set {} to {}",
            c.channel_name(channel_id),
            percent(value.get())
        ),
        Action::ChannelNudge { channel_id, by, .. } => format!(
            "Nudge {} by {}{}",
            c.channel_name(channel_id),
            if by.get() >= 0.0 { "+" } else { "" },
            percent(by.get())
        ),
        Action::TimelinePlay { timeline_id, .. } => format!("Play {}", timeline(timeline_id)),
        Action::TimelineStop { timeline_id } => format!("Stop {}", timeline(timeline_id)),
        Action::SourceRestart { source_id } => format!("Restart {}", c.source_name(source_id)),
        Action::SceneZoomCamera { scene_id, steps } => format!(
            "Zoom {}'s camera {} {}",
            scene(scene_id),
            if *steps >= 0 { "in" } else { "out" },
            steps.unsigned_abs()
        ),
        Action::PilotSetEnabled {
            scene_id, enabled, ..
        } => {
            let target = scene_id
                .as_ref()
                .map_or_else(|| "the program scene".to_owned(), scene);
            match enabled {
                jstream_control::protocol::PilotSwitch::On => format!("Pilot {target}"),
                jstream_control::protocol::PilotSwitch::Off => format!("Stop piloting {target}"),
                jstream_control::protocol::PilotSwitch::Toggle => {
                    format!("Pilot or stop piloting {target}")
                }
            }
        }
        Action::AudioResetLoudness {} => "Reset the loudness meter".into(),
        Action::ShowPlay {
            show_id,
            bookmark_id,
            rehearse,
        } => {
            let verb = if *rehearse { "Rehearse" } else { "Play" };
            match bookmark_id {
                Some(b) => format!("{verb} {} from {}", show(show_id), bookmark(show_id, b)),
                None => format!("{verb} {}", show(show_id)),
            }
        }
        Action::ShowContinue => "Continue the show".into(),
        Action::ShowPause => "Pause the show".into(),
        Action::ShowStop => "Stop the show".into(),
        Action::ShowBack => "Back to the show's last bookmark".into(),
        Action::ShowSkip => "Skip to the show's next bookmark".into(),
        Action::ShowGoTo {
            show_id,
            bookmark_id,
        } => format!(
            "Go to {} in {}",
            bookmark(show_id, bookmark_id),
            show(show_id)
        ),
        Action::ShowGoToNumber { number } => format!("Go to bookmark {number}"),
        Action::OverlayShow { scene_id } => format!("Show overlay {}", scene(scene_id)),
        Action::OverlayHide { scene_id } => format!("Hide overlay {}", scene(scene_id)),
        Action::OverlayToggle { scene_id } => {
            format!("Show or hide overlay {}", scene(scene_id))
        }
        Action::SourceMute { source_id, to } => mute_words(*to, &c.source_name(source_id)),
        Action::BusMute { bus_id, to } => mute_words(*to, &bus_name(c, bus_id)),
        other => humanize(other.name()),
    }
}

/// A mute action on `name` as people read it: "Mute Mic", "Push to talk on Mic".
fn mute_words(to: MuteTo, name: &str) -> String {
    match to {
        MuteTo::Muted => format!("Mute {name}"),
        MuteTo::Unmuted => format!("Unmute {name}"),
        MuteTo::Toggle => format!("Mute or unmute {name}"),
        MuteTo::PushToTalk => format!("Push to talk on {name}"),
        MuteTo::PushToMute => format!("Push to mute {name}"),
        _ => format!("Mute {name}"),
    }
}

/// A bus as people read it: its name, or its ID while it has none.
fn bus_name(c: &Collection, id: &BusId) -> String {
    c.buses
        .iter()
        .find(|b| &b.bus_id == id)
        .map_or_else(|| id.to_string(), |b| b.name.clone())
}

/// `value`, 0 to 1, as a percent: `0.5` is `50 %`.
fn percent(value: f32) -> String {
    format!("{} %", (value * 100.0).round())
}

/// A command name as words: `scene.set_keyframe` is `Scene set keyframe`.
fn humanize(name: &str) -> String {
    let words = name.replace(['.', '_'], " ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// An output as people read it: its ID and what it is.
pub fn output_name(c: &Collection, id: &OutputId) -> String {
    match c.output(id).map(|o| &o.kind) {
        Some(OutputKind::Rtmp { .. }) => format!("stream {id}"),
        Some(OutputKind::Record { .. }) => format!("recording {id}"),
        Some(OutputKind::VirtualCam) => "the virtual camera".into(),
        Some(OutputKind::Cast { .. }) => format!("cast {id}"),
        _ => id.to_string(),
    }
}

/// A show as people read it: its name, or its ID if it has none.
pub fn show_name(c: &Collection, id: &ShowId) -> String {
    c.shows
        .iter()
        .find(|s| &s.show_id == id)
        .map(|s| s.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| id.to_string())
}

/// A bookmark of `show` in words: its name, or for an unnamed one "Bookmark N", N its
/// place from 1 in show order, the number `show.go_to_number` counts.
fn bookmark_name(show: &jstream_control::protocol::ShowInfo, id: &str) -> Option<String> {
    let b = show.bookmarks.iter().find(|b| b.bookmark_id == id)?;
    if !b.name.is_empty() {
        return Some(b.name.clone());
    }
    let place = show
        .bookmarks
        .iter()
        .filter(|o| (o.at_ms, &o.bookmark_id) < (b.at_ms, &b.bookmark_id))
        .count();
    Some(format!("Bookmark {}", place + 1))
}

/// What separates a show's ID from a bookmark's in a [`Needs::Bookmark`] target.
const BOOKMARK_SEPARATOR: char = '\n';

/// A kind of action a person can bind, as the picker lists it. Each builds one or more
/// actions from what the picker's fields hold ([`Pick::actions`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Every stream output: start them all if any is stopped, else stop them.
    GoLive,
    /// Every recording output, toggled.
    Record,
    /// One output, started or stopped.
    OutputToggle,
    /// One output, started.
    OutputStart,
    /// One output, stopped.
    OutputStop,
    /// A scene to program.
    SceneSwitch,
    /// A scene to preview.
    ScenePreview,
    /// A scene warmed ahead of a switch.
    SceneWarm,
    /// A warmed scene let go of.
    SceneCool,
    /// An item shown or hidden in turn.
    ItemToggle,
    /// An item shown.
    ItemShow,
    /// An item hidden.
    ItemHide,
    /// A channel switched on or off in turn.
    ChannelToggle,
    /// A channel switched on.
    ChannelOn,
    /// A channel switched off.
    ChannelOff,
    /// A channel set to a value, 0 to 100 %.
    ChannelSet,
    /// A channel moved by an amount, −100 to 100 %.
    ChannelNudge,
    /// A sequence played.
    TimelinePlay,
    /// A sequence stopped.
    TimelineStop,
    /// A source restarted: a browser page reloaded, a media file replayed.
    SourceRestart,
    /// The loudness meter restarted.
    ResetLoudness,
    /// A show played from its start.
    ShowPlay,
    /// The running show plays on: from a pausing bookmark, a pause, or to the next one.
    ShowContinue,
    /// The running show held where it is.
    ShowPause,
    /// The running show stopped.
    ShowStop,
    /// The running show back to the pausing bookmark before it.
    ShowBack,
    /// The running show on to the next pausing bookmark.
    ShowSkip,
    /// One bookmark of one show.
    ShowGoTo,
    /// Bookmark 1 to 8 of the running show, by order.
    ShowGoToNumber,
    /// A scene put over program as an overlay, or taken down, in turn.
    OverlayToggle,
    /// A scene put over program as an overlay.
    OverlayShow,
    /// An overlay taken down.
    OverlayHide,
}

/// What a [`Pick`] needs chosen before it can build its action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// Nothing: it acts on the whole show.
    Nothing,
    /// An output.
    Output,
    /// A scene.
    Scene,
    /// An item.
    Item,
    /// A channel.
    Channel,
    /// A channel and a number, in percent.
    ChannelAmount,
    /// A sequence.
    Timeline,
    /// A source.
    Source,
    /// A show.
    Show,
    /// A bookmark of a show.
    Bookmark,
    /// A bookmark number, 1 to 8.
    BookmarkNumber,
}

impl Pick {
    /// Every pick, grouped as the picker lists them.
    pub const ALL: [Pick; 32] = [
        Pick::GoLive,
        Pick::Record,
        Pick::OutputToggle,
        Pick::OutputStart,
        Pick::OutputStop,
        Pick::SceneSwitch,
        Pick::ScenePreview,
        Pick::SceneWarm,
        Pick::SceneCool,
        Pick::ItemToggle,
        Pick::ItemShow,
        Pick::ItemHide,
        Pick::ChannelToggle,
        Pick::ChannelOn,
        Pick::ChannelOff,
        Pick::ChannelSet,
        Pick::ChannelNudge,
        Pick::TimelinePlay,
        Pick::TimelineStop,
        Pick::SourceRestart,
        Pick::ResetLoudness,
        Pick::ShowContinue,
        Pick::ShowPlay,
        Pick::ShowPause,
        Pick::ShowStop,
        Pick::ShowBack,
        Pick::ShowSkip,
        Pick::ShowGoToNumber,
        Pick::ShowGoTo,
        Pick::OverlayToggle,
        Pick::OverlayShow,
        Pick::OverlayHide,
    ];

    /// The group it is listed under.
    pub fn group(self) -> &'static str {
        match self {
            Pick::GoLive
            | Pick::Record
            | Pick::OutputToggle
            | Pick::OutputStart
            | Pick::OutputStop => "Go live and record",
            Pick::SceneSwitch | Pick::ScenePreview | Pick::SceneWarm | Pick::SceneCool => "Scenes",
            Pick::ItemToggle | Pick::ItemShow | Pick::ItemHide => "Items",
            Pick::ChannelToggle
            | Pick::ChannelOn
            | Pick::ChannelOff
            | Pick::ChannelSet
            | Pick::ChannelNudge => "Channels",
            Pick::TimelinePlay | Pick::TimelineStop => "Sequences",
            Pick::SourceRestart | Pick::ResetLoudness => "Sources and audio",
            Pick::ShowPlay
            | Pick::ShowContinue
            | Pick::ShowPause
            | Pick::ShowStop
            | Pick::ShowBack
            | Pick::ShowSkip
            | Pick::ShowGoTo
            | Pick::ShowGoToNumber => "Shows",
            Pick::OverlayToggle | Pick::OverlayShow | Pick::OverlayHide => "Overlays",
        }
    }

    /// Its name in the picker.
    pub fn label(self) -> &'static str {
        match self {
            Pick::GoLive => "Go live / End stream",
            Pick::Record => "Record / Stop recording",
            Pick::OutputToggle => "Start or stop an output",
            Pick::OutputStart => "Start an output",
            Pick::OutputStop => "Stop an output",
            Pick::SceneSwitch => "Switch to a scene",
            Pick::ScenePreview => "Preview a scene",
            Pick::SceneWarm => "Warm a scene",
            Pick::SceneCool => "Stop warming a scene",
            Pick::ItemToggle => "Show or hide an item",
            Pick::ItemShow => "Show an item",
            Pick::ItemHide => "Hide an item",
            Pick::ChannelToggle => "Switch a channel on or off",
            Pick::ChannelOn => "Switch a channel on",
            Pick::ChannelOff => "Switch a channel off",
            Pick::ChannelSet => "Set a channel to a value",
            Pick::ChannelNudge => "Nudge a channel up or down",
            Pick::TimelinePlay => "Play a sequence",
            Pick::TimelineStop => "Stop a sequence",
            Pick::SourceRestart => "Restart a source",
            Pick::ResetLoudness => "Reset the loudness meter",
            Pick::ShowPlay => "Play a show",
            Pick::ShowContinue => "Continue the show",
            Pick::ShowPause => "Pause the show",
            Pick::ShowStop => "Stop the show",
            Pick::ShowBack => "Back to the last bookmark",
            Pick::ShowSkip => "Skip to the next bookmark",
            Pick::ShowGoTo => "Go to a bookmark",
            Pick::ShowGoToNumber => "Go to bookmark 1 to 8",
            Pick::OverlayToggle => "Show or hide an overlay",
            Pick::OverlayShow => "Show an overlay",
            Pick::OverlayHide => "Hide an overlay",
        }
    }

    /// A stable key, for the picker's `<select>` and tests.
    pub fn key(self) -> &'static str {
        match self {
            Pick::GoLive => "go_live",
            Pick::Record => "record",
            Pick::OutputToggle => "output_toggle",
            Pick::OutputStart => "output_start",
            Pick::OutputStop => "output_stop",
            Pick::SceneSwitch => "scene_switch",
            Pick::ScenePreview => "scene_preview",
            Pick::SceneWarm => "scene_warm",
            Pick::SceneCool => "scene_cool",
            Pick::ItemToggle => "item_toggle",
            Pick::ItemShow => "item_show",
            Pick::ItemHide => "item_hide",
            Pick::ChannelToggle => "channel_toggle",
            Pick::ChannelOn => "channel_on",
            Pick::ChannelOff => "channel_off",
            Pick::ChannelSet => "channel_set",
            Pick::ChannelNudge => "channel_nudge",
            Pick::TimelinePlay => "timeline_play",
            Pick::TimelineStop => "timeline_stop",
            Pick::SourceRestart => "source_restart",
            Pick::ResetLoudness => "reset_loudness",
            Pick::ShowPlay => "show_play",
            Pick::ShowContinue => "show_continue",
            Pick::ShowPause => "show_pause",
            Pick::ShowStop => "show_stop",
            Pick::ShowBack => "show_back",
            Pick::ShowSkip => "show_skip",
            Pick::ShowGoTo => "show_go_to",
            Pick::ShowGoToNumber => "show_go_to_number",
            Pick::OverlayToggle => "overlay_toggle",
            Pick::OverlayShow => "overlay_show",
            Pick::OverlayHide => "overlay_hide",
        }
    }

    /// The pick with this key.
    pub fn from_key(key: &str) -> Option<Pick> {
        Pick::ALL.into_iter().find(|p| p.key() == key)
    }

    /// What it needs chosen.
    pub fn needs(self) -> Needs {
        match self {
            Pick::GoLive
            | Pick::Record
            | Pick::ResetLoudness
            | Pick::ShowContinue
            | Pick::ShowPause
            | Pick::ShowStop
            | Pick::ShowBack
            | Pick::ShowSkip => Needs::Nothing,
            Pick::ShowPlay => Needs::Show,
            Pick::ShowGoTo => Needs::Bookmark,
            Pick::ShowGoToNumber => Needs::BookmarkNumber,
            Pick::OverlayToggle | Pick::OverlayShow | Pick::OverlayHide => Needs::Scene,
            Pick::OutputToggle | Pick::OutputStart | Pick::OutputStop => Needs::Output,
            Pick::SceneSwitch | Pick::ScenePreview | Pick::SceneWarm | Pick::SceneCool => {
                Needs::Scene
            }
            Pick::ItemToggle | Pick::ItemShow | Pick::ItemHide => Needs::Item,
            Pick::ChannelToggle | Pick::ChannelOn | Pick::ChannelOff => Needs::Channel,
            Pick::ChannelSet | Pick::ChannelNudge => Needs::ChannelAmount,
            Pick::TimelinePlay | Pick::TimelineStop => Needs::Timeline,
            Pick::SourceRestart => Needs::Source,
        }
    }

    /// The actions it runs with `target` chosen (an output, scene, item, channel,
    /// sequence or source ID, as [`Pick::needs`] says) and `amount` in percent, against
    /// `c`. Empty when something it needs is missing: no target, or, for Go live and
    /// Record, no output of that kind.
    pub fn actions(self, c: &Collection, target: &str, amount: f64) -> Vec<Action> {
        let one = |action: Action| vec![action];
        let target_ok = !target.is_empty();
        if self.needs() != Needs::Nothing && !target_ok {
            return Vec::new();
        }
        let channel_id = || target.to_owned();
        let fraction = |percent: f64| Finite32::new((percent / 100.0) as f32);
        match self {
            Pick::GoLive => toggles(c, |kind| matches!(kind, OutputKind::Rtmp { .. })),
            Pick::Record => toggles(c, |kind| matches!(kind, OutputKind::Record { .. })),
            Pick::OutputToggle => one(Action::OutputToggle {
                output_id: OutputId::new(target),
            }),
            Pick::OutputStart => one(Action::OutputStart {
                output_id: OutputId::new(target),
            }),
            Pick::OutputStop => one(Action::OutputStop {
                output_id: OutputId::new(target),
            }),
            Pick::SceneSwitch => one(crate::hotkeys::switch_to(&SceneId::new(target))),
            Pick::ScenePreview => one(Action::StudioSetPreview {
                scene_id: SceneId::new(target),
            }),
            Pick::SceneWarm => one(Action::SceneWarm {
                scene_id: SceneId::new(target),
            }),
            Pick::SceneCool => one(Action::SceneCool {
                scene_id: SceneId::new(target),
            }),
            Pick::ItemToggle => one(Action::ItemToggle {
                item_id: ItemId::new(target),
                scene_id: None,
            }),
            Pick::ItemShow => one(Action::ItemShow {
                item_id: ItemId::new(target),
                scene_id: None,
            }),
            Pick::ItemHide => one(Action::ItemHide {
                item_id: ItemId::new(target),
                scene_id: None,
            }),
            Pick::ChannelToggle | Pick::ChannelOn | Pick::ChannelOff => {
                one(Action::ChannelSwitch {
                    channel_id: channel_id(),
                    to: match self {
                        Pick::ChannelOn => ChannelSwitch::On,
                        Pick::ChannelOff => ChannelSwitch::Off,
                        _ => ChannelSwitch::Toggle,
                    },
                })
            }
            Pick::ChannelSet => fraction(amount.clamp(0.0, 100.0))
                .map(|value| {
                    one(Action::ChannelSetValue {
                        channel_id: channel_id(),
                        value,
                        fade_ms: None,
                    })
                })
                .unwrap_or_default(),
            Pick::ChannelNudge => fraction(amount.clamp(-100.0, 100.0))
                .filter(|by| by.get() != 0.0)
                .map(|by| {
                    one(Action::ChannelNudge {
                        channel_id: channel_id(),
                        by,
                        fade_ms: None,
                    })
                })
                .unwrap_or_default(),
            Pick::TimelinePlay => one(Action::TimelinePlay {
                timeline_id: TimelineId::new(target),
                delay_ms: None,
            }),
            Pick::TimelineStop => one(Action::TimelineStop {
                timeline_id: TimelineId::new(target),
            }),
            Pick::SourceRestart => one(Action::SourceRestart {
                source_id: SourceId::new(target),
            }),
            Pick::ResetLoudness => one(Action::AudioResetLoudness {}),
            Pick::ShowPlay => one(Action::ShowPlay {
                show_id: ShowId::new(target),
                bookmark_id: None,
                rehearse: false,
            }),
            Pick::ShowContinue => one(Action::ShowContinue),
            Pick::ShowPause => one(Action::ShowPause),
            Pick::ShowStop => one(Action::ShowStop),
            Pick::ShowBack => one(Action::ShowBack),
            Pick::ShowSkip => one(Action::ShowSkip),
            Pick::ShowGoTo => match target.split_once(BOOKMARK_SEPARATOR) {
                Some((show_id, bookmark_id)) if !bookmark_id.is_empty() => one(Action::ShowGoTo {
                    show_id: ShowId::new(show_id),
                    bookmark_id: bookmark_id.to_owned(),
                }),
                _ => Vec::new(),
            },
            Pick::ShowGoToNumber => match target.parse::<u8>() {
                Ok(number @ 1..=8) => one(Action::ShowGoToNumber { number }),
                _ => Vec::new(),
            },
            Pick::OverlayToggle => one(Action::OverlayToggle {
                scene_id: SceneId::new(target),
            }),
            Pick::OverlayShow => one(Action::OverlayShow {
                scene_id: SceneId::new(target),
            }),
            Pick::OverlayHide => one(Action::OverlayHide {
                scene_id: SceneId::new(target),
            }),
        }
    }
}

/// `output.toggle` of every output whose kind `kind` picks, in ID order.
fn toggles(c: &Collection, kind: impl Fn(&OutputKind) -> bool) -> Vec<Action> {
    c.outputs
        .iter()
        .filter(|o| kind(&o.kind))
        .map(|o| Action::OutputToggle {
            output_id: o.output_id.clone(),
        })
        .collect()
}

/// The choices for a pick's target in `c`: each as its ID and how people read it, in
/// the collection's order.
pub fn targets(c: &Collection, needs: Needs) -> Vec<(String, String)> {
    match needs {
        Needs::Nothing => Vec::new(),
        Needs::Output => c
            .outputs
            .iter()
            .map(|o| (o.output_id.to_string(), output_name(c, &o.output_id)))
            .collect(),
        Needs::Scene => c
            .listed_scenes()
            .map(|s| (s.scene_id.to_string(), s.name.clone()))
            .collect(),
        Needs::Item => c
            .listed_scenes()
            .flat_map(|scene| {
                scene.items.iter().map(move |item| {
                    (
                        item.item_id.to_string(),
                        format!("{} › {}", scene.name, c.source_name(&item.source_id)),
                    )
                })
            })
            .collect(),
        Needs::Channel | Needs::ChannelAmount => c
            .channels
            .iter()
            .map(|ch| (ch.channel_id.clone(), c.channel_name(&ch.channel_id)))
            .collect(),
        Needs::Timeline => c
            .scenes
            .iter()
            .flat_map(|scene| {
                scene.timelines.iter().map(move |t| {
                    let name = if t.name.is_empty() {
                        t.timeline_id.to_string()
                    } else {
                        t.name.clone()
                    };
                    (
                        t.timeline_id.to_string(),
                        format!("{} › {name}", scene.name),
                    )
                })
            })
            .collect(),
        Needs::Source => c
            .sources
            .iter()
            .map(|s| (s.source_id.to_string(), s.name.clone()))
            .collect(),
        Needs::Show => c
            .shows
            .iter()
            .map(|s| (s.show_id.to_string(), show_name(c, &s.show_id)))
            .collect(),
        Needs::Bookmark => c
            .shows
            .iter()
            .flat_map(|show| {
                show.bookmarks.iter().map(move |b| {
                    let name = bookmark_name(show, &b.bookmark_id)
                        .unwrap_or_else(|| b.bookmark_id.clone());
                    (
                        format!("{}{BOOKMARK_SEPARATOR}{}", show.show_id, b.bookmark_id),
                        format!("{} › {name}", show_name(c, &show.show_id)),
                    )
                })
            })
            .collect(),
        Needs::BookmarkNumber => (1..=8)
            .map(|n| (n.to_string(), format!("Bookmark {n}")))
            .collect(),
    }
}

/// The edits that add `actions` to `when`, leaving out any it runs already, so adding
/// the same thing twice changes nothing rather than failing.
pub fn add_edits(c: &Collection, when: &When, actions: Vec<Action>) -> Vec<Edit> {
    let has = match when {
        When::Key(chord) => c.hotkey_actions(chord),
        When::Midi(trigger) => c.trigger_actions(trigger),
    };
    let mut seen = has;
    let mut edits = Vec::new();
    for action in actions {
        if !seen.contains(&action) {
            seen.push(action.clone());
            edits.push(when.bind(action));
        }
    }
    edits
}

/// What `when` runs already, as a note for a person about to bind it: "Runs: Switch to
/// Intro, Start or stop stream yt", or `None` when it runs nothing.
pub fn in_use(c: &Collection, when: &When) -> Option<String> {
    let does = match when {
        When::Key(chord) => c.hotkey_actions(chord),
        When::Midi(trigger) => c.trigger_actions(trigger),
    };
    (!does.is_empty()).then(|| {
        format!(
            "Runs: {}",
            does.iter()
                .map(|a| describe(a, c))
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// The MIDI trigger a person typed: `kind` is `note`, `cc` or `program`, `number` 0 to
/// 127, `channel` 1 to 16 or 0 for any, and `input` blank for any. `None` when it isn't
/// a valid trigger.
pub fn midi_trigger(kind: &str, number: u32, channel: u32, input: &str) -> Option<Trigger> {
    let number = u8::try_from(number).ok().filter(|n| *n <= 127)?;
    let channel = match channel {
        0 => None,
        c => Some(u8::try_from(c).ok().filter(|c| (1..=16).contains(c))?),
    };
    let input = Some(input.trim().to_owned()).filter(|i| !i.is_empty());
    let trigger = match kind {
        "note" => Trigger::MidiNote {
            note: number,
            channel,
            input,
        },
        "cc" => Trigger::MidiCc {
            controller: number,
            channel,
            input,
        },
        "program" => Trigger::MidiProgram {
            program: number,
            channel,
            input,
        },
        _ => return None,
    };
    trigger.problem().is_none().then_some(trigger)
}

/// A ready-made live-data trigger: what Bitwig's JTunnel sender streams, so
/// a person picks "a scene launched" rather than typing its key and field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataPreset {
    /// A scene selected in Bitwig's grid: `grid`, `selectedScene`, equal to a number.
    SceneSelected,
    /// A scene launched on any track: `track/*`, `playing`, equal to the scene's index.
    SceneLaunched,
    /// A JTunnel Mod at or above a level: `params`, `values.<n - 1>`, rising to 0.5.
    ModAbove,
    /// Any key and field, typed.
    Custom,
}

impl DataPreset {
    /// Every preset, as the form lists them.
    pub const ALL: [DataPreset; 4] = [
        DataPreset::SceneSelected,
        DataPreset::SceneLaunched,
        DataPreset::ModAbove,
        DataPreset::Custom,
    ];

    /// Its name in the form's list.
    pub fn label(self) -> &'static str {
        match self {
            DataPreset::SceneSelected => "Bitwig: a scene selected",
            DataPreset::SceneLaunched => "Bitwig: a scene launched on any track",
            DataPreset::ModAbove => "A Mod rising to a level",
            DataPreset::Custom => "Any key and field",
        }
    }

    /// Its value in the form's `<select>`.
    pub fn id(self) -> &'static str {
        match self {
            DataPreset::SceneSelected => "scene_selected",
            DataPreset::SceneLaunched => "scene_launched",
            DataPreset::ModAbove => "mod_above",
            DataPreset::Custom => "custom",
        }
    }

    /// The preset a `<select>` value names, or `None`.
    pub fn from_id(id: &str) -> Option<DataPreset> {
        DataPreset::ALL.into_iter().find(|p| p.id() == id)
    }

    /// What it fills in: the key, the field, the condition (`equals`, `changes`,
    /// `rises` or `falls`) and the value or level. A Mod preset reads Mod 1 until the
    /// person picks another.
    pub fn fill(self) -> DataForm {
        let form = |key: &str, field: &str, on: &str, value: &str| DataForm {
            key: key.into(),
            field: field.into(),
            on: on.into(),
            value: value.into(),
        };
        match self {
            DataPreset::SceneSelected => form("grid", "selectedScene", "equals", "0"),
            DataPreset::SceneLaunched => form("track/*", "playing", "equals", "0"),
            DataPreset::ModAbove => form("params", "values.0", "rises", "0.5"),
            DataPreset::Custom => form("", "", "changes", ""),
        }
    }

    /// What the value means for it, under the form.
    pub fn hint(self) -> &'static str {
        match self {
            DataPreset::SceneSelected => {
                "Value: the scene's number as Bitwig sends it, counted from 0."
            }
            DataPreset::SceneLaunched => {
                "Value: the scene's number, counted from 0. Any track launching it fires."
            }
            DataPreset::ModAbove => {
                "Fires when the Mod reaches the level and lets go below it, so a Mod held up works as a held button."
            }
            DataPreset::Custom => {
                "Key: the message's key, where a * segment matches any one segment (track/*). Field: a dotted path into it, or blank for the whole message."
            }
        }
    }
}

/// The text of the live-data trigger form, as typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataForm {
    /// The message's key: `grid`, `track/*`, `params`.
    pub key: String,
    /// A dotted path into the message, or blank for all of it.
    pub field: String,
    /// `equals`, `changes`, `rises` or `falls`.
    pub on: String,
    /// What it equals, or the level it rises to or falls below; unused for `changes`.
    pub value: String,
}

/// The Mod (1 to 32) a `params` field `values.<n - 1>` reads, or `None`.
pub fn data_mod(form: &DataForm) -> Option<u8> {
    if form.key != "params" {
        return None;
    }
    let n: u8 = form.field.strip_prefix("values.")?.parse().ok()?;
    (n < crate::panels::data_read::MOD_SLOTS).then_some(n + 1)
}

/// Sets when the data trigger in `form` fires. A level (Rises to, Falls below) is a
/// number field, so a value that isn't a finite number, such as Equals' text or a
/// preset's empty value, becomes 0: what the field shows is what goes out.
pub fn fires_when(form: &mut DataForm, on: String) {
    let level = matches!(on.as_str(), "rises" | "falls");
    let finite = form.value.trim().parse::<f32>().is_ok_and(f32::is_finite);
    if level && !finite {
        form.value = "0".into();
    }
    form.on = on;
}

/// The live-data trigger a person filled in, from `input` (blank for any sender), or why
/// it isn't one, as the engine would say it.
pub fn data_trigger(input: &str, form: &DataForm) -> Result<Trigger, String> {
    use jstream_control::protocol::{DataOn, Finite32};
    let level = || {
        form.value
            .trim()
            .parse::<f32>()
            .ok()
            .and_then(Finite32::new)
            .ok_or_else(|| "The level must be a number.".to_owned())
    };
    let on = match form.on.as_str() {
        "equals" => DataOn::Equals {
            value: form.value.trim().to_owned(),
        },
        "changes" => DataOn::Changes,
        "rises" => DataOn::Rises { level: level()? },
        "falls" => DataOn::Falls { level: level()? },
        _ => return Err("Pick when it fires.".into()),
    };
    let trigger = Trigger::Data {
        input: Some(input.trim().to_owned()).filter(|i| !i.is_empty()),
        key: form.key.trim().to_owned(),
        field: form.field.trim().to_owned(),
        on,
    };
    match trigger.problem() {
        Some((field, why)) => {
            let name = match field {
                "input" => "The sender",
                "key" => "The key",
                "field" => "The field",
                _ => "The value",
            };
            Err(format!("{name}: {why}."))
        }
        None => Ok(trigger),
    }
}

/// The audio trigger form, as filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioForm {
    /// What it hears, as Hears offers it ([`crate::panels::audio_read::heard_options`]):
    /// `""` for the program mix, a bus's ID, or `source:` and a source's ID.
    pub heard: String,
    /// What it follows: level, peak, beat or a band.
    pub measure: MotionMeasure,
    /// A band's lowest and highest frequency, in hertz.
    pub band: (u16, u16),
    /// Whether it fires rising to the level, rather than falling below it.
    pub rises: bool,
    /// The level it crosses, in dBFS.
    pub level_db: f64,
}

impl Default for AudioForm {
    /// The program mix's level rising to -24 dBFS, a kick drum's band ready if picked.
    fn default() -> Self {
        AudioForm {
            heard: String::new(),
            measure: MotionMeasure::Level,
            band: (40, 120),
            rises: true,
            level_db: -24.0,
        }
    }
}

/// The audio trigger a person filled in, or why it isn't one, as the engine would say it.
pub fn audio_trigger(form: &AudioForm) -> Result<Trigger, String> {
    use jstream_control::protocol::DataOn;
    let level = Finite32::new(form.level_db as f32)
        .ok_or_else(|| "The level must be a number.".to_owned())?;
    let (audio, audio_source) = match form.heard.strip_prefix("source:") {
        Some(source) => (None, Some(SourceId::new(source))),
        None if form.heard.is_empty() => (None, None),
        None => (Some(BusId::new(&form.heard)), None),
    };
    let band = form.measure == MotionMeasure::Band;
    let trigger = Trigger::Audio {
        audio,
        audio_source,
        measure: form.measure,
        low_hz: band.then_some(form.band.0),
        high_hz: band.then_some(form.band.1),
        on: if form.rises {
            DataOn::Rises { level }
        } else {
            DataOn::Falls { level }
        },
    };
    match trigger.problem() {
        Some((field, why)) => {
            let name = match field {
                "low_hz" => "The band's lowest frequency",
                "high_hz" => "The band's highest frequency",
                "on.level" => "The level",
                _ => "The trigger",
            };
            Err(format!("{name}: {why}."))
        }
        None => Ok(trigger),
    }
}

/// `when` as people read it, naming the bus or source an audio trigger hears from `c`.
pub fn when_label(c: &Collection, when: &When) -> String {
    match when {
        When::Midi(trigger) => audio_label(c, trigger).unwrap_or_else(|| when.label()),
        When::Key(_) => when.label(),
    }
}

/// An audio trigger as people read it: "Music · Level rising to -12 dBFS", with the
/// bus's or the source's name from `c`.
pub fn audio_label(c: &Collection, trigger: &Trigger) -> Option<String> {
    let Trigger::Audio {
        audio,
        audio_source,
        measure,
        low_hz,
        high_hz,
        on,
    } = trigger
    else {
        return None;
    };
    let heard = crate::panels::audio_read::heard_name(
        c,
        &jstream_control::protocol::MotionKind::Audio {
            audio: audio.clone(),
            audio_source: audio_source.clone(),
            measure: *measure,
            low_hz: None,
            high_hz: None,
            floor_db: jstream_control::protocol::Finite32::ZERO,
            ceiling_db: jstream_control::protocol::Finite32::ZERO,
            attack_ms: 0,
            release_ms: 0,
            curve: jstream_control::protocol::MotionCurve::Linear,
            from: jstream_control::protocol::Finite32::ZERO,
            to: jstream_control::protocol::Finite32::ONE,
        },
    );
    let follows = match (measure, low_hz, high_hz) {
        (MotionMeasure::Band, Some(low), Some(high)) => format!("Band {low}–{high} Hz"),
        _ => crate::panels::motion::MEASURES
            .iter()
            .find(|(m, _)| m == measure)
            .map_or("Level", |(_, name)| *name)
            .to_owned(),
    };
    let crossing = match on {
        jstream_control::protocol::DataOn::Rises { level } => {
            format!("rising to {} dBFS", level.get())
        }
        jstream_control::protocol::DataOn::Falls { level } => {
            format!("falling below {} dBFS", level.get())
        }
        _ => String::new(),
    };
    Some(format!("{heard} · {follows} {crossing}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_trigger_is_filled_from_a_preset_and_checked() {
        use jstream_control::protocol::{DataOn, Finite32};
        let mut form = DataPreset::SceneLaunched.fill();
        form.value = " 3 ".into();
        assert_eq!(
            data_trigger(" Bitwig ", &form),
            Ok(Trigger::Data {
                input: Some("Bitwig".into()),
                key: "track/*".into(),
                field: "playing".into(),
                on: DataOn::Equals { value: "3".into() },
            })
        );
        let mut mod_form = DataPreset::ModAbove.fill();
        assert_eq!(data_mod(&mod_form), Some(1));
        mod_form.field = "values.19".into();
        assert_eq!(data_mod(&mod_form), Some(20));
        assert_eq!(
            data_trigger("", &mod_form),
            Ok(Trigger::Data {
                input: None,
                key: "params".into(),
                field: "values.19".into(),
                on: DataOn::Rises {
                    level: Finite32::new(0.5).expect("finite")
                },
            })
        );
        mod_form.value = "half".into();
        assert_eq!(
            data_trigger("", &mod_form),
            Err("The level must be a number.".into())
        );
        // A level takes a number: switching to one from text or nothing starts it at 0,
        // and a number already there stays.
        let mut level = DataPreset::Custom.fill();
        level.key = "transport".into();
        fires_when(&mut level, "rises".into());
        assert_eq!(level.value, "0");
        assert!(data_trigger("", &level).is_ok());
        level.value = "half".into();
        fires_when(&mut level, "falls".into());
        assert_eq!(level.value, "0");
        level.value = "0.25".into();
        fires_when(&mut level, "rises".into());
        assert_eq!(level.value, "0.25");
        fires_when(&mut level, "equals".into());
        assert_eq!(
            (level.on.as_str(), level.value.as_str()),
            ("equals", "0.25")
        );
        let mut custom = DataPreset::Custom.fill();
        assert!(data_trigger("", &custom).is_err(), "a key is needed");
        custom.key = "track/a*".into();
        assert_eq!(
            data_trigger("", &custom),
            Err("The key: a `*` must be a whole segment: `track/*`.".into())
        );
        custom.key = "transport".into();
        custom.field = "playing".into();
        assert!(data_trigger("", &custom).is_ok());
        for preset in DataPreset::ALL {
            assert_eq!(DataPreset::from_id(preset.id()), Some(preset));
        }
    }
    use jstream_control::protocol::{Binding, HotkeyBinding, OutputInfo, RtmpTarget};

    fn output(id: &str, kind: OutputKind) -> OutputInfo {
        serde_json::from_value(serde_json::json!({
            "output_id": id,
            "kind": serde_json::to_value(kind).expect("kind"),
        }))
        .expect("output")
    }

    fn rtmp() -> OutputKind {
        OutputKind::Rtmp {
            target: RtmpTarget::Generic {
                url: "rtmp://a.example/live".into(),
            },
        }
    }

    fn pad() -> Trigger {
        Trigger::MidiNote {
            note: 36,
            channel: Some(10),
            input: Some("Pads".into()),
        }
    }

    fn collection() -> Collection {
        let toggle = |id: &str| Action::OutputToggle {
            output_id: OutputId::new(id),
        };
        Collection {
            outputs: vec![output("yt", rtmp()), output("tw", rtmp())],
            hotkeys: vec![
                HotkeyBinding::new(Chord::new("F1"), &toggle("yt")),
                HotkeyBinding::new(Chord::new("F1"), &toggle("tw")),
                HotkeyBinding::new(Chord::new("F2"), &Action::AudioResetLoudness {}),
            ],
            bindings: vec![Binding::new(pad(), &toggle("yt"))],
            ..Collection::default()
        }
    }

    #[test]
    fn rows_group_every_action_of_a_trigger_in_order() {
        let c = collection();
        let rows = rows(&c);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].when, When::Key(Chord::new("F1")));
        assert_eq!(rows[0].does.len(), 2);
        assert_eq!(rows[2].when, When::Midi(pad()));
        assert_eq!(describe(&rows[0].does[1], &c), "Start or stop stream tw");
    }

    #[test]
    fn go_live_toggles_every_stream_output() {
        let c = collection();
        assert_eq!(
            Pick::GoLive.actions(&c, "", 0.0),
            vec![
                Action::OutputToggle {
                    output_id: OutputId::new("yt")
                },
                Action::OutputToggle {
                    output_id: OutputId::new("tw")
                },
            ]
        );
        // No recording output: Record has nothing to run.
        assert!(Pick::Record.actions(&c, "", 0.0).is_empty());
        // A pick that needs a target builds nothing without one.
        assert!(Pick::SceneSwitch.actions(&c, "", 0.0).is_empty());
    }

    #[test]
    fn channel_picks_take_percent() {
        let c = collection();
        assert_eq!(
            Pick::ChannelSet.actions(&c, "fog", 50.0),
            vec![Action::ChannelSetValue {
                channel_id: "fog".into(),
                value: Finite32::new(0.5).expect("finite"),
                fade_ms: None,
            }]
        );
        assert!(Pick::ChannelNudge.actions(&c, "fog", 0.0).is_empty());
        assert_eq!(
            describe(&Pick::ChannelNudge.actions(&c, "fog", -10.0)[0], &c),
            "Nudge fog by -10 %"
        );
    }

    #[test]
    fn a_mute_reads_as_what_it_does() {
        let c = collection();
        let mic = |to| Action::SourceMute {
            source_id: SourceId::new("mic"),
            to,
        };
        assert_eq!(
            describe(&mic(MuteTo::PushToTalk), &c),
            "Push to talk on mic"
        );
        assert_eq!(describe(&mic(MuteTo::Toggle), &c), "Mute or unmute mic");
        assert_eq!(
            describe(
                &Action::BusMute {
                    bus_id: BusId::master(),
                    to: MuteTo::PushToMute,
                },
                &c
            ),
            "Push to mute master"
        );
    }

    #[test]
    fn adding_leaves_out_what_a_trigger_runs_already() {
        let c = collection();
        let f1 = When::Key(Chord::new("F1"));
        let edits = add_edits(&c, &f1, Pick::GoLive.actions(&c, "", 0.0));
        assert!(edits.is_empty());
        let edits = add_edits(&c, &f1, vec![Action::AudioResetLoudness {}]);
        assert_eq!(
            edits,
            vec![Edit::HotkeySet {
                chord: Chord::new("F1"),
                action: Action::AudioResetLoudness {}
            }]
        );
        assert_eq!(
            in_use(&c, &f1).as_deref(),
            Some("Runs: Start or stop stream yt, Start or stop stream tw")
        );
        assert_eq!(in_use(&c, &When::Key(Chord::new("F9"))), None);
    }

    #[test]
    fn an_audio_trigger_is_filled_in_and_named_by_what_it_hears() {
        let c = collection();
        let loud = audio_trigger(&AudioForm::default()).expect("a trigger");
        assert_eq!(
            audio_label(&c, &loud).as_deref(),
            Some("Program mix · Level rising to -24 dBFS")
        );
        let kick = audio_trigger(&AudioForm {
            heard: "source:mic".into(),
            measure: MotionMeasure::Band,
            rises: false,
            level_db: -40.0,
            ..AudioForm::default()
        })
        .expect("a trigger");
        let Trigger::Audio {
            audio_source,
            low_hz,
            high_hz,
            ..
        } = &kick
        else {
            panic!("an audio trigger");
        };
        assert_eq!(
            (audio_source.clone(), *low_hz, *high_hz),
            (Some(SourceId::new("mic")), Some(40), Some(120))
        );
        assert!(
            audio_label(&c, &kick)
                .is_some_and(|l| l.ends_with("Band 40–120 Hz falling below -40 dBFS"))
        );
        assert_eq!(
            audio_trigger(&AudioForm {
                level_db: 6.0,
                ..AudioForm::default()
            }),
            Err("The level: must be -90 to 0 dBFS.".into())
        );
        assert_eq!(
            audio_trigger(&AudioForm {
                measure: MotionMeasure::Band,
                band: (500, 100),
                ..AudioForm::default()
            }),
            Err("The band's highest frequency: must be above `low_hz` and at most 20000.".into())
        );
        assert_eq!(audio_label(&c, &pad()), None);
        assert_eq!(when_label(&c, &When::Midi(pad())), "Note 36 · ch 10 · Pads");
    }

    #[test]
    fn midi_triggers_read_and_parse() {
        assert_eq!(midi_label(&pad()), "Note 36 · ch 10 · Pads");
        assert_eq!(
            midi_trigger("cc", 64, 0, " "),
            Some(Trigger::MidiCc {
                controller: 64,
                channel: None,
                input: None
            })
        );
        assert_eq!(midi_trigger("note", 128, 0, ""), None);
        assert_eq!(midi_trigger("note", 1, 17, ""), None);
        assert_eq!(midi_trigger("pitch", 1, 1, ""), None);
    }

    #[test]
    fn every_pick_has_a_unique_key_and_round_trips() {
        for pick in Pick::ALL {
            assert_eq!(Pick::from_key(pick.key()), Some(pick));
        }
    }

    /// A collection with one show, "Evening", holding two bookmarks.
    fn with_show() -> Collection {
        let mut show = jstream_control::protocol::ShowInfo::new("evening");
        show.name = "Evening".into();
        let bookmark = |id: &str, name: &str, at_ms: u32| jstream_control::protocol::ShowBookmark {
            bookmark_id: id.into(),
            name: name.into(),
            at_ms,
            pausing: true,
            preset_id: None,
            continue_after_ms: None,
            note: String::new(),
        };
        show.bookmarks = vec![bookmark("intro", "Intro", 0), bookmark("b2", "", 5000)];
        Collection {
            shows: vec![show],
            ..Collection::default()
        }
    }

    #[test]
    fn show_picks_build_the_show_actions() {
        let c = with_show();
        assert_eq!(
            Pick::ShowContinue.actions(&c, "", 0.0),
            vec![Action::ShowContinue]
        );
        assert_eq!(
            Pick::ShowPlay.actions(&c, "evening", 0.0),
            vec![Action::ShowPlay {
                show_id: ShowId::new("evening"),
                bookmark_id: None,
                rehearse: false,
            }]
        );
        // A bookmark is picked as its show and its ID together.
        let targets = targets(&c, Needs::Bookmark);
        assert_eq!(
            targets
                .iter()
                .map(|(_, label)| label.as_str())
                .collect::<Vec<_>>(),
            ["Evening › Intro", "Evening › Bookmark 2"]
        );
        let go_to = Pick::ShowGoTo.actions(&c, &targets[1].0, 0.0);
        assert_eq!(
            go_to,
            vec![Action::ShowGoTo {
                show_id: ShowId::new("evening"),
                bookmark_id: "b2".into(),
            }]
        );
        assert_eq!(describe(&go_to[0], &c), "Go to Bookmark 2 in Evening");
        assert!(Pick::ShowGoTo.actions(&c, "evening", 0.0).is_empty());
        // Bookmark 1 to 8, by order.
        assert_eq!(targets_len(&c, Needs::BookmarkNumber), 8);
        assert_eq!(
            Pick::ShowGoToNumber.actions(&c, "3", 0.0),
            vec![Action::ShowGoToNumber { number: 3 }]
        );
        assert!(Pick::ShowGoToNumber.actions(&c, "9", 0.0).is_empty());
        assert_eq!(
            describe(&Action::ShowGoToNumber { number: 3 }, &c),
            "Go to bookmark 3"
        );
        assert_eq!(
            Pick::OverlayToggle.actions(&c, "logo", 0.0),
            vec![Action::OverlayToggle {
                scene_id: SceneId::new("logo")
            }]
        );
    }

    fn targets_len(c: &Collection, needs: Needs) -> usize {
        targets(c, needs).len()
    }

    #[test]
    fn filtering_matches_the_trigger_or_what_it_runs() {
        let c = collection();
        let all = rows(&c);
        assert_eq!(filtered(all.clone(), &c, "loudness").len(), 1);
        assert_eq!(filtered(all.clone(), &c, "note 36").len(), 1);
        assert_eq!(filtered(all, &c, "").len(), 3);
    }
}
