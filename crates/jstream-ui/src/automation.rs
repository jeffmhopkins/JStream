//! Every saved thing that changes what a collection shows while it runs, with nobody
//! touching the app: an item's or a camera's motion of any kind (a wiggle, an
//! oscillator, a drift, a shake, audio, MIDI, DAW data, a channel), a value binding, a
//! channel's inputs, a key, MIDI or DAW-data trigger, a sequence (its starts, lanes and
//! cues), a camera that follows the pointer, a scene's PTZ shots and a browser page's
//! live-data grant. The Automation tab lists them all, the Inspector lists what drives
//! the selected item or scene, and the Sources panel badges each item something drives,
//! so nothing a collection holds moves a picture without the app showing it.
//!
//! It is pure: it reads a [`Collection`] and gives back [`Driver`] rows, so it is tested
//! natively. The edits that switch a row off or remove it are
//! [`crate::mapping_index`]'s, for the rows it holds too.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#mappings

use crate::bindings::{self, When};
use crate::mapping_index::Holder;
use crate::store::Collection;
use jstream_control::protocol::{
    Action, CameraMotionModifier, FilterOwner, ItemId, MotionClock, MotionKind, MotionModifier,
    MotionProperty, SceneId, SourceId, SourceKind, TimelineId, ValueTarget,
};

/// Where a driver is held, so the app can open it where it is edited.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// One of an item's motion modifiers, in the scene whose placement holds it.
    ItemMotion {
        /// The scene.
        scene_id: SceneId,
        /// The item.
        item_id: ItemId,
        /// The modifier.
        modifier_id: String,
    },
    /// One of a scene's camera motion modifiers.
    CameraMotion {
        /// The scene.
        scene_id: SceneId,
        /// The modifier.
        modifier_id: String,
    },
    /// A scene's camera following the pointer over one of its items.
    CameraFollow {
        /// The scene.
        scene_id: SceneId,
        /// The item whose follow-pointer effect it reads.
        item_id: ItemId,
    },
    /// A value binding.
    Binding {
        /// The binding.
        binding_id: String,
    },
    /// One of a channel's inputs.
    ChannelInput {
        /// The channel.
        channel_id: String,
        /// The input's index.
        index: usize,
    },
    /// A key, MIDI or DAW-data trigger and every action it runs.
    Trigger(When),
    /// A sequence: what starts and stops it, what its lanes set and what its cues do.
    Sequence {
        /// The scene that holds it.
        scene_id: SceneId,
        /// The sequence.
        timeline_id: TimelineId,
    },
    /// A scene's PTZ shots, sent when it goes on program.
    PtzShots {
        /// The scene.
        scene_id: SceneId,
    },
    /// A browser source's page, granted live data (ADR-0124).
    PageApi {
        /// The source.
        source_id: SourceId,
    },
}

impl Origin {
    /// Where [`crate::mapping_index`] holds it, for the four kinds whose rows switch off
    /// and remove there.
    pub fn holder(&self) -> Option<Holder> {
        Some(match self {
            Origin::ItemMotion {
                scene_id,
                item_id,
                modifier_id,
            } => Holder::ItemMotion {
                scene_id: scene_id.clone(),
                item_id: item_id.clone(),
                modifier_id: modifier_id.clone(),
            },
            Origin::CameraMotion {
                scene_id,
                modifier_id,
            } => Holder::CameraMotion {
                scene_id: scene_id.clone(),
                modifier_id: modifier_id.clone(),
            },
            Origin::Binding { binding_id } => Holder::Binding {
                binding_id: binding_id.clone(),
            },
            Origin::ChannelInput { channel_id, index } => Holder::ChannelInput {
                channel_id: channel_id.clone(),
                index: *index,
            },
            _ => return None,
        })
    }

