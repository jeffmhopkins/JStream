//! The gesture table: every client's open live-value gestures, which gesture
//! holds each parameter, and the values of committed gestures that the render thread
//! has not caught up with yet.
//!
//! It holds no lock and runs no thread: the engine keeps it in its state, under the
//! collection lock, and turns what it returns into events and the render parameter
//! channel ([`LiveParams`]). Live values are runtime state: nothing here changes `rev`,
//! is undone or is saved.
//!
//! # Live values
//!
//! Live values live in `gesture.rs`'s table, under the collection lock, and reach the
//! render thread through the render parameter channel, never through the collection:
//! - **`live.set`** checks the message's shape (1 to 256 values, each a live-adjustable
//!   setter, a fader's carrying its gain alone (`live_problem`), room for a new gesture
//!   among the client's 16), refuses a `send.set` to a send that doesn't exist
//!   (`values.<n>.bus_id`: a live value never adds a send), then applies the values to a
//!   copy of the graph exactly as a batch would, naming a failure `values.<n>.<field>`. The
//!   copy is thrown away: `rev`, the undo history, the collection file and every collection
//!   read stay as they were. The values go into the gesture, each taking its parameter (an
//!   item's placement, set by `item.set_transform` or `item.set_geometry`, or its crop)
//!   from any gesture that held it, and the table is published on the channel
//!   (`RenderHub::publish_live`, a `LiveParams` of per-item overrides, swapped with
//!   `arc-swap` only when it changed). A value whose `scene_id` names a keyframe scene is a
//!   parameter of its own, the keyframe's field of the item, so a gesture on the parent's
//!   item and one on the keyframe's can both be open. A batch that deletes an item, or a
//!   keyframe scene, drops the live values addressed to it.
//! - **Source settings** (`source.set_settings`) are live values too, for the parameters
//!   the source's kind marks `live`; a patch naming any other is refused at
//!   `values.<n>.patch.<param>` (`check_live_settings`). Each key of each source is a
//!   parameter of its own. So are, since each `live` setting of each filter
//!   (`filter.set_settings`, checked against the filter kind's descriptor the same way, the
//!   filter found by `State::filter`), each item's opacity (`item.set_opacity`, a keyframe
//!   scene's override a parameter of its own as for placement), each source's and bus's
//!   fader (`source.set_audio`, `bus.set_fader`, the gain alone) and each send
//!   (`send.set`). None of these go on the channel: while any gesture holds one, the engine
//!   keeps `shown`, the collection with those values applied (`Graph::with_values`, which
//!   keeps `rev`), and uses it instead of the collection for the live sources, the audio
//!   mix and the render snapshot, rebuilding it (and publishing a snapshot) when the
//!   setting values change, when a gesture ends and after every applied batch, undo and
//!   redo. The mixer's audio sources and the bus routing follow `shown` too (`redraw`,
//!   `route_audio`), so a live fader or send is heard as it moves. No collection read shows
//!   it. A batch that deletes a source, filter, item, bus or send drops the live values
//!   addressed to it (`Gestures::drop_missing`), and a committed one is in the collection,
//!   so it doesn't wait on the releasing list.
//! - **Value bindings** add their setter edits to `shown` the same way, after the gestures'
//!   values, so a moved control wins over a gesture on the same setting; through them
//!   `shown` also carries filter settings, faders and sends, which the mixer and the render
//!   snapshot follow as they follow a stored change. The `jstream-values` thread rebuilds
//!   it when those edits change, at most about 30 times a second, or 60 while a value is
//!   moving.
//! - **A show's audio tracks** put their faders' levels in `shown` the same way, before the
//!   gestures' values and the bindings' edits, so a drag or a moved control wins (Shows);
//!   the live ticker rebuilds it when they change, a frame at a time while a fade runs.
//! - **The channel.** The render thread reads it after it adopts the snapshot on every
//!   tick, with a pointer compare, and hands a replaced one to the collector
//!   (`RenderReader::adopt`, R-RT-003). `compose` applies an item's live placement and crop
//!   wherever the item is drawn, nested passes included, with no new snapshot and no
//!   allocation. Each layer a keyframe scene draws carries the keyframe and which of the
//!   item's geometry and crop it overrides (`Through`): there the keyframe's own live value
//!   wins, then the item's own in a field the keyframe doesn't override (it follows the
//!   parent there), then the shot's. A keyframe's live value shows nowhere else. A running
//!   transition's tracks, a group's children moving inside its layer among them, are the
//!   exception: they move between the items as the collection holds them, so a live value
//!   on a program item shows once the transition ends. `video.snapshot` and the preview
//!   thread read the channel with the snapshot under the lock, so a snapshot or a preview
//!   picture shows an open gesture as the output does; a preview stream is due when the
//!   live values change.
//! - **`live.changed`** is coalesced per gesture: a gesture whose last event is at least
//!   1/30 s old sends its unsent values at once; otherwise the `jstream-live` thread sends
//!   the newest values when the interval is up. The thread starts when there is such work
//!   and exits when there is none, and never holds the lock while it sleeps.
//! - **Commit.** A batch with `ends_gesture` is refused with `invalid_argument` unless the
//!   client has that gesture open; it is checked after the idempotency key, so a retried
//!   commit gets its first answer. Once the batch applies, the gesture's unsent values go
//!   out, then `state.changed`, then `live.ended` (`committed`, with `rev`). The gesture's
//!   values move to the releasing list with the render generation current after the commit
//!   (the generation of the snapshot that carries it), and leave the channel once
//!   `RenderHub::caught_up` says the render thread holds that generation or is stopped.
//!   That is checked at once, then by `jstream-live` when it next wakes (within one
//!   coalescing interval, 1/30 s, if it was already sleeping) and every 4 ms after that, so
//!   the render thread never waits and no frame shows the value from before the gesture in
//!   between (ARCH › Threads, "Live-value handover").
//! - **Cancel and expiry.** `live.cancel` and a session's end (`InProcessControl`'s drop)
//!   send the gesture's unsent values, then `live.ended` (`cancelled` or `expired`), and
//!   drop its values from the channel at once. Cancelling a gesture that isn't open is a
//!   no-op that succeeds. Each such gesture gets one audit entry (see *Audit log*); a
//!   `live.set` never does.
//! - **Deletes.** After every applied batch, undo and redo, live values on an item that is
//!   gone are dropped from every gesture and from the releasing list.
//! - **Not yet:** a parameter channel for the values drawn through `shown`, so a drag on
//!   one costs no copy of the collection and no replan per value, and a sample-accurate
//!   ramp for a live fader or send (the consequences).

use crate::snapshot::LiveParams;
use jstream_graph::State;
use jstream_protocol::{
    BusId, ClientId, Edit, Event, FilterId, FilterOwner, GestureId, GestureInfo, ItemId,
    LiveOutcome, MAX_GESTURES_PER_CLIENT, MAX_LIVE_VALUES, ProtocolError, SceneId, Settings,
    SourceId, is_live_adjustable, live_problem,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The shortest time between two `live.changed` events of one gesture: at most 30 a
/// second.
pub(crate) const CHANGED_INTERVAL: Duration = Duration::from_micros(33_334);

/// One parameter a live value can override: a field of an item, as the item itself has
/// it (`None`) or as a keyframe scene whose tree holds the item overrides it (#846). The two
/// are different parameters, so gestures on both can be open at once.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Param {
    /// An item's placement: `item.set_transform` and `item.set_geometry` both set it.
    Placement(Option<SceneId>, ItemId),
    /// An item's crop.
    Crop(Option<SceneId>, ItemId),
    /// One setting of a source, which its kind marks `live`.
    Setting(SourceId, String),
    /// A scene's camera, or a keyframe scene's override of it.
    Camera(SceneId),
    /// One setting of a filter, which its kind marks `live`.
    FilterSetting(FilterOwner, FilterId, String),
    /// An item's opacity, as the item has it or as a keyframe scene overrides it.
    Opacity(Option<SceneId>, ItemId),
    /// A source's fader.
    SourceGain(SourceId),
    /// A bus's fader.
    BusGain(BusId),
    /// The gain of a source's send into a bus.
    SendGain(SourceId, BusId),
}