    /// What kind of driver it is, as the list's tag says it.
    pub fn tag(&self) -> &'static str {
        match self {
            Origin::ItemMotion { .. } => "Motion",
            Origin::CameraMotion { .. } | Origin::CameraFollow { .. } => "Camera",
            Origin::Binding { .. } => "Mapping",
            Origin::ChannelInput { .. } => "Channel",
            Origin::Trigger(When::Key(_)) => "Key",
            Origin::Trigger(When::Midi(_)) => "Trigger",
            Origin::Sequence { .. } => "Sequence",
            Origin::PtzShots { .. } => "PTZ",
            Origin::PageApi { .. } => "Page",
        }
    }
}

/// One driver: what it changes, what drives it, whether it is on, and what it reaches.
#[derive(Clone, Debug, PartialEq)]
pub struct Driver {
    /// Where it is held.
    pub origin: Origin,
    /// What it changes: "Cabin light · Opacity", "Mic · volume".
    pub what: String,
    /// What drives it: "Data transport · playing", "Wiggle", "Ctrl+1".
    pub by: String,
    /// Whether it is on, for a driver with a switch; `None` for one without.
    pub enabled: Option<bool>,
    /// The scenes whose picture or sound it changes: an item's scene, every scene that
    /// places a source it drives. Empty for one that reaches no scene (a bus fader).
    pub scenes: Vec<SceneId>,
    /// The items it changes.
    pub items: Vec<ItemId>,
    /// The sources it changes, which every item placing them shows.
    pub sources: Vec<SourceId>,
}

impl Driver {
    /// The row as one line: "Cabin light · Opacity ← Data transport · playing", with
    /// "(off)" after a switched-off one.
    pub fn line(&self) -> String {
        let off = if self.enabled == Some(false) {
            " (off)"
        } else {
            ""
        };
        format!("{} ← {}{off}", self.what, self.by)
    }

    /// Whether it changes `item_id`, which places `source_id`.
    pub fn reaches_item(&self, item_id: &ItemId, source_id: &SourceId) -> bool {
        self.items.contains(item_id) || self.sources.contains(source_id)
    }
}

/// `list` with each value once, in first-seen order.
fn unique<T: PartialEq>(list: &mut Vec<T>) {
    let mut kept: Vec<T> = Vec::with_capacity(list.len());
    for v in list.drain(..) {
        if !kept.contains(&v) {
            kept.push(v);
        }
    }
    *list = kept;
}

/// How a motion kind drives, in words: "Wiggle", "Oscillate · sine", "Audio · Program
/// mix · Level", "MIDI CC 7 · any channel", "Data transport · playing", a channel's name.
pub fn kind_text(collection: &Collection, kind: &MotionKind) -> String {
    match kind {
        MotionKind::Midi { .. }
        | MotionKind::Data { .. }
        | MotionKind::Audio { .. }
        | MotionKind::Channel { .. } => crate::panels::channels::input_name(collection, kind),
        other => crate::panels::motion::kind_name(other).to_owned(),
    }
}

/// `by` with the clock a modifier keeps, when it isn't the engine's, and the channel
/// that scales it, when one does.
fn with_clock_and_amount(
    collection: &Collection,
    by: String,
    clock: MotionClock,
    amount: Option<&String>,
) -> String {
    let clock = match clock {
        MotionClock::Shown => " · from when shown",
        MotionClock::Triggered => " · when fired",
        _ => "",
    };
    let amount = amount.map_or_else(String::new, |c| {
        format!(" · scaled by {}", collection.channel_name(c))
    });
    format!("{by}{clock}{amount}")
}

/// An item as rows name it: its source's name.
fn item_name(collection: &Collection, scene: Option<&SceneId>, item_id: &ItemId) -> String {
    collection.item_in(scene, item_id).map_or_else(
        || item_id.to_string(),
        |(_, i)| collection.source_name(&i.source_id),
    )
}

fn scene_name(collection: &Collection, scene_id: &SceneId) -> String {
    collection
        .scene(scene_id)
        .map_or_else(|| scene_id.to_string(), |s| s.name.clone())
}