impl Param {
    /// The parameter `value` sets, if it is live-adjustable. `is_keyframe` says whether
    /// the scene a value names is a keyframe scene; any other `scene_id` names the
    /// item's own placement, which the collection has checked.
    fn of(value: &Edit, is_keyframe: impl Fn(&SceneId) -> bool) -> Option<Param> {
        let keyframe = |scene_id: &Option<SceneId>| scene_id.clone().filter(|id| is_keyframe(id));
        match value {
            Edit::ItemSetTransform {
                item_id, scene_id, ..
            }
            | Edit::ItemSetGeometry {
                item_id, scene_id, ..
            } => Some(Param::Placement(keyframe(scene_id), item_id.clone())),
            Edit::ItemSetCrop {
                item_id, scene_id, ..
            } => Some(Param::Crop(keyframe(scene_id), item_id.clone())),
            Edit::ItemSetOpacity {
                item_id, scene_id, ..
            } => Some(Param::Opacity(keyframe(scene_id), item_id.clone())),
            Edit::SceneSetCamera { scene_id, .. } => Some(Param::Camera(scene_id.clone())),
            Edit::SourceSetAudio { source_id, .. } => Some(Param::SourceGain(source_id.clone())),
            Edit::BusSetFader { bus_id, .. } => Some(Param::BusGain(bus_id.clone())),
            Edit::SendSet {
                source_id, bus_id, ..
            } => Some(Param::SendGain(source_id.clone(), bus_id.clone())),
            _ => None,
        }
    }

    /// Whether the engine draws and hears it through the collection with the value
    /// applied rather than the render parameter channel: every
    /// parameter but an item's placement and crop and a scene's camera.
    fn is_drawn(&self) -> bool {
        !matches!(
            self,
            Param::Placement(..) | Param::Crop(..) | Param::Camera(_)
        )
    }

    /// The item it belongs to, if it is an item's.
    fn item(&self) -> Option<&ItemId> {
        match self {
            Param::Placement(_, item_id) | Param::Crop(_, item_id) | Param::Opacity(_, item_id) => {
                Some(item_id)
            }
            _ => None,
        }
    }

    /// The keyframe scene it belongs to, if it is a keyframe's.
    fn keyframe(&self) -> Option<&SceneId> {
        match self {
            Param::Placement(keyframe, _)
            | Param::Crop(keyframe, _)
            | Param::Opacity(keyframe, _) => keyframe.as_ref(),
            _ => None,
        }
    }

    /// Whether what it sets is still in `state`: its item (in the keyframe scene it
    /// names, which must still be one), source, filter, scene, bus or send.
    fn exists(&self, state: &State, is_keyframe: &impl Fn(&SceneId) -> bool) -> bool {
        match self {
            Param::Placement(..) | Param::Crop(..) | Param::Opacity(..) => {
                self.item().is_some_and(|item| state.item(item).is_some())
                    && self.keyframe().is_none_or(is_keyframe)
            }
            Param::Setting(source_id, _) | Param::SourceGain(source_id) => {
                state.source(source_id).is_some()
            }
            Param::Camera(scene_id) => state.scene(scene_id).is_some(),
            Param::FilterSetting(owner, filter_id, _) => state.filter(owner, filter_id).is_some(),
            Param::BusGain(bus_id) => state.bus(bus_id).is_some(),
            Param::SendGain(source_id, bus_id) => state.send(source_id, bus_id).is_some(),
        }
    }
}

/// `value` as one value per parameter: a source's or a filter's settings patch split
/// into one setting each, any other value as it is.
fn split(value: Edit) -> Vec<Edit> {
    let one = |id: &str, v: &serde_json::Value| {
        let mut one = Settings::new();
        one.insert(id, v.clone());
        one
    };
    match value {
        Edit::SourceSetSettings { source_id, patch } => patch
            .iter()
            .map(|(id, v)| Edit::SourceSetSettings {
                source_id: source_id.clone(),
                patch: one(id, v),
            })
            .collect(),
        Edit::FilterSetSettings {
            owner,
            filter_id,
            patch,
        } => patch
            .iter()
            .map(|(id, v)| Edit::FilterSetSettings {
                owner: owner.clone(),
                filter_id: filter_id.clone(),
                patch: one(id, v),
            })
            .collect(),
        other => vec![other],
    }
}