/// Every scene that places `source_id`, its own or as a group's child.
fn scenes_placing(collection: &Collection, source_id: &SourceId) -> Vec<SceneId> {
    collection
        .scenes
        .iter()
        .filter(|s| s.variant_of.is_none() && s.items.iter().any(|i| &i.source_id == source_id))
        .map(|s| s.scene_id.clone())
        .collect()
}

/// The scene that holds `item_id` as its own (not a keyframe's copy).
fn scene_of_item(collection: &Collection, item_id: &ItemId) -> Option<SceneId> {
    collection
        .scenes
        .iter()
        .find(|s| s.variant_of.is_none() && s.items.iter().any(|i| &i.item_id == item_id))
        .map(|s| s.scene_id.clone())
}

/// What a filter owner's chain is called, and what it reaches.
fn owner_reach(
    collection: &Collection,
    owner: &FilterOwner,
) -> (String, Vec<SceneId>, Vec<ItemId>, Vec<SourceId>) {
    match owner {
        FilterOwner::Source { source_id } => (
            collection.source_name(source_id),
            scenes_placing(collection, source_id),
            Vec::new(),
            vec![source_id.clone()],
        ),
        FilterOwner::Scene { scene_id } => (
            scene_name(collection, scene_id),
            vec![scene_id.clone()],
            Vec::new(),
            Vec::new(),
        ),
        FilterOwner::Item { item_id } => (
            item_name(collection, None, item_id),
            scene_of_item(collection, item_id).into_iter().collect(),
            vec![item_id.clone()],
            Vec::new(),
        ),
        FilterOwner::Keyframe { scene_id, item_id } => (
            item_name(collection, Some(scene_id), item_id),
            vec![scene_id.clone()],
            vec![item_id.clone()],
            Vec::new(),
        ),
        FilterOwner::Master => ("Master".into(), Vec::new(), Vec::new(), Vec::new()),
        FilterOwner::Output { output_id } => (
            bindings::output_name(collection, output_id),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
        _ => ("A filter".into(), Vec::new(), Vec::new(), Vec::new()),
    }
}

/// The filter's name on `owner`'s chain: its kind's name when the descriptor is not to
/// hand, which the ID's kind stands in for.
fn filter_name(
    collection: &Collection,
    owner: &FilterOwner,
    filter_id: &jstream_control::protocol::FilterId,
) -> String {
    collection
        .chains(owner)
        .and_then(|chains| {
            chains
                .video
                .iter()
                .chain(&chains.audio)
                .find(|f| &f.filter_id == filter_id)
                .map(|f| f.kind.clone())
        })
        .unwrap_or_else(|| filter_id.to_string())
}

/// What a value binding's target is, in words, and what it reaches.
pub fn value_target(
    collection: &Collection,
    target: &ValueTarget,
) -> (String, Vec<SceneId>, Vec<ItemId>, Vec<SourceId>) {
    let source = |id: &SourceId| (scenes_placing(collection, id), vec![id.clone()]);
    match target {
        ValueTarget::SourceSetting { source_id, param } => {
            let (scenes, sources) = source(source_id);
            (
                format!("{} · {param}", collection.source_name(source_id)),
                scenes,
                Vec::new(),
                sources,
            )
        }
        ValueTarget::SourceGain { source_id }
        | ValueTarget::SourceMute { source_id }
        | ValueTarget::SendGain { source_id, .. } => {
            let (scenes, sources) = source(source_id);
            (
                crate::panels::channels::target_name(collection, target),
                scenes,
                Vec::new(),
                sources,
            )
        }
        ValueTarget::FilterSetting {
            owner,
            filter_id,
            param,
        } => {
            let (name, scenes, items, sources) = owner_reach(collection, owner);
            let filter = filter_name(collection, owner, filter_id);
            (
                format!("{name} · {filter} · {param}"),
                scenes,
                items,
                sources,
            )
        }
        ValueTarget::FilterEnabled { owner, filter_id } => {
            let (name, scenes, items, sources) = owner_reach(collection, owner);
            let filter = filter_name(collection, owner, filter_id);
            (format!("{name} · {filter} · on"), scenes, items, sources)
        }
        ValueTarget::ItemVisible { item_id, scene_id } => {
            let scene = scene_id
                .clone()
                .or_else(|| scene_of_item(collection, item_id));
            (
                format!(
                    "{} · visible",
                    item_name(collection, scene.as_ref(), item_id)
                ),
                scene.into_iter().collect(),
                vec![item_id.clone()],
                Vec::new(),
            )
        }
        ValueTarget::PtzAxis { camera, axis } => (
            format!("PTZ {camera} · {}", axis.name()),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
        other => (
            crate::panels::channels::target_name(collection, other),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
    }
}

/// The scenes, items and sources an action or a cue names, read from its JSON so that
/// every action, known now or added later, is covered: each `scene_id`, `item_id` and
/// `source_id` it holds.
fn named_ids(value: &serde_json::Value) -> (Vec<SceneId>, Vec<ItemId>, Vec<SourceId>) {
    fn walk(value: &serde_json::Value, out: &mut (Vec<SceneId>, Vec<ItemId>, Vec<SourceId>)) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, v) in map {
                    if let Some(text) = v.as_str() {
                        match key.as_str() {
                            "scene_id" => out.0.push(SceneId::new(text)),
                            "item_id" => out.1.push(ItemId::new(text)),
                            "source_id" => out.2.push(SourceId::new(text)),
                            _ => {}
                        }
                    }
                    walk(v, out);
                }
            }
            serde_json::Value::Array(list) => list.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = (Vec::new(), Vec::new(), Vec::new());
    walk(value, &mut out);
    out
}

/// What an action reaches.
fn action_reach(
    collection: &Collection,
    action: &Action,
) -> (Vec<SceneId>, Vec<ItemId>, Vec<SourceId>) {
    let (mut scenes, items, sources) = named_ids(&serde_json::to_value(action).unwrap_or_default());
    for item in &items {
        scenes.extend(scene_of_item(collection, item));
    }
    for source in &sources {
        scenes.extend(scenes_placing(collection, source));
    }
    (scenes, items, sources)
}

fn motion_row(
    collection: &Collection,
    scene_id: &SceneId,
    item_id: &ItemId,
    m: &MotionModifier,
) -> Driver {
    let item = item_name(collection, Some(scene_id), item_id);
    let setting = match m.property {
        MotionProperty::Effect => m
            .effect
            .as_ref()
            .map(|e| format!("{} · {}", e.filter_id, e.param)),
        MotionProperty::Source => m.source.as_ref().map(|s| s.param.clone()),
        _ => None,
    };
    let what =
        setting.unwrap_or_else(|| crate::panels::motion::property_name(m.property).to_owned());
    let by = with_clock_and_amount(
        collection,
        kind_text(collection, &m.kind),
        m.clock,
        m.amount.as_ref(),
    );
    Driver {
        origin: Origin::ItemMotion {
            scene_id: scene_id.clone(),
            item_id: item_id.clone(),
            modifier_id: m.modifier_id.clone(),
        },
        what: format!("{item} · {what}"),
        by,
        enabled: Some(m.enabled),
        scenes: vec![scene_id.clone()],
        items: vec![item_id.clone()],
        sources: Vec::new(),
    }
}

fn camera_row(collection: &Collection, scene_id: &SceneId, m: &CameraMotionModifier) -> Driver {
    Driver {
        origin: Origin::CameraMotion {
            scene_id: scene_id.clone(),
            modifier_id: m.modifier_id.clone(),
        },
        what: format!(
            "{} · camera · {}",
            scene_name(collection, scene_id),
            crate::panels::camera_moves::property_name(m.property)
        ),
        by: with_clock_and_amount(
            collection,
            kind_text(collection, &m.kind),
            m.clock,
            m.amount.as_ref(),
        ),
        enabled: Some(m.enabled),
        scenes: vec![scene_id.clone()],
        items: Vec::new(),
        sources: Vec::new(),
    }
}

/// Every driver in the collection: the scenes' item and camera motion, follow cameras,
/// PTZ shots and sequences, scene by scene; then the value bindings, the channels'
/// inputs, the keys and triggers, and the browser pages granted live data.
pub fn drivers(collection: &Collection) -> Vec<Driver> {
    let mut out = Vec::new();
    for scene in &collection.scenes {
        let parent = scene.variant_of.as_ref().and_then(|p| collection.scene(p));
        for item in &scene.items {
            // A keyframe scene's items are its parent's with its overrides applied, so a
            // modifier it doesn't override is its parent's, listed there once.
            let overridden = scene
                .overrides
                .iter()
                .any(|o| o.item_id == item.item_id && o.motion.is_some());
            let inherited: &[MotionModifier] = parent
                .filter(|_| !overridden)
                .and_then(|p| p.items.iter().find(|i| i.item_id == item.item_id))
                .map_or(&[], |i| &i.motion);
            for m in &item.motion {
                if !inherited.contains(m) {
                    out.push(motion_row(collection, &scene.scene_id, &item.item_id, m));
                }
            }
        }
        for m in &scene.camera_motion {
            out.push(camera_row(collection, &scene.scene_id, m));
        }
        if let Some(follow) = &scene.camera_follow {
            out.push(Driver {
                origin: Origin::CameraFollow {
                    scene_id: scene.scene_id.clone(),
                    item_id: follow.item_id.clone(),
                },
                what: format!("{} · camera", scene.name),
                by: format!(
                    "Follows the pointer over {}",
                    item_name(collection, Some(&scene.scene_id), &follow.item_id)
                ),
                enabled: None,
                scenes: vec![scene.scene_id.clone()],
                items: vec![follow.item_id.clone()],
                sources: Vec::new(),
            });
        }
        if !scene.ptz_shots.is_empty() {
            let cameras: Vec<&str> = scene.ptz_shots.iter().map(|s| s.camera.as_str()).collect();
            out.push(Driver {
                origin: Origin::PtzShots {
                    scene_id: scene.scene_id.clone(),
                },
                what: format!("PTZ {}", cameras.join(", ")),
                by: format!("“{}” going on program", scene.name),
                enabled: None,
                scenes: vec![scene.scene_id.clone()],
                items: Vec::new(),
                sources: Vec::new(),
            });
        }
        for t in &scene.timelines {
            let mut what: Vec<String> = Vec::new();
            let lanes: Vec<String> = t
                .lanes
                .iter()
                .map(|l| collection.channel_name(&l.target.channel))
                .collect();
            if !lanes.is_empty() {
                what.push(format!("sets {}", lanes.join(", ")));
            }
            let mut scenes = vec![scene.scene_id.clone()];
            let mut items = Vec::new();
            let mut sources = Vec::new();
            if !t.cues.is_empty() {
                what.push(match t.cues.len() {
                    1 => "1 cue".to_owned(),
                    n => format!("{n} cues"),
                });
                for cue in &t.cues {
                    let (s, i, so) = named_ids(&cue.action);
                    scenes.extend(s);
                    items.extend(i);
                    sources.extend(so);
                }
            }
            let starts: Vec<String> = t
                .starts
                .iter()
                .map(|s| crate::panels::sequence::trigger_text(collection, s))
                .collect();
            let by = if starts.is_empty() {
                "Played from the Sequence panel, a key, a trigger or a show".to_owned()
            } else {
                format!("Starts when {}", starts.join(" or "))
            };
            unique(&mut scenes);
            unique(&mut items);
            unique(&mut sources);
            out.push(Driver {
                origin: Origin::Sequence {
                    scene_id: scene.scene_id.clone(),
                    timeline_id: t.timeline_id.clone(),
                },
                what: format!(
                    "Sequence {}{}",
                    crate::panels::sequence::timeline_name(t),
                    if what.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", what.join("; "))
                    }
                ),
                by,
                enabled: None,
                scenes,
                items,
                sources,
            });
        }
    }
    for b in &collection.value_bindings {
        let (what, scenes, items, sources) = value_target(collection, &b.target);
        let by = with_clock_and_amount(
            collection,
            kind_text(collection, &b.input),
            MotionClock::Engine,
            b.amount.as_ref(),
        );
        out.push(Driver {
            origin: Origin::Binding {
                binding_id: b.binding_id.clone(),
            },
            what,
            by,
            enabled: Some(b.enabled),
            scenes,
            items,
            sources,
        });
    }
    for channel in &collection.channels {
        for (index, input) in channel.inputs.iter().enumerate() {
            out.push(Driver {
                origin: Origin::ChannelInput {
                    channel_id: channel.channel_id.clone(),
                    index,
                },
                what: format!("Channel {}", collection.channel_name(&channel.channel_id)),
                by: kind_text(collection, input),
                // A channel's input has no bypass of its own; its channel switches off.
                enabled: None,
                scenes: channel.scene_id.iter().cloned().collect(),
                items: Vec::new(),
                sources: Vec::new(),
            });
        }
    }
    for row in bindings::rows(collection) {
        let mut scenes = Vec::new();
        let mut items = Vec::new();
        let mut sources = Vec::new();
        for action in &row.does {
            let (s, i, so) = action_reach(collection, action);
            scenes.extend(s);
            items.extend(i);
            sources.extend(so);
        }
        unique(&mut scenes);
        unique(&mut items);
        unique(&mut sources);
        let what = row
            .does
            .iter()
            .map(|a| bindings::describe(a, collection))
            .collect::<Vec<_>>()
            .join(", ");
        out.push(Driver {
            by: row.when.label(),
            origin: Origin::Trigger(row.when),
            what,
            enabled: None,
            scenes,
            items,
            sources,
        });
    }
    for source in &collection.sources {
        if let Some(grant) = crate::panels::sources::page_api_grant(source, &collection.buses) {
            out.push(Driver {
                origin: Origin::PageApi {
                    source_id: source.source_id.clone(),
                },
                what: format!("{} · page", source.name),
                by: grant,
                enabled: None,
                scenes: scenes_placing(collection, &source.source_id),
                items: Vec::new(),
                sources: vec![source.source_id.clone()],
            });
        }
    }
    out
}