/// The parameter a value from [`split`] sets, if it is live-adjustable.
fn param_of(value: &Edit, is_keyframe: impl Fn(&SceneId) -> bool) -> Option<Param> {
    match value {
        Edit::SourceSetSettings { source_id, patch } => patch
            .iter()
            .next()
            .map(|(id, _)| Param::Setting(source_id.clone(), id.to_owned())),
        Edit::FilterSetSettings {
            owner,
            filter_id,
            patch,
        } => patch
            .iter()
            .next()
            .map(|(id, _)| Param::FilterSetting(owner.clone(), filter_id.clone(), id.to_owned())),
        other => Param::of(other, is_keyframe),
    }
}

/// A gesture is named by its client and the ID the client chose.
type Key = (ClientId, GestureId);

/// One open gesture.
#[derive(Debug, Default)]
struct Gesture {
    /// The newest value of each parameter it holds.
    values: BTreeMap<Param, Edit>,
    /// The parameters whose value changed since its last `live.changed`.
    unsent: BTreeSet<Param>,
    /// When its last `live.changed` went out.
    sent_at: Option<Instant>,
}

/// A gesture that ended, for the audit log.
#[derive(Debug)]
pub(crate) struct Ended {
    pub(crate) client_id: ClientId,
    pub(crate) gesture_id: GestureId,
    pub(crate) outcome: LiveOutcome,
    /// The names of the edits it held values for, one per parameter.
    pub(crate) edits: Vec<&'static str>,
}

/// Every open gesture, and the parameter channel's contents.
#[derive(Debug, Default)]
pub(crate) struct Gestures {
    open: BTreeMap<Key, Gesture>,
    /// Which gesture holds each parameter. A parameter is held by at most one.
    holders: BTreeMap<Param, Key>,
    /// Committed gestures' values, with the render generation of the snapshot that
    /// carries the commit, oldest first. They stay on the parameter channel until the
    /// render thread has adopted that generation, so no frame shows the value from
    /// before the gesture in between.
    releasing: Vec<(u64, BTreeMap<Param, Edit>)>,
}

impl Gestures {
    /// Checks the shape of a `live.set` before its values are validated against the
    /// collection: at most [`MAX_LIVE_VALUES`] values, at least one, each a
    /// live-adjustable setter carrying only live fields ([`live_problem`]: a fader's
    /// gain alone), and room for the gesture among the client's open ones.
    pub(crate) fn check_set(
        &self,
        client_id: &ClientId,
        gesture_id: &GestureId,
        values: &[Edit],
    ) -> Result<(), ProtocolError> {
        if values.is_empty() {
            return Err(invalid("values", "must name at least one value"));
        }
        if values.len() > MAX_LIVE_VALUES {
            return Err(invalid("values", "must name at most 256 values"));
        }
        if let Some(at) = values.iter().position(|value| !is_live_adjustable(value)) {
            return Err(invalid(
                &format!("values.{at}.type"),
                &format!(
                    "`{}` is not live-adjustable; send it in a batch",
                    values[at].name()
                ),
            ));
        }
        if let Some((at, (field, reason))) = values
            .iter()
            .enumerate()
            .find_map(|(at, value)| live_problem(value).map(|problem| (at, problem)))
        {
            return Err(invalid(&format!("values.{at}.{field}"), reason));
        }
        let key = (client_id.clone(), gesture_id.clone());
        if !self.open.contains_key(&key) && self.count(client_id) >= MAX_GESTURES_PER_CLIENT {
            return Err(invalid(
                "gesture_id",
                "the client already holds 16 open gestures; commit or cancel one first",
            ));
        }
        Ok(())
    }