/// The scenes `scene_id` shows: itself, and every scene its items place, at any depth
/// (a group's children, a nested scene's items).
pub fn shown_scenes(collection: &Collection, scene_id: &SceneId) -> Vec<SceneId> {
    let mut out = vec![scene_id.clone()];
    let mut next = 0;
    while let Some(id) = out.get(next).cloned() {
        next += 1;
        let Some(scene) = collection.scene(&id) else {
            continue;
        };
        for item in &scene.items {
            if let Some(SourceKind::Scene { scene_id: nested }) =
                collection.source(&item.source_id).map(|s| &s.kind)
                && !out.contains(nested)
            {
                out.push(nested.clone());
            }
        }
    }
    out
}

/// The drivers that change what `scene_id` shows: its own and its nested scenes'.
pub fn in_scene(collection: &Collection, scene_id: &SceneId) -> Vec<Driver> {
    let shown = shown_scenes(collection, scene_id);
    drivers(collection)
        .into_iter()
        .filter(|d| d.scenes.iter().any(|s| shown.contains(s)))
        .collect()
}

/// The drivers that change item `item_id` of scene `scene_id`: its motion (in that
/// scene), and everything that drives it or its source, its filters and its effects.
pub fn of_item(collection: &Collection, scene_id: &SceneId, item_id: &ItemId) -> Vec<Driver> {
    of_item_among(&drivers(collection), collection, scene_id, item_id)
}