    /// Opens the gesture if it is new and sets `values`, which [`check_set`](Self::check_set)
    /// and the collection have accepted. Each takes its parameter over from any other
    /// gesture that held it. `is_keyframe` says which scenes are keyframe scenes, whose
    /// values are parameters of their own.
    pub(crate) fn set(
        &mut self,
        client_id: &ClientId,
        gesture_id: &GestureId,
        values: Vec<Edit>,
        is_keyframe: impl Fn(&SceneId) -> bool,
    ) {
        let key = (client_id.clone(), gesture_id.clone());
        self.open.entry(key.clone()).or_default();
        for value in values.into_iter().flat_map(split) {
            let Some(param) = param_of(&value, &is_keyframe) else {
                continue;
            };
            if let Some(holder) = self.holders.insert(param.clone(), key.clone())
                && holder != key
                && let Some(other) = self.open.get_mut(&holder)
            {
                other.values.remove(&param);
                other.unsent.remove(&param);
            }
            if let Some(gesture) = self.open.get_mut(&key) {
                gesture.values.insert(param.clone(), value);
                gesture.unsent.insert(param);
            }
        }
    }

    /// Whether `client_id` has `gesture_id` open.
    pub(crate) fn is_open(&self, client_id: &ClientId, gesture_id: &GestureId) -> bool {
        self.open
            .contains_key(&(client_id.clone(), gesture_id.clone()))
    }

    /// The `live.changed` event a gesture owes before it ends: its values not sent yet,
    /// if any.
    pub(crate) fn flush(&mut self, client_id: &ClientId, gesture_id: &GestureId) -> Option<Event> {
        let key = (client_id.clone(), gesture_id.clone());
        let gesture = self.open.get_mut(&key)?;
        changed(&key, gesture, Instant::now())
    }

    /// The `live.changed` events due at `now`: one for each gesture with unsent values
    /// whose last event is at least [`CHANGED_INTERVAL`] old.
    pub(crate) fn due(&mut self, now: Instant) -> Vec<Event> {
        self.open
            .iter_mut()
            .filter(|(_, gesture)| {
                gesture
                    .sent_at
                    .is_none_or(|sent| now.saturating_duration_since(sent) >= CHANGED_INTERVAL)
            })
            .filter_map(|(key, gesture)| changed(key, gesture, now))
            .collect()
    }

    /// When the next `live.changed` is due, if a gesture has unsent values.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.open
            .values()
            .filter(|gesture| !gesture.unsent.is_empty())
            .map(|gesture| {
                gesture
                    .sent_at
                    .map_or_else(Instant::now, |sent| sent + CHANGED_INTERVAL)
            })
            .min()
    }

    /// Ends a gesture without a commit: its parameters show their collection values
    /// again. `None` if the client has no such gesture open.
    pub(crate) fn cancel(
        &mut self,
        client_id: &ClientId,
        gesture_id: &GestureId,
        outcome: LiveOutcome,
    ) -> Option<Ended> {
        let key = (client_id.clone(), gesture_id.clone());
        let gesture = self.remove(&key)?;
        Some(ended(key, &gesture, outcome))
    }

    /// Ends a gesture whose committing batch applied. Its values stay on the parameter
    /// channel until the render thread adopts `generation`, the render generation of
    /// the snapshot that carries the commit.
    pub(crate) fn commit(&mut self, client_id: &ClientId, gesture_id: &GestureId, generation: u64) {
        let key = (client_id.clone(), gesture_id.clone());
        if let Some(mut gesture) = self.remove(&key) {
            // A drawn value's committed value is in the collection the snapshot is
            // built from, so only the channel's values wait for the render thread.
            gesture.values.retain(|param, _| !param.is_drawn());
            if !gesture.values.is_empty() {
                self.releasing.push((generation, gesture.values));
            }
        }
    }

    /// The IDs of `client_id`'s open gestures, in order.
    pub(crate) fn of_client(&self, client_id: &ClientId) -> Vec<GestureId> {
        self.open
            .keys()
            .filter(|(owner, _)| owner == client_id)
            .map(|(_, gesture_id)| gesture_id.clone())
            .collect()
    }

    /// Lets go of the committed values whose generation the render thread has caught up
    /// with. Returns whether any went.
    pub(crate) fn release(&mut self, caught_up: impl Fn(u64) -> bool) -> bool {
        let before = self.releasing.len();
        self.releasing
            .retain(|(generation, _)| !caught_up(*generation));
        self.releasing.len() != before
    }

    /// Whether committed values wait for the render thread.
    pub(crate) fn releasing(&self) -> bool {
        !self.releasing.is_empty()
    }

    /// Drops every live value that has nothing left to draw it in `state`: a batch
    /// deleted its item, or the keyframe scene it is addressed to (`is_keyframe` says
    /// which scenes still are), its source, filter, bus or send, or the scene whose
    /// camera it sets. Returns whether any went.
    pub(crate) fn drop_missing(
        &mut self,
        state: &State,
        is_keyframe: impl Fn(&SceneId) -> bool,
    ) -> bool {
        let here = |param: &Param| param.exists(state, &is_keyframe);
        let gone: Vec<Param> = self
            .holders
            .keys()
            .filter(|param| !here(param))
            .cloned()
            .collect();
        for param in &gone {
            if let Some(key) = self.holders.remove(param)
                && let Some(gesture) = self.open.get_mut(&key)
            {
                gesture.values.remove(param);
                gesture.unsent.remove(param);
            }
        }
        let mut released = false;
        for (_, values) in &mut self.releasing {
            let before = values.len();
            values.retain(|param, _| here(param));
            released |= values.len() != before;
        }
        self.releasing.retain(|(_, values)| !values.is_empty());
        !gone.is_empty() || released
    }

    /// What the parameter channel holds: the values committed gestures still keep,
    /// oldest first, then every open gesture's, which win.
    pub(crate) fn params(&self) -> LiveParams {
        let committed = self.releasing.iter().flat_map(|(_, values)| values.iter());
        let open = self.holders.iter().filter_map(|(param, key)| {
            self.open
                .get(key)
                .and_then(|gesture| gesture.values.get_key_value(param))
        });
        LiveParams::from_values(
            committed
                .chain(open)
                .map(|(param, value)| (param.keyframe(), value)),
        )
    }

    /// The open gestures' values the engine draws the collection with applied: sources'
    /// and filters' settings, one setting each, items' opacity and the gains.
    /// Committed gestures' values are in the collection already, so none
    /// wait for the render thread.
    pub(crate) fn drawn(&self) -> Vec<Edit> {
        self.holders
            .iter()
            .filter(|(param, _)| param.is_drawn())
            .filter_map(|(param, key)| self.open.get(key)?.values.get(param).cloned())
            .collect()
    }

    /// The open gestures, for `live.list`, ordered by client and gesture ID.
    pub(crate) fn list(&self) -> Vec<GestureInfo> {
        self.open
            .iter()
            .map(|((client_id, gesture_id), gesture)| GestureInfo {
                gesture_id: gesture_id.clone(),
                client_id: client_id.clone(),
                values: gesture.values.values().cloned().collect(),
            })
            .collect()
    }

    fn count(&self, client_id: &ClientId) -> usize {
        self.open
            .keys()
            .filter(|(owner, _)| owner == client_id)
            .count()
    }

    fn remove(&mut self, key: &Key) -> Option<Gesture> {
        let gesture = self.open.remove(key)?;
        for param in gesture.values.keys() {
            if self.holders.get(param) == Some(key) {
                self.holders.remove(param);
            }
        }
        Some(gesture)
    }
}

/// The `live.changed` for `gesture`'s unsent values, marking them sent at `now`.
fn changed(key: &Key, gesture: &mut Gesture, now: Instant) -> Option<Event> {
    if gesture.unsent.is_empty() {
        return None;
    }
    let unsent = std::mem::take(&mut gesture.unsent);
    gesture.sent_at = Some(now);
    Some(Event::LiveChanged {
        gesture_id: key.1.clone(),
        client_id: key.0.clone(),
        values: unsent
            .iter()
            .filter_map(|param| gesture.values.get(param).cloned())
            .collect(),
    })
}

fn ended(key: Key, gesture: &Gesture, outcome: LiveOutcome) -> Ended {
    Ended {
        client_id: key.0,
        gesture_id: key.1,
        outcome,
        edits: gesture.values.values().map(Edit::name).collect(),
    }
}

fn invalid(field: &str, reason: &str) -> ProtocolError {
    ProtocolError::invalid_argument(field, reason)
}