/// [`of_item`] from `all`, the collection's [`drivers`] worked out once: the Sources
/// panel shares one list across its rows instead of walking the collection per row.
pub fn of_item_among(
    all: &[Driver],
    collection: &Collection,
    scene_id: &SceneId,
    item_id: &ItemId,
) -> Vec<Driver> {
    let Some((_, item)) = collection.item_in(Some(scene_id), item_id) else {
        return Vec::new();
    };
    let source_id = item.source_id.clone();
    all.iter()
        .filter(|d| match &d.origin {
            // A keyframe's own motion shows in the keyframe; its parent's in both.
            Origin::ItemMotion {
                scene_id: held,
                item_id: id,
                ..
            } => {
                id == item_id
                    && (held == scene_id
                        || collection
                            .parent_of(scene_id)
                            .is_some_and(|p| &p.scene_id == held))
            }
            _ => d.reaches_item(item_id, &source_id),
        })
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use jstream_control::protocol::{
        Chord, Crop, Finite32, HotkeyBinding, ItemInfo, ItemTransform, MappingMode, MotionCurve,
        MotionMidiControl, PlacementForm, SceneInfo, SourceInfo, ValueBinding,
    };

    pub(crate) fn item(id: &str, source: &str, motion: Vec<MotionModifier>) -> ItemInfo {
        ItemInfo {
            motion,
            item_id: id.into(),
            source_id: source.into(),
            placement: PlacementForm::Geometry,
            transform: ItemTransform::IDENTITY,
            geometry: None,
            crop: Crop::NONE,
            visible: true,
            effects: Vec::new(),
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: Default::default(),
            locked: false,
            effects_space: jstream_control::protocol::EffectsSpace::Box,
        }
    }

    pub(crate) fn source(id: &str, kind: SourceKind) -> SourceInfo {
        SourceInfo {
            source_id: id.into(),
            name: id.to_uppercase(),
            kind,
            settings: Default::default(),
            duplicated_from: None,
            audio: None,
            filters: Default::default(),
            meta: Default::default(),
        }
    }

    pub(crate) fn scene(id: &str, items: Vec<ItemInfo>) -> SceneInfo {
        SceneInfo {
            scene_id: id.into(),
            name: id.to_uppercase(),
            role: Default::default(),
            transition_in: None,
            transition_out: None,
            folder: None,
            meta: Default::default(),
            options: Default::default(),
            variant_of: None,
            overrides: Vec::new(),
            items,
            filters: Default::default(),
            camera: None,
            camera_anchor: None,
            camera_motion: Vec::new(),
            ptz_shots: Vec::new(),
            camera_follow: None,
            timelines: Vec::new(),
        }
    }

    pub(crate) fn modifier(id: &str, property: MotionProperty, kind: MotionKind) -> MotionModifier {
        MotionModifier {
            modifier_id: id.into(),
            property,
            effect: None,
            source: None,
            kind,
            clock: MotionClock::Engine,
            enabled: true,
            amount: None,
            mode: MappingMode::Add,
        }
    }

    pub(crate) fn wiggle() -> MotionKind {
        MotionKind::Wiggle {
            amplitude: Finite32::ONE,
            frequency_hz: Finite32::ONE,
            seed: 0,
            octaves: 1,
        }
    }

    pub(crate) fn playing() -> MotionKind {
        MotionKind::Data {
            input: None,
            key: "transport".into(),
            field: "playing".into(),
            range: [Finite32::ZERO, Finite32::ONE],
            states: Default::default(),
            smoothing_ms: 1200,
            curve: MotionCurve::Linear,
            from: Finite32::new(-0.6).expect("finite"),
            to: Finite32::ZERO,
            color_from: None,
            palette: Default::default(),
        }
    }

    pub(crate) fn cc7() -> MotionKind {
        MotionKind::Midi {
            control: MotionMidiControl::Cc,
            controller: Some(7),
            channel: None,
            input: None,
            smoothing_ms: 50,
            curve: MotionCurve::Linear,
            from: Finite32::ZERO,
            to: Finite32::ONE,
        }
    }

    /// A cockpit: a 3D group placed in the main scene, holding a light whose opacity
    /// follows the DAW's transport and a screen that wiggles; a value binding on the
    /// screen's source; a key that hides the light.
    pub(crate) fn cockpit() -> Collection {
        let light = item(
            "light",
            "lamp",
            vec![modifier("play", MotionProperty::Opacity, playing())],
        );
        let screen = item(
            "screen",
            "page",
            vec![modifier("sway", MotionProperty::X, wiggle())],
        );
        let rig = scene("rig", vec![light, screen]);
        let main = scene("main", vec![item("rig_item", "rig_src", Vec::new())]);
        Collection {
            sources: vec![
                source(
                    "lamp",
                    SourceKind::Builtin {
                        kind: "light".into(),
                    },
                ),
                source(
                    "page",
                    SourceKind::Builtin {
                        kind: "color".into(),
                    },
                ),
                source(
                    "rig_src",
                    SourceKind::Scene {
                        scene_id: "rig".into(),
                    },
                ),
            ],
            scenes: vec![main, rig],
            value_bindings: vec![ValueBinding {
                binding_id: "glow".into(),
                input: cc7(),
                target: ValueTarget::SourceSetting {
                    source_id: "page".into(),
                    param: "brightness".into(),
                },
                amount: None,
                mode: MappingMode::Replace,
                enabled: false,
            }],
            hotkeys: vec![HotkeyBinding::new(
                Chord::new("F5"),
                &Action::ItemToggle {
                    scene_id: Some("rig".into()),
                    item_id: "light".into(),
                },
            )],
            ..Collection::default()
        }
    }

    #[test]
    fn every_kind_of_motion_is_a_driver_not_only_the_ones_that_read_a_source() {
        let c = cockpit();
        let all = drivers(&c);
        let lines: Vec<String> = all.iter().map(Driver::line).collect();
        assert!(
            lines.contains(&"LAMP · Opacity ← Data transport · playing".to_owned()),
            "{lines:#?}"
        );
        assert!(
            lines.contains(&"PAGE · X ← Wiggle".to_owned()),
            "{lines:#?}"
        );
        assert!(
            lines.contains(&"PAGE · brightness ← MIDI CC 7 · any channel (off)".to_owned()),
            "{lines:#?}"
        );
        assert!(all.iter().any(|d| matches!(d.origin, Origin::Trigger(_))));
    }

    #[test]
    fn a_scene_lists_what_drives_the_scenes_it_nests() {
        let c = cockpit();
        let main = in_scene(&c, &"main".into());
        let tags: Vec<&str> = main.iter().map(|d| d.origin.tag()).collect();
        assert_eq!(tags, ["Motion", "Motion", "Mapping", "Key"], "{main:#?}");
    }

    #[test]
    fn an_item_lists_its_motion_its_sources_bindings_and_the_keys_that_change_it() {
        let c = cockpit();
        let light = of_item(&c, &"rig".into(), &"light".into());
        assert_eq!(light.len(), 2, "{light:#?}");
        assert_eq!(light[0].origin.tag(), "Motion");
        assert_eq!(light[1].by, "F5");
        let screen = of_item(&c, &"rig".into(), &"screen".into());
        assert_eq!(
            screen.iter().map(|d| d.origin.tag()).collect::<Vec<_>>(),
            ["Motion", "Mapping"]
        );
        assert!(of_item(&c, &"main".into(), &"rig_item".into()).is_empty());
    }

    #[test]
    fn rows_held_by_the_mapping_index_switch_off_and_remove_there() {
        for d in drivers(&cockpit()) {
            let held = matches!(
                d.origin,
                Origin::ItemMotion { .. }
                    | Origin::CameraMotion { .. }
                    | Origin::Binding { .. }
                    | Origin::ChannelInput { .. }
            );
            assert_eq!(d.origin.holder().is_some(), held, "{d:#?}");
        }
    }
}
