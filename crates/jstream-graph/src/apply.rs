//! Applying edit batches atomically, and computing their inverses for undo.
//!
//! Each edit is applied to a working copy of the state, against what the edits before it
//! left, and yields the edits that undo it, computed from the state *before* it. The
//! inverse of a batch is the inverses of its edits in reverse order. Only when every
//! edit succeeds does the working copy replace the state.

use crate::audio;
use crate::deps::{self, Node};
use crate::keyframe;
use crate::model::{Chains, Graph, Item, MAX_CANVAS_EDGE, Output, Placement, Scene, Source, State};
use crate::target::{
    broadcast_id_problem, record_folder_problem, record_path_problem, rtmp_url_problem,
};
use crate::touched::Touched;
use jstream_anim::Value as KeyValue;
use jstream_protocol::{
    Batch, Binding, Blocker, BusId, Canvas, Crop, DroppedOverride, Edit, EntityKind, Finite32,
    GeometryError, HotkeyBinding, ItemGeometry, ItemId, ItemTransform, ItemTransition,
    KindCategory, KindDescriptor, Media, OutputId, OutputKind, ParamDescriptor, ParamType,
    ProtocolError, RecordContainer, Reference, Rev, RtmpTarget, SceneId, SceneMeta, SceneOptions,
    Settings, SourceAudio, SourceId, SourceKind,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The kinds a graph can create, by ID.
pub(crate) type Kinds = BTreeMap<String, KindDescriptor>;

/// The result of a successful [`Graph::apply`].
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    /// The revision the batch produced: the previous one plus one.
    pub rev: Rev,
    /// The edits that undo the batch, as a batch with no `expected_rev` or idempotency
    /// key. Applied to the state the batch produced, it restores the state before the
    /// batch exactly. The caller (the engine's undo history) decides which `expected_rev`
    /// to send it with.
    pub inverse: Batch,
    /// What the batch touched, from its edits and the inverse's: what the engine's undo
    /// history checks other clients' later batches against (ADR-0032).
    pub touched: Touched,
    /// The hotkey bindings the batch removed because their action named an object it
    /// deleted (ADR-0040 §3), in the order it removed them. The inverse restores them.
    pub removed_hotkeys: Vec<HotkeyBinding>,
    /// The controller bindings it removed the same way (ADR-0122), in the order it
    /// removed them. The inverse restores them.
    pub removed_bindings: Vec<Binding>,
    /// The keyframe-scene overrides the batch dropped because their item left the
    /// variant's tree (ADR-0040 §1), in the order it dropped them. The inverse
    /// restores them.
    pub dropped_overrides: Vec<DroppedOverride>,
}

impl Graph {
    /// Applies `edits` atomically, as one batch.
    ///
    /// Fails, changing nothing, with:
    /// - `rev_conflict` if `expected_rev` is set and isn't the current revision;
    /// - `empty_batch` if there are no edits;
    /// - `not_found`, `already_exists` or `invalid_argument` (with the field as
    ///   `edits.<n>.<field>`) for the first edit that can't apply to the state the edits
    ///   before it left;
    /// - `internal` if the revision would overflow, or for an edit this crate doesn't
    ///   implement.
    ///
    /// On success the revision increases by exactly one, and the result carries the
    /// inverse batch.
    pub fn apply(
        &mut self,
        edits: &[Edit],
        expected_rev: Option<Rev>,
    ) -> Result<Applied, ProtocolError> {
        self.apply_with_running(edits, expected_rev, &BTreeSet::new())
    }

    /// The keyframe scene each placed scene is drawn through (ADR-0116, ADR-0118).
    /// Runtime state: empty until [`place_keyframe`](Self::place_keyframe) sets one.
    pub fn placed_keyframes(&self) -> &BTreeMap<SceneId, SceneId> {
        &self.state.placed_keyframes
    }

    /// Draws placed scene `scene_id` through `keyframe_id`, or through its own values
    /// when `keyframe_id` is `None` (ADR-0116, ADR-0118). Not a revision: [`apply`](Self::apply)
    /// keeps the field, and the collection file never stores it.
    pub fn place_keyframe(&mut self, scene_id: SceneId, keyframe_id: Option<SceneId>) {
        match keyframe_id {
            Some(keyframe_id) => {
                self.state.placed_keyframes.insert(scene_id, keyframe_id);
            }
            None => {
                self.state.placed_keyframes.remove(&scene_id);
            }
        }
    }

    /// Makes `scene_id` the internal show scene, or clears it with `None`. The engine
    /// alone sets it, and it is not a revision: [`apply`](Self::apply) keeps it, and an
    /// edit that deletes the scene clears it. While a scene is the show scene, nothing
    /// may place it, reference it from a source's settings or show it in a video mix.
    ///
    /// Returns `false`, and leaves the marker as it was, for a scene that doesn't exist
    /// or that something already shows: a `scene` source, a settings reference or a
    /// video mix (what `scene.delete` lists as blockers). Its keyframe scenes don't count.
    pub fn set_show_scene(&mut self, scene_id: Option<SceneId>) -> bool {
        if let Some(id) = &scene_id
            && (self.state.scene(id).is_none()
                || deps::blockers(&self.state, &Node::Scene(id.clone()))
                    .iter()
                    .any(|blocker| blocker.field != "variant_of"))
        {
            return false;
        }
        self.state.show_scene = scene_id;
        true
    }

    /// A copy of the graph whose placed scenes draw through `keyframes` (keyframe
    /// tracks, ADR-0116): each scene ID to the keyframe scene of it that its placements
    /// draw. Studio state, not a revision: no undo step, no inverse, and a pair that no
    /// longer names a scene and one of its keyframe scenes is ignored. The engine writes
    /// the field on its own graph ([`place_keyframe`](Self::place_keyframe)) instead of
    /// cloning on each batch (ADR-0118); a live-settings copy carries the field because
    /// it clones the graph.
    #[must_use]
    pub fn with_placed_keyframes(&self, keyframes: &BTreeMap<SceneId, SceneId>) -> Graph {
        let mut copy = self.clone();
        copy.state.placed_keyframes = keyframes.clone();
        copy
    }

    /// A copy of the graph with `values` applied to its state and its revision kept: the
    /// collection as the engine draws it while live values of sources' settings are open
    /// (ADR-0091). Nothing about it is a revision: no undo step, no inverse. A value
    /// that doesn't apply (its source was deleted meanwhile) is skipped.
    #[must_use]
    pub fn with_values(&self, values: &[Edit]) -> Graph {
        // The values are applied in place on one copy. An edit that fails may have
        // changed part of the state first, so on a failure the copy is made again
        // without it: a clone per failure, not per value, since this runs under the
        // engine's lock as often as the values change (ADR-0178).
        let mut skipped = BTreeSet::new();
        'again: loop {
            let mut copy = self.clone();
            for (at, edit) in values.iter().enumerate() {
                if skipped.contains(&at) {
                    continue;
                }
                if apply_edit(&mut copy.state, &copy.kinds, edit, at, &BTreeSet::new()).is_err() {
                    skipped.insert(at);
                    continue 'again;
                }
            }
            return copy;
        }
    }

    /// [`apply`](Self::apply), for an engine whose outputs in `running` are running: an
    /// `output.delete` of one of them, or an `output.set_audio_buses` moving one to
    /// another bus, fails with `invalid_argument` (field `edits.<n>.output_id`), in edit
    /// order like any other failure. Whether an output
    /// runs is runtime state, which the graph doesn't hold, so the engine passes it.
    pub fn apply_with_running(
        &mut self,
        edits: &[Edit],
        expected_rev: Option<Rev>,
        running: &BTreeSet<OutputId>,
    ) -> Result<Applied, ProtocolError> {
        if let Some(expected) = expected_rev
            && expected != self.rev
        {
            return Err(ProtocolError::RevConflict {
                expected,
                current: self.rev,
            });
        }
        if edits.is_empty() {
            return Err(ProtocolError::EmptyBatch);
        }
        let rev = self.rev.next().ok_or_else(|| ProtocolError::Internal {
            reason: "the revision counter overflowed".into(),
        })?;
        // `placed_keyframes` rides along: it is runtime state, not an edit, so a batch
        // does not drop the keyframes the engine switched (ADR-0118).
        let mut work = self.state.clone();
        let mut undo: Vec<Vec<Edit>> = Vec::with_capacity(edits.len());
        let mut removed = crate::hotkey::Removed::default();
        let mut dropped_overrides = Vec::new();
        for (at, edit) in edits.iter().enumerate() {
            let mut inverse = apply_edit(&mut work, &self.kinds, edit, at, running)?;
            // Overrides whose item left its keyframe scene's tree go with the edit, and
            // come back after its inverse (ADR-0040 §1).
            inverse.extend(keyframe::drop_orphans(&mut work, &mut dropped_overrides));
            // A delete takes the bindings that name its target with it (ADR-0040 §3);
            // they come back after the target does.
            if let Some((entity, id)) = deleted_object(edit) {
                inverse.extend(crate::hotkey::remove_naming(
                    &mut work,
                    entity,
                    id,
                    &mut removed,
                ));
            }
            // So does any edit that takes an item away (ADR-0101).
            inverse.extend(crate::hotkey::remove_missing_items(&mut work, &mut removed));
            undo.push(inverse);
        }
        // The show scene's marker goes with its scene.
        if work
            .show_scene
            .as_ref()
            .is_some_and(|id| work.scene(id).is_none())
        {
            work.show_scene = None;
        }
        self.state = work;
        self.rev = rev;
        let inverse: Vec<Edit> = undo.into_iter().rev().flatten().collect();
        Ok(Applied {
            rev,
            removed_hotkeys: removed.hotkeys,
            removed_bindings: removed.bindings,
            dropped_overrides,
            touched: Touched::of(edits, &inverse),
            inverse: Batch {
                edits: inverse,
                expected_rev: None,
                idempotency_key: None,
                ends_gesture: None,
            },
        })
    }

    /// Applies a protocol [`Batch`], using its `expected_rev`. The idempotency key is the
    /// engine's concern and is ignored here.
    pub fn apply_batch(&mut self, batch: &Batch) -> Result<Applied, ProtocolError> {
        self.apply(&batch.edits, batch.expected_rev)
    }
}

/// The object a delete edit removes, by kind and ID, or `None` for any other edit.
fn deleted_object(edit: &Edit) -> Option<(EntityKind, &str)> {
    match edit {
        Edit::SceneDelete { scene_id } => Some((EntityKind::Scene, scene_id.as_str())),
        Edit::SourceDelete { source_id } => Some((EntityKind::Source, source_id.as_str())),
        Edit::OutputDelete { output_id } => Some((EntityKind::Output, output_id.as_str())),
        Edit::EncoderDelete { profile_id } => Some((EntityKind::Encoder, profile_id.as_str())),
        Edit::TransitionDelete { preset_id } => Some((EntityKind::Transition, preset_id.as_str())),
        Edit::BusDelete { bus_id } => Some((EntityKind::Bus, bus_id.as_str())),
        Edit::ShowDelete { show_id } => Some((EntityKind::Show, show_id.as_str())),
        _ => None,
    }
}

/// `edits.<at>.<name>`, the field path errors carry.
fn field(at: usize, name: &str) -> String {
    format!("edits.{at}.{name}")
}

pub(crate) fn invalid(at: usize, name: &str, reason: impl Into<String>) -> ProtocolError {
    ProtocolError::invalid_argument(field(at, name), reason)
}

/// The `invalid_argument` that refuses deleting `target` while `blockers` refer to it.
pub(crate) fn blocked(
    at: usize,
    name: &str,
    target: &impl std::fmt::Display,
    blockers: Vec<Blocker>,
) -> ProtocolError {
    let list: Vec<String> = blockers
        .iter()
        .map(|b| format!("{} `{}` ({})", b.entity, b.id, b.field))
        .collect();
    ProtocolError::InvalidArgument {
        field: field(at, name),
        reason: format!(
            "{target} is still referred to by {}; remove those references first, or send \
             the batch `delete.plan` returns",
            list.join(", ")
        ),
        blockers,
    }
}

pub(crate) fn not_found(entity: EntityKind, id: &str) -> ProtocolError {
    ProtocolError::NotFound {
        entity,
        id: id.to_owned(),
    }
}

pub(crate) fn already_exists(entity: EntityKind, id: &str) -> ProtocolError {
    ProtocolError::AlreadyExists {
        entity,
        id: id.to_owned(),
    }
}

pub(crate) fn check_id(id: &str, at: usize, name: &str) -> Result<(), ProtocolError> {
    if id.is_empty() {
        return Err(invalid(at, name, "must not be empty"));
    }
    Ok(())
}

pub(crate) fn check_name(value: &str, at: usize) -> Result<(), ProtocolError> {
    if value.trim().is_empty() {
        return Err(invalid(at, "name", "must not be empty"));
    }
    Ok(())
}

/// Converts a wire index into a position below `len`.
pub(crate) fn check_index(
    index: u32,
    len: usize,
    at: usize,
    what: &str,
) -> Result<usize, ProtocolError> {
    match usize::try_from(index) {
        Ok(i) if i < len => Ok(i),
        _ => Err(invalid(
            at,
            "index",
            format!("must be less than the number of {what} ({len})"),
        )),
    }
}

pub(crate) fn wire_index(index: usize) -> Result<u32, ProtocolError> {
    u32::try_from(index).map_err(|_| ProtocolError::Internal {
        reason: format!("position {index} does not fit the protocol's u32 index"),
    })
}

fn find_scene(state: &State, id: &SceneId) -> Result<usize, ProtocolError> {
    state
        .scene_index(id)
        .ok_or_else(|| not_found(EntityKind::Scene, id.as_str()))
}

/// Refuses naming the internal show scene in `field`: it draws over program, so a
/// scene source, a settings reference or a video mix showing it would draw program
/// inside itself.
pub(crate) fn not_the_show_scene(
    state: &State,
    id: &SceneId,
    at: usize,
    field: &str,
) -> Result<(), ProtocolError> {
    if state.show_scene() == Some(id) {
        return Err(invalid(
            at,
            field,
            format!("scene `{id}` is the internal show scene, which nothing may show"),
        ));
    }
    Ok(())
}

fn find_item(state: &State, id: &ItemId) -> Result<(usize, usize), ProtocolError> {
    state
        .item_index(id)
        .ok_or_else(|| not_found(EntityKind::Item, id.as_str()))
}

/// The item at `(si, ii)`, which `find_item` just returned.
fn item_mut(state: &mut State, (si, ii): (usize, usize)) -> Result<&mut Item, ProtocolError> {
    state
        .scenes
        .get_mut(si)
        .and_then(|s| s.items.get_mut(ii))
        .ok_or_else(|| ProtocolError::Internal {
            reason: "invariant: an item index found a moment ago is valid".into(),
        })
}

/// What a placement edit changes. `scene_id` is the edit's optional addressing
/// (ADR-0024 §2): absent or the item's own scene is the item itself, and a keyframe
/// scene of the item's scene is that variant's override (ADR-0049 §2). Any other scene is
/// `invalid_argument` and a missing one `not_found`.
enum PlacementTarget<'a> {
    Item(&'a mut Item),
    Variant(usize),
}

fn placement_mut<'a>(
    state: &'a mut State,
    item_id: &ItemId,
    scene_id: Option<&SceneId>,
    at: usize,
) -> Result<PlacementTarget<'a>, ProtocolError> {
    if let Some(vi) = keyframe::target(state, item_id, scene_id, at)? {
        return Ok(PlacementTarget::Variant(vi));
    }
    let found = find_item(state, item_id)?;
    item_mut(state, found).map(PlacementTarget::Item)
}

/// Refuses an edit that would give the keyframe scene at `si` items of its own.
fn check_not_variant(state: &State, si: usize, at: usize) -> Result<(), ProtocolError> {
    match &state.scenes[si].variant_of {
        Some(parent) => Err(invalid(
            at,
            "scene_id",
            format!(
                "scene `{}` is a keyframe scene of `{parent}`: it shows its parent's items \
                 and has none of its own",
                state.scenes[si].id
            ),
        )),
        None => Ok(()),
    }
}

/// Applies `item.move` and returns its inverse: `item.move` back.
fn move_item(
    state: &mut State,
    item_id: &ItemId,
    scene_id: &SceneId,
    index: u32,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let (from_scene, from_index) = find_item(state, item_id)?;
    let to_scene = find_scene(state, scene_id)?;
    check_not_variant(state, to_scene, at)?;
    let old_scene_id = state.scenes[from_scene].id.clone();
    // The item's final position: one past the top is allowed in another scene.
    let slots = state.scenes[to_scene].items.len() + usize::from(to_scene != from_scene);
    let to_index = check_index(index, slots, at, "positions in the scene")?;
    let source_id = state.scenes[from_scene].items[from_index].source_id.clone();
    // The scene -> source edge already exists from the old scene; it points into the
    // source, so it can't be part of a path from the source back to the new scene.
    if let Some(cycle) = deps::cycle(
        state,
        &Node::Scene(scene_id.clone()),
        &Node::Source(source_id.clone()),
    ) {
        return Err(invalid(
            at,
            "scene_id",
            format!(
                "moving item `{item_id}` (source `{source_id}`) into scene `{scene_id}` \
                 would create a cycle: {cycle}"
            ),
        ));
    }
    // Its effects go with it (ADR-0065 §3), and their references become edges of the
    // new scene.
    if to_scene != from_scene
        && let Some((field, cycle)) = crate::filter::effects_cycle(
            state,
            &state.scenes[from_scene].items[from_index],
            scene_id,
        )
    {
        return Err(invalid(
            at,
            "scene_id",
            format!(
                "moving item `{item_id}` into scene `{scene_id}` would create a cycle \
                 through its `{field}`: {cycle}"
            ),
        ));
    }
    let item = state.scenes[from_scene].items.remove(from_index);
    state.scenes[to_scene].items.insert(to_index, item);
    Ok(vec![Edit::ItemMove {
        item_id: item_id.clone(),
        scene_id: old_scene_id,
        index: wire_index(from_index)?,
    }])
}

/// Applies one edit to `state` and returns the edits that undo it.
/// Applies one edit as a batch with no running outputs would, for a check that
/// works on a copy of the state.
pub(crate) fn apply_one(
    state: &mut State,
    kinds: &Kinds,
    edit: &Edit,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    apply_edit(state, kinds, edit, at, &BTreeSet::new())
}

pub(crate) fn apply_edit(
    state: &mut State,
    kinds: &Kinds,
    edit: &Edit,
    at: usize,
    running: &BTreeSet<OutputId>,
) -> Result<Vec<Edit>, ProtocolError> {
    if let Some(applied) = keyframe::apply(state, kinds, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::encoder::apply(state, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::mix::apply(state, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::filter::apply(state, kinds, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::transition::apply(state, kinds, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::audio::apply(state, edit, at, running) {
        return applied;
    }
    if let Some(applied) = crate::hotkey::apply(state, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::value::apply(state, kinds, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::show::apply(state, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::channel::apply(state, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::organise::apply(state, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::camera::apply(state, kinds, edit, at) {
        return applied;
    }
    if let Some(applied) = crate::timeline::apply(state, edit, at) {
        return applied;
    }
    match edit {
        Edit::SceneCreate {
            scene_id,
            name,
            role,
        } => {
            check_id(scene_id.as_str(), at, "scene_id")?;
            check_name(name, at)?;
            if state.scene_index(scene_id).is_some() {
                return Err(already_exists(EntityKind::Scene, scene_id.as_str()));
            }
            state.scenes.push(Scene {
                id: scene_id.clone(),
                name: name.clone(),
                role: role.unwrap_or_default(),
                transition_in: None,
                transition_out: None,
                folder: None,
                meta: SceneMeta::default(),
                options: SceneOptions::default(),
                camera: None,
                camera_anchor: None,
                camera_motion: Vec::new(),
                ptz_shots: Vec::new(),
                timelines: BTreeMap::new(),
                items: Vec::new(),
                variant_of: None,
                overrides: crate::model::Overrides::new(),
                filters: Chains::default(),
            });
            Ok(vec![Edit::SceneDelete {
                scene_id: scene_id.clone(),
            }])
        }
        Edit::SceneSetRole { scene_id, role } => {
            let si = find_scene(state, scene_id)?;
            // A group that becomes a scene leaves every tree it was in, so the batch
            // drops the overrides of its children (ADR-0040 §1, `drop_orphans`). A
            // keyframe scene's role is set like any scene's.
            let old = std::mem::replace(&mut state.scenes[si].role, *role);
            Ok(vec![Edit::SceneSetRole {
                scene_id: scene_id.clone(),
                role: old,
            }])
        }
        Edit::SceneRename { scene_id, name } => {
            let si = find_scene(state, scene_id)?;
            check_name(name, at)?;
            let scene = &mut state.scenes[si];
            let old = std::mem::replace(&mut scene.name, name.clone());
            Ok(vec![Edit::SceneRename {
                scene_id: scene_id.clone(),
                name: old,
            }])
        }
        Edit::SceneDelete { scene_id } => {
            let si = find_scene(state, scene_id)?;
            let target = Node::Scene(scene_id.clone());
            let blockers = deps::blockers(state, &target);
            if !blockers.is_empty() {
                return Err(blocked(at, "scene_id", &target, blockers));
            }
            let scene = state.scenes.remove(si);
            // Its folders go with it (ADR-0222), and come back before its timelines.
            let folders = crate::organise::remove_scene_folders(state, scene_id)?;
            let mut inverse = vec![match &scene.variant_of {
                Some(parent) => Edit::SceneCreateVariant {
                    scene_id: scene.id.clone(),
                    variant_of: parent.clone(),
                    name: scene.name.clone(),
                },
                None => Edit::SceneCreate {
                    scene_id: scene.id.clone(),
                    name: scene.name.clone(),
                    role: (!scene.role.is_scene()).then_some(scene.role),
                },
            }];
            // `scene.create_variant` takes no role.
            if scene.variant_of.is_some() && !scene.role.is_scene() {
                inverse.push(Edit::SceneSetRole {
                    scene_id: scene.id.clone(),
                    role: scene.role,
                });
            }
            // Re-created scenes are appended, so only a scene that wasn't last moves back.
            if si != state.scenes.len() {
                inverse.push(Edit::SceneReorder {
                    scene_id: scene.id.clone(),
                    index: wire_index(si)?,
                });
            }
            if scene.transition_in.is_some() || scene.transition_out.is_some() {
                inverse.push(Edit::SceneSetTransitions {
                    scene_id: scene.id.clone(),
                    transition_in: scene.transition_in.clone(),
                    transition_out: scene.transition_out.clone(),
                });
            }
            if scene.folder.is_some() {
                inverse.push(Edit::SceneSetFolder {
                    scene_id: scene.id.clone(),
                    folder_id: scene.folder.clone(),
                });
            }
            if !scene.meta.is_default() {
                inverse.push(Edit::SceneSetMeta {
                    scene_id: scene.id.clone(),
                    meta: scene.meta.clone(),
                });
            }
            if !scene.options.is_default() {
                inverse.push(Edit::SceneSetOptions {
                    scene_id: scene.id.clone(),
                    options: scene.options.clone(),
                });
            }
            if scene.camera.is_some() {
                inverse.push(Edit::SceneSetCamera {
                    scene_id: scene.id.clone(),
                    camera: scene.camera,
                });
            }
            inverse.extend(crate::filter::restore_scene(&scene));
            // Re-adding bottom to top puts each item back at its own index.
            for (ii, item) in scene.items.iter().enumerate() {
                inverse.extend(restore_item(&scene.id, item, ii, ii)?);
            }
            for (item_id, o) in scene.overrides.iter() {
                inverse.extend(keyframe::write_edits(&scene.id, item_id, o));
            }
            inverse.extend(crate::camera::restore(&scene));
            inverse.extend(folders);
            inverse.extend(crate::timeline::restore(&scene));
            Ok(inverse)
        }
        Edit::SceneReorder { scene_id, index } => {
            let from = find_scene(state, scene_id)?;
            let to = check_index(*index, state.scenes.len(), at, "scenes")?;
            let scene = state.scenes.remove(from);
            state.scenes.insert(to, scene);
            Ok(vec![Edit::SceneReorder {
                scene_id: scene_id.clone(),
                index: wire_index(from)?,
            }])
        }
        Edit::ItemAdd {
            scene_id,
            item_id,
            source_id,
            transform,
            geometry,
            opacity,
            blend,
        } => {
            check_id(item_id.as_str(), at, "item_id")?;
            let si = find_scene(state, scene_id)?;
            check_not_variant(state, si, at)?;
            if state.source(source_id).is_none() {
                return Err(not_found(EntityKind::Source, source_id.as_str()));
            }
            if state.item_index(item_id).is_some() {
                return Err(already_exists(EntityKind::Item, item_id.as_str()));
            }
            check_placement_cycle(state, scene_id, source_id, at)?;
            let placement = match (transform, geometry) {
                (Some(_), Some(_)) => {
                    return Err(invalid(
                        at,
                        "geometry",
                        "send either `transform` or `geometry`, not both",
                    ));
                }
                (None, Some(geometry)) => {
                    check_geometry(geometry, at)?;
                    Placement::Geometry(*geometry)
                }
                (transform, None) => {
                    Placement::Legacy(transform.unwrap_or(ItemTransform::IDENTITY))
                }
            };
            let opacity = opacity.unwrap_or(Finite32::ONE);
            check_opacity(opacity, at)?;
            let blend = blend.unwrap_or_default();
            state.scenes[si].items.push(Item {
                id: item_id.clone(),
                source_id: source_id.clone(),
                placement,
                crop: Crop::NONE,
                visible: true,
                opacity,
                blend,
                effects: Chains::default(),
                transition: ItemTransition::default(),
                locked: false,
                motion: Vec::new(),
                effects_space: jstream_protocol::EffectsSpace::Box,
            });
            Ok(vec![Edit::ItemRemove {
                item_id: item_id.clone(),
            }])
        }
        Edit::ItemRemove { item_id } => {
            let (si, ii) = find_item(state, item_id)?;
            let scene = &mut state.scenes[si];
            let item = scene.items.remove(ii);
            // `item.add` puts it on top, which is index `len` now that it is gone.
            restore_item(&scene.id, &item, ii, scene.items.len())
        }
        Edit::ItemReorder { item_id, index } => {
            let (si, from) = find_item(state, item_id)?;
            let items = &mut state.scenes[si].items;
            let to = check_index(*index, items.len(), at, "items in the scene")?;
            let item = items.remove(from);
            items.insert(to, item);
            Ok(vec![Edit::ItemReorder {
                item_id: item_id.clone(),
                index: wire_index(from)?,
            }])
        }
        Edit::ItemMove {
            item_id,
            scene_id,
            index,
        } => move_item(state, item_id, scene_id, *index, at),
        Edit::ItemSetTransform {
            item_id,
            scene_id,
            transform,
        } => {
            match placement_mut(state, item_id, scene_id.as_ref(), at)? {
                // The 0.3 form overrides the same field as a geometry (ADR-0024 §2).
                PlacementTarget::Variant(vi) => keyframe::write(
                    state,
                    vi,
                    item_id,
                    KeyValue::Geometry(Placement::Legacy(*transform)),
                    at,
                ),
                PlacementTarget::Item(item) => {
                    let old = std::mem::replace(&mut item.placement, Placement::Legacy(*transform));
                    Ok(vec![set_placement(item_id, scene_id, old)])
                }
            }
        }
        Edit::ItemSetGeometry {
            item_id,
            scene_id,
            geometry,
        } => {
            check_geometry(geometry, at)?;
            match placement_mut(state, item_id, scene_id.as_ref(), at)? {
                PlacementTarget::Variant(vi) => keyframe::write(
                    state,
                    vi,
                    item_id,
                    KeyValue::Geometry(Placement::Geometry(*geometry)),
                    at,
                ),
                PlacementTarget::Item(item) => {
                    let old =
                        std::mem::replace(&mut item.placement, Placement::Geometry(*geometry));
                    Ok(vec![set_placement(item_id, scene_id, old)])
                }
            }
        }
        Edit::CanvasSetSize { width, height } => {
            check_canvas_side(*width, at, "width")?;
            check_canvas_side(*height, at, "height")?;
            let old = std::mem::replace(
                &mut state.canvas,
                Canvas {
                    width: *width,
                    height: *height,
                },
            );
            Ok(vec![Edit::CanvasSetSize {
                width: old.width,
                height: old.height,
            }])
        }
        Edit::CanvasSetFrameRate { fps } => {
            if !jstream_protocol::allowed_base_fps(*fps) {
                return Err(invalid(at, "fps", "must be 30 or 60"));
            }
            let old = std::mem::replace(&mut state.base_fps, *fps);
            Ok(vec![Edit::CanvasSetFrameRate { fps: old }])
        }
        Edit::CanvasSetBlending { blending } => {
            let old = std::mem::replace(&mut state.blending, *blending);
            Ok(vec![Edit::CanvasSetBlending { blending: old }])
        }
        Edit::ItemSetSource { item_id, source_id } => {
            let (si, ii) = find_item(state, item_id)?;
            if state.source(source_id).is_none() {
                return Err(not_found(EntityKind::Source, source_id.as_str()));
            }
            // The item's current edge, scene -> old source, points away from the scene, so
            // it can't be part of a path from the new source back to it.
            let scene_id = state.scenes[si].id.clone();
            check_placement_cycle(state, &scene_id, source_id, at)?;
            let item = item_mut(state, (si, ii))?;
            let old = std::mem::replace(&mut item.source_id, source_id.clone());
            Ok(vec![Edit::ItemSetSource {
                item_id: item_id.clone(),
                source_id: old,
            }])
        }
        Edit::ItemSetCrop {
            item_id,
            scene_id,
            crop,
        } => match placement_mut(state, item_id, scene_id.as_ref(), at)? {
            PlacementTarget::Variant(vi) => {
                keyframe::write(state, vi, item_id, KeyValue::Crop(*crop), at)
            }
            PlacementTarget::Item(item) => {
                let old = std::mem::replace(&mut item.crop, *crop);
                Ok(vec![Edit::ItemSetCrop {
                    item_id: item_id.clone(),
                    scene_id: scene_id.clone(),
                    crop: old,
                }])
            }
        },
        Edit::ItemSetVisible {
            item_id,
            scene_id,
            visible,
        } => match placement_mut(state, item_id, scene_id.as_ref(), at)? {
            PlacementTarget::Variant(vi) => {
                keyframe::write(state, vi, item_id, KeyValue::Visible(*visible), at)
            }
            PlacementTarget::Item(item) => {
                let old = std::mem::replace(&mut item.visible, *visible);
                Ok(vec![Edit::ItemSetVisible {
                    item_id: item_id.clone(),
                    scene_id: scene_id.clone(),
                    visible: old,
                }])
            }
        },
        Edit::ItemSetOpacity {
            item_id,
            scene_id,
            opacity,
        } => {
            check_opacity(*opacity, at)?;
            match placement_mut(state, item_id, scene_id.as_ref(), at)? {
                PlacementTarget::Variant(vi) => {
                    keyframe::write(state, vi, item_id, KeyValue::Opacity(opacity.get()), at)
                }
                PlacementTarget::Item(item) => {
                    let old = std::mem::replace(&mut item.opacity, *opacity);
                    Ok(vec![Edit::ItemSetOpacity {
                        item_id: item_id.clone(),
                        scene_id: scene_id.clone(),
                        opacity: old,
                    }])
                }
            }
        }
        Edit::ItemSetMotion {
            item_id,
            scene_id,
            motion,
        } => {
            crate::motion::check(motion, at)?;
            match placement_mut(state, item_id, scene_id.as_ref(), at)? {
                PlacementTarget::Variant(vi) => {
                    keyframe::write(state, vi, item_id, KeyValue::Motion(motion.clone()), at)
                }
                PlacementTarget::Item(item) => {
                    let old = std::mem::replace(&mut item.motion, motion.clone());
                    Ok(vec![Edit::ItemSetMotion {
                        item_id: item_id.clone(),
                        scene_id: scene_id.clone(),
                        motion: old,
                    }])
                }
            }
        }
        Edit::ItemSetBlend { item_id, blend } => {
            let (si, ii) = find_item(state, item_id)?;
            let item = item_mut(state, (si, ii))?;
            let old = std::mem::replace(&mut item.blend, *blend);
            Ok(vec![Edit::ItemSetBlend {
                item_id: item_id.clone(),
                blend: old,
            }])
        }
        Edit::SourceCreate {
            source_id,
            name,
            kind,
            settings,
            duplicated_from,
        } => {
            check_id(source_id.as_str(), at, "source_id")?;
            check_name(name, at)?;
            // A plain link, so the source it names need not exist: `source.delete`'s
            // inverse restores it after its original may have gone too.
            if duplicated_from.as_ref() == Some(source_id) {
                return Err(invalid(
                    at,
                    "duplicated_from",
                    "must not name the source itself",
                ));
            }
            let settings = match kind {
                SourceKind::Scene { scene_id } => {
                    find_scene(state, scene_id)?;
                    not_the_show_scene(state, scene_id, at, "kind.scene_id")?;
                    if !settings.is_empty() {
                        return Err(invalid(at, "settings", "a `scene` source has no settings"));
                    }
                    Settings::new()
                }
                SourceKind::Builtin { kind } => {
                    if kind.is_empty() {
                        return Err(invalid(at, "kind.kind", "must not be empty"));
                    }
                    let descriptor = kinds.get(kind).ok_or_else(|| {
                        invalid(
                            at,
                            "kind.kind",
                            format!("there is no kind `{kind}`; `kind.list` names them"),
                        )
                    })?;
                    if descriptor.category != KindCategory::Source {
                        let what = match descriptor.category {
                            KindCategory::VideoFilter | KindCategory::AudioFilter => "a filter",
                            KindCategory::Transition => "a transition",
                            _ => "another",
                        };
                        return Err(invalid(
                            at,
                            "kind.kind",
                            format!("kind `{kind}` is {what} kind, not a source kind"),
                        ));
                    }
                    complete_settings(state, kinds, descriptor, Some(source_id), settings, at)?
                }
                _ => {
                    return Err(unsupported(at, "kind", "this source kind"));
                }
            };
            let audio = audio::default_audio(kind, kinds);
            let inverse = create_source(
                state,
                source_id,
                name,
                kind,
                settings,
                duplicated_from.clone(),
                audio,
            )?;
            check_reference_cycles(state, source_id, at, "settings")?;
            Ok(inverse)
        }
        Edit::SourceDuplicate {
            source_id,
            new_source_id,
            name,
        } => {
            let original = state
                .source(source_id)
                .ok_or_else(|| not_found(EntityKind::Source, source_id.as_str()))?;
            let (kind, settings) = (original.kind.clone(), original.settings.clone());
            // The copy carries the original's labels and favourite flag (ADR-0024 §4).
            let (labels, favourite) = (original.labels.clone(), original.favourite);
            let filters = original.filters.clone();
            check_id(new_source_id.as_str(), at, "new_source_id")?;
            check_name(name, at)?;
            // The copy has the original's outgoing edges and none coming in, so it can't
            // close a cycle.
            let inverse = create_source(
                state,
                new_source_id,
                name,
                &kind,
                settings,
                Some(source_id.clone()),
                None,
            )?;
            if let Some(copy) = state.sources.get_mut(new_source_id) {
                copy.filters = filters;
                copy.labels = labels;
                copy.favourite = favourite;
            }
            audio::copied(state, source_id, new_source_id);
            Ok(inverse)
        }
        Edit::SourceRename { source_id, name } => {
            check_name(name, at)?;
            let source = state
                .sources
                .get_mut(source_id)
                .ok_or_else(|| not_found(EntityKind::Source, source_id.as_str()))?;
            let old = std::mem::replace(&mut source.name, name.clone());
            Ok(vec![Edit::SourceRename {
                source_id: source_id.clone(),
                name: old,
            }])
        }
        Edit::SourceSetSettings { source_id, patch } => {
            set_settings(state, kinds, source_id, patch, at)
        }
        Edit::SourceDelete { source_id } => {
            if state.source(source_id).is_none() {
                return Err(not_found(EntityKind::Source, source_id.as_str()));
            }
            let target = Node::Source(source_id.clone());
            let blockers = deps::blockers(state, &target);
            if !blockers.is_empty() {
                return Err(blocked(at, "source_id", &target, blockers));
            }
            let source = state
                .sources
                .remove(source_id)
                .ok_or_else(|| not_found(EntityKind::Source, source_id.as_str()))?;
            let meta = crate::organise::source_meta(&source);
            let restore_audio =
                audio::deleted(state, kinds, &source.id, &source.kind, source.audio);
            let restore_filters = crate::filter::restore_all(&source);
            let mut inverse = vec![Edit::SourceCreate {
                source_id: source.id.clone(),
                name: source.name,
                kind: source.kind,
                settings: source.settings,
                duplicated_from: source.duplicated_from,
            }];
            inverse.extend(restore_audio);
            inverse.extend(restore_filters);
            if !meta.is_default() {
                inverse.push(Edit::SourceSetMeta {
                    source_id: source.id,
                    meta,
                });
            }
            Ok(inverse)
        }
        Edit::OutputCreate { output_id, kind } => {
            check_id(output_id.as_str(), at, "output_id")?;
            if state.outputs.contains_key(output_id) {
                return Err(already_exists(EntityKind::Output, output_id.as_str()));
            }
            match kind {
                OutputKind::Rtmp { target } => check_target(target, at, "kind.target")?,
                OutputKind::Record {
                    path,
                    container,
                    folder,
                } => {
                    check_record(path, *container, *folder, at)?;
                }
                OutputKind::VirtualCam => {}
                OutputKind::Cast {
                    device_id,
                    remote_device_name,
                } => check_cast(device_id, remote_device_name, at)?,
                OutputKind::Unknown => {
                    return Err(invalid(
                        at,
                        "kind.type",
                        "is not an output kind this engine knows",
                    ));
                }
                _ => return Err(unsupported(at, "kind", "this output kind")),
            }
            state.outputs.insert(
                output_id.clone(),
                Output {
                    id: output_id.clone(),
                    kind: kind.clone(),
                    encoder_profile: None,
                    filters: Chains::default(),
                    video_mix: None,
                    audio_bus: BusId::master(),
                },
            );
            Ok(vec![Edit::OutputDelete {
                output_id: output_id.clone(),
            }])
        }
        Edit::OutputSetTarget { output_id, target } => {
            let output = state
                .outputs
                .get_mut(output_id)
                .ok_or_else(|| not_found(EntityKind::Output, output_id.as_str()))?;
            check_target(target, at, "target")?;
            let OutputKind::Rtmp { target: current } = &mut output.kind else {
                return Err(invalid(at, "output_id", "the output is not an RTMP output"));
            };
            let old = std::mem::replace(current, target.clone());
            Ok(vec![Edit::OutputSetTarget {
                output_id: output_id.clone(),
                target: old,
            }])
        }
        Edit::OutputSetPath { output_id, path } => {
            let output = state
                .outputs
                .get_mut(output_id)
                .ok_or_else(|| not_found(EntityKind::Output, output_id.as_str()))?;
            let OutputKind::Record {
                path: current,
                folder,
                ..
            } = &mut output.kind
            else {
                if let Some(problem) = record_path_problem(path) {
                    return Err(invalid(at, "path", problem));
                }
                return Err(invalid(
                    at,
                    "output_id",
                    "the output is not a recording output",
                ));
            };
            if let Some(problem) = record_target_problem(path, *folder) {
                return Err(invalid(at, "path", problem));
            }
            let old = std::mem::replace(current, path.clone());
            Ok(vec![Edit::OutputSetPath {
                output_id: output_id.clone(),
                path: old,
            }])
        }
        Edit::OutputDelete { output_id } => {
            if running.contains(output_id) {
                return Err(invalid(
                    at,
                    "output_id",
                    format!("output `{output_id}` is running; stop it first"),
                ));
            }
            let output = state
                .outputs
                .remove(output_id)
                .ok_or_else(|| not_found(EntityKind::Output, output_id.as_str()))?;
            let mut inverse = vec![Edit::OutputCreate {
                output_id: output.id.clone(),
                kind: output.kind.clone(),
            }];
            if let Some(profile_id) = &output.encoder_profile {
                inverse.push(Edit::OutputSetEncoder {
                    output_id: output.id.clone(),
                    profile_id: Some(profile_id.clone()),
                });
            }
            if let Some(mix_id) = output.video_mix.clone() {
                inverse.push(Edit::OutputSetVideoMix {
                    output_id: output.id.clone(),
                    mix_id: Some(mix_id),
                });
            }
            if !output.audio_bus.is_master() {
                inverse.push(Edit::OutputSetAudioBuses {
                    output_id: output.id.clone(),
                    audio_buses: vec![output.audio_bus.clone()],
                });
            }
            inverse.extend(crate::filter::restore_output(&output));
            Ok(inverse)
        }
        Edit::ItemSetLocked { item_id, locked } => {
            let (si, ii) = state
                .item_index(item_id)
                .ok_or_else(|| not_found(EntityKind::Item, item_id.as_str()))?;
            let old = std::mem::replace(&mut state.scenes[si].items[ii].locked, *locked);
            Ok(vec![Edit::ItemSetLocked {
                item_id: item_id.clone(),
                locked: old,
            }])
        }
        Edit::ItemSetEffectsSpace { item_id, space } => {
            let (si, ii) = state
                .item_index(item_id)
                .ok_or_else(|| not_found(EntityKind::Item, item_id.as_str()))?;
            let old = std::mem::replace(&mut state.scenes[si].items[ii].effects_space, *space);
            Ok(vec![Edit::ItemSetEffectsSpace {
                item_id: item_id.clone(),
                space: old,
            }])
        }
        other => Err(unsupported(at, "type", &format!("`{}`", other.name()))),
    }
}

/// Checks a geometry an edit stores (ADR-0022): a positive size, a positive perspective
/// if any, and that the compositor can draw it ([`ItemGeometry::check_drawable`]: finite
/// corners, and for 3D every input and the drawn polygon within `MAX_DRAWN_PX`). Any such 3D
/// is accepted (protocol 0.34, ADR-0050 decision 8), and an item wholly behind the
/// viewer or seen edge-on draws nothing. Errors name `geometry` or `geometry.<field>`.
fn check_geometry(geometry: &ItemGeometry, at: usize) -> Result<(), ProtocolError> {
    if let Err(err) = geometry.validate() {
        let name = match err {
            GeometryError::NonPositiveSize => "geometry.size",
            GeometryError::NonPositivePerspective => "geometry.perspective_px",
            _ => "geometry",
        };
        return Err(invalid(at, name, err.to_string()));
    }
    // Finite fields can still put a corner past f32's range (a centre near f32::MAX), or
    // a 3D item's near-plane clip far enough out to overflow while it is drawn.
    geometry.check_drawable().map_err(|err| {
        let name = match err {
            GeometryError::Surface => "geometry.surface",
            _ => "geometry",
        };
        invalid(at, name, err.to_string())
    })
}

/// Rejects an opacity outside [0, `MAX_OPACITY`] (ADR-0023 §1, #1101).
fn check_opacity(opacity: Finite32, at: usize) -> Result<(), ProtocolError> {
    if !(0.0..=jstream_protocol::MAX_OPACITY).contains(&opacity.get()) {
        return Err(invalid(at, "opacity", "must be from 0 to 4"));
    }
    Ok(())
}

// The keyframe store checks overrides against its own copy of the limit.
const _: () = assert!(jstream_protocol::MAX_OPACITY == jstream_anim::MAX_OPACITY);

fn check_canvas_side(value: u32, at: usize, name: &str) -> Result<(), ProtocolError> {
    if value == 0 || value > MAX_CANVAS_EDGE {
        return Err(invalid(
            at,
            name,
            format!("must be from 1 to {MAX_CANVAS_EDGE}"),
        ));
    }
    Ok(())
}

/// The edit that puts `placement` back on `item_id`, in its own form and with the
/// addressing the edit it undoes used.
fn set_placement(item_id: &ItemId, scene_id: &Option<SceneId>, placement: Placement) -> Edit {
    match placement {
        Placement::Legacy(transform) => Edit::ItemSetTransform {
            item_id: item_id.clone(),
            scene_id: scene_id.clone(),
            transform,
        },
        Placement::Geometry(geometry) => Edit::ItemSetGeometry {
            item_id: item_id.clone(),
            scene_id: scene_id.clone(),
            geometry,
        },
    }
}

/// Checks an RTMP target; `name` is its field path within the edit (`kind.target`).
/// The reason never repeats the URL, which might hold a key.
fn check_target(target: &RtmpTarget, at: usize, name: &str) -> Result<(), ProtocolError> {
    match target {
        RtmpTarget::Generic { url } => match rtmp_url_problem(url) {
            Some(problem) => Err(invalid(at, &format!("{name}.url"), problem)),
            None => Ok(()),
        },
        RtmpTarget::YouTube { broadcast_id } => match broadcast_id_problem(broadcast_id) {
            Some(problem) => Err(invalid(at, &format!("{name}.broadcast_id"), problem)),
            None => Ok(()),
        },
        RtmpTarget::Unknown => Err(invalid(
            at,
            &format!("{name}.type"),
            "is not an RTMP target this engine knows",
        )),
        _ => Err(unsupported(at, name, "this RTMP target")),
    }
}

/// Checks a cast output's device ID and name: the ID not empty, both at most
/// `MAX_CAST_TEXT` bytes and free of control characters.
fn check_cast(device_id: &str, name: &str, at: usize) -> Result<(), ProtocolError> {
    for (field, text, may_be_empty) in [
        ("kind.device_id", device_id, false),
        ("kind.remote_device_name", name, true),
    ] {
        if text.is_empty() && !may_be_empty {
            return Err(invalid(at, field, "is empty"));
        }
        if text.len() > jstream_protocol::MAX_CAST_TEXT {
            return Err(invalid(
                at,
                field,
                format!("is longer than {} bytes", jstream_protocol::MAX_CAST_TEXT),
            ));
        }
        if text.chars().any(char::is_control) {
            return Err(invalid(at, field, "has a control character"));
        }
    }
    Ok(())
}

/// Checks a recording output's path and container.
fn check_record(
    path: &str,
    container: RecordContainer,
    folder: bool,
    at: usize,
) -> Result<(), ProtocolError> {
    match container {
        RecordContainer::Mp4 => {}
        RecordContainer::Unknown => {
            return Err(invalid(
                at,
                "kind.container",
                "is not a container this engine knows",
            ));
        }
        _ => return Err(unsupported(at, "kind.container", "this container")),
    }
    match record_target_problem(path, folder) {
        Some(problem) => Err(invalid(at, "kind.path", problem)),
        None => Ok(()),
    }
}

/// Why `path` is not acceptable for a recording output: a folder's rules when `folder`,
/// else a file's.
fn record_target_problem(path: &str, folder: bool) -> Option<&'static str> {
    if folder {
        record_folder_problem(path)
    } else {
        record_path_problem(path)
    }
}

fn unsupported(at: usize, name: &str, what: &str) -> ProtocolError {
    ProtocolError::Internal {
        reason: format!(
            "{}: {what} is not implemented by jstream-graph",
            field(at, name)
        ),
    }
}

fn create_source(
    state: &mut State,
    id: &SourceId,
    name: &str,
    kind: &SourceKind,
    settings: Settings,
    duplicated_from: Option<SourceId>,
    audio: Option<SourceAudio>,
) -> Result<Vec<Edit>, ProtocolError> {
    if state.sources.contains_key(id) {
        return Err(already_exists(EntityKind::Source, id.as_str()));
    }
    state.sources.insert(
        id.clone(),
        Source {
            id: id.clone(),
            name: name.to_owned(),
            kind: kind.clone(),
            settings,
            duplicated_from,
            filters: Chains::default(),
            audio,
            labels: BTreeSet::new(),
            favourite: false,
            unknown_kind_version: None,
        },
    );
    audio::created(state, id);
    Ok(vec![Edit::SourceDelete {
        source_id: id.clone(),
    }])
}

/// Creates a `builtin` source whose kind this graph doesn't describe, as a collection
/// file saved it: a shader source whose effect pack isn't loaded yet (#1412, ADR-0093).
/// Its settings are kept verbatim and unchecked, and `kind_version` is kept for the next
/// save, as [`crate::filter::add_unknown_kind`] keeps a filter's (ADR-0025 › Versioning a
/// kind). A reference in them must still name something that exists, so deletes and the
/// cycle check see a whole graph. Only a load does this: `source.create` refuses a kind
/// it can't check.
pub(crate) fn add_unknown_source(
    state: &mut State,
    edit: &Edit,
    kind_version: Option<u32>,
) -> Result<(), ProtocolError> {
    let Edit::SourceCreate {
        source_id,
        name,
        kind,
        settings,
        duplicated_from,
    } = edit
    else {
        return Err(ProtocolError::Internal {
            reason: "invariant: a load creates sources with `source.create`".into(),
        });
    };
    check_id(source_id.as_str(), 0, "source_id")?;
    check_name(name, 0)?;
    if duplicated_from.as_ref() == Some(source_id) {
        return Err(invalid(
            0,
            "duplicated_from",
            "must not name the source itself",
        ));
    }
    for (param, reference) in settings.references() {
        if let Some(node) = deps::reference_node(&reference) {
            let exists = match &node {
                Node::Scene(id) => state.scene(id).is_some(),
                Node::Source(id) => state.source(id).is_some(),
                Node::Bus(id) => state.bus(id).is_some(),
            };
            if !exists {
                return Err(invalid(
                    0,
                    &format!("settings.{param}"),
                    format!("{node} doesn't exist"),
                ));
            }
        }
    }
    create_source(
        state,
        source_id,
        name,
        kind,
        settings.clone(),
        duplicated_from.clone(),
        None,
    )?;
    if let Some(source) = state.sources.get_mut(source_id) {
        source.unknown_kind_version = kind_version;
    }
    Ok(())
}

/// Rejects placing `source_id` in scene `scene_id` (`item.add`, `item.set_source`) if
/// the scene would then contain itself, naming the cycle on `source_id`.
fn check_placement_cycle(
    state: &State,
    scene_id: &SceneId,
    source_id: &SourceId,
    at: usize,
) -> Result<(), ProtocolError> {
    let from = Node::Scene(scene_id.clone());
    match deps::cycle(state, &from, &Node::Source(source_id.clone())) {
        Some(cycle) => Err(invalid(
            at,
            "source_id",
            format!(
                "placing source `{source_id}` in scene `{scene_id}` would create a cycle: {cycle}"
            ),
        )),
        None => Ok(()),
    }
}

/// The edits that put a removed `item` back in scene `scene_id` at stacking position
/// `index`, given that `item.add` would place it at `top`.
fn restore_item(
    scene_id: &SceneId,
    item: &Item,
    index: usize,
    top: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let (transform, geometry) = match item.placement {
        Placement::Legacy(transform) => (Some(transform), None),
        Placement::Geometry(geometry) => (None, Some(geometry)),
    };
    let mut edits = vec![Edit::ItemAdd {
        scene_id: scene_id.clone(),
        item_id: item.id.clone(),
        source_id: item.source_id.clone(),
        transform,
        geometry,
        opacity: (item.opacity != Finite32::ONE).then_some(item.opacity),
        blend: (!item.blend.is_normal()).then_some(item.blend),
    }];
    if index != top {
        edits.push(Edit::ItemReorder {
            item_id: item.id.clone(),
            index: wire_index(index)?,
        });
    }
    if item.crop != Crop::NONE {
        edits.push(Edit::ItemSetCrop {
            item_id: item.id.clone(),
            scene_id: None,
            crop: item.crop,
        });
    }
    if !item.visible {
        edits.push(Edit::ItemSetVisible {
            item_id: item.id.clone(),
            scene_id: None,
            visible: false,
        });
    }
    if !item.transition.is_default() {
        edits.push(Edit::ItemSetTransition {
            item_id: item.id.clone(),
            transition: item.transition,
        });
    }
    if item.locked {
        edits.push(Edit::ItemSetLocked {
            item_id: item.id.clone(),
            locked: true,
        });
    }
    if !item.motion.is_empty() {
        edits.push(Edit::ItemSetMotion {
            item_id: item.id.clone(),
            scene_id: None,
            motion: item.motion.clone(),
        });
    }
    if !item.effects_space.is_box() {
        edits.push(Edit::ItemSetEffectsSpace {
            item_id: item.id.clone(),
            space: item.effects_space,
        });
    }
    // Its effects belong to the placement (ADR-0065 §3), in order after `item.add`.
    edits.extend(crate::filter::restore_effects(item));
    Ok(edits)
}

/// The complete settings of a new source (`owner`), or of a preset or a filter of the
/// master stage or an output (`None`), of kind
/// `descriptor`: `given`, checked, with every parameter it leaves out (or sends as
/// `null`, outside reference parameters) at its default. `prefix` names the field
/// (`settings` or `patch`).
pub(crate) fn complete_settings(
    state: &State,
    kinds: &Kinds,
    descriptor: &KindDescriptor,
    owner: Option<&SourceId>,
    given: &Settings,
    at: usize,
) -> Result<Settings, ProtocolError> {
    complete_settings_in(state, kinds, descriptor, owner, given, at, "settings")
}

pub(crate) fn complete_settings_in(
    state: &State,
    kinds: &Kinds,
    descriptor: &KindDescriptor,
    owner: Option<&SourceId>,
    given: &Settings,
    at: usize,
    prefix: &str,
) -> Result<Settings, ProtocolError> {
    for (id, value) in given.iter() {
        let field = format!("{prefix}.{id}");
        let param = descriptor.param(id).ok_or_else(|| {
            invalid(
                at,
                &field,
                format!("is not a parameter of kind `{}`", descriptor.kind_id),
            )
        })?;
        if !value.is_null() || param.is_reference() {
            check_value(state, kinds, owner, param, value, at, &field)?;
        }
    }
    Ok(descriptor
        .params
        .iter()
        .map(|p| {
            let value = given
                .get(&p.id)
                .filter(|v| !v.is_null() || p.is_reference())
                .unwrap_or(&p.default);
            (p.id.clone(), value.clone())
        })
        .collect())
}

/// Applies `source.set_settings` and returns its inverse: the patched parameters'
/// previous values.
fn set_settings(
    state: &mut State,
    kinds: &Kinds,
    source_id: &SourceId,
    patch: &Settings,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let source = state
        .source(source_id)
        .ok_or_else(|| not_found(EntityKind::Source, source_id.as_str()))?;
    let descriptor = match &source.kind {
        SourceKind::Builtin { kind } => kinds.get(kind).ok_or_else(|| {
            invalid(
                at,
                "source_id",
                format!("kind `{kind}` is not available, so its settings can't be checked"),
            )
        })?,
        _ if patch.is_empty() => {
            return Ok(vec![Edit::SourceSetSettings {
                source_id: source_id.clone(),
                patch: Settings::new(),
            }]);
        }
        _ => return Err(invalid(at, "patch", "a `scene` source has no settings")),
    };
    let mut new = Vec::new();
    for (id, value) in patch.iter() {
        let field = format!("patch.{id}");
        let param = descriptor.param(id).ok_or_else(|| {
            invalid(
                at,
                &field,
                format!("is not a parameter of kind `{}`", descriptor.kind_id),
            )
        })?;
        let value = if value.is_null() && !param.is_reference() {
            &param.default
        } else {
            check_value(state, kinds, Some(source_id), param, value, at, &field)?;
            value
        };
        new.push((id.to_owned(), value.clone()));
    }
    let source = state
        .sources
        .get_mut(source_id)
        .ok_or_else(|| not_found(EntityKind::Source, source_id.as_str()))?;
    let old: Settings = new
        .into_iter()
        .map(|(id, value)| {
            let old = source.settings.insert(id.clone(), value);
            (id, old.unwrap_or(Value::Null))
        })
        .collect();
    check_reference_cycles(state, source_id, at, "patch")?;
    Ok(vec![Edit::SourceSetSettings {
        source_id: source_id.clone(),
        patch: old,
    }])
}

/// Checks one settings value for `param` of source `source_id` (`None` for a preset's,
/// or for a filter of the master stage or an output): its type and constraints, that a
/// referenced scene, source or bus exists (`not_found` if not), and that a referenced
/// source produces what the parameter needs. A source may name itself here;
/// [`check_reference_cycles`] rejects that as a cycle.
pub(crate) fn check_value(
    state: &State,
    kinds: &Kinds,
    source_id: Option<&SourceId>,
    param: &ParamDescriptor,
    value: &Value,
    at: usize,
    field: &str,
) -> Result<(), ProtocolError> {
    param
        .check(value)
        .map_err(|reason| invalid(at, field, reason))?;
    match Reference::from_value(value) {
        Some(Reference::Scene { scene_id }) => {
            find_scene(state, &scene_id)?;
            not_the_show_scene(state, &scene_id, at, field)?;
        }
        Some(Reference::Bus { bus_id }) => {
            if state.bus(&bus_id).is_none() {
                return Err(not_found(EntityKind::Bus, bus_id.as_str()));
            }
        }
        Some(Reference::Source { source_id: target }) if Some(&target) != source_id => {
            let referenced = state
                .source(&target)
                .ok_or_else(|| not_found(EntityKind::Source, target.as_str()))?;
            if let ParamType::Source { media: Some(media) } = &param.ty {
                let (video, audio) = match &referenced.kind {
                    SourceKind::Builtin { kind } => kinds
                        .get(kind)
                        .map_or((false, false), |k| (k.video, k.audio)),
                    _ => (true, false),
                };
                let (ok, what) = match media {
                    Media::Video => (video, "video"),
                    Media::Audio => (audio, "audio"),
                    _ => (false, "that media"),
                };
                if !ok {
                    return Err(invalid(
                        at,
                        field,
                        format!("source `{target}` doesn't produce {what}"),
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Rejects a scene or source reference in `source_id`'s settings that closes a cycle,
/// naming the parameter in `field_prefix.<id>`.
fn check_reference_cycles(
    state: &State,
    source_id: &SourceId,
    at: usize,
    field_prefix: &str,
) -> Result<(), ProtocolError> {
    let Some(source) = state.source(source_id) else {
        return Ok(());
    };
    let from = Node::Source(source_id.clone());
    for (param, reference) in source.settings.references() {
        if let Some(to) = deps::reference_node(&reference)
            && let Some(cycle) = deps::cycle(state, &from, &to)
        {
            return Err(invalid(
                at,
                &format!("{field_prefix}.{param}"),
                format!("the reference to {to} would create a cycle: {cycle}"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod placed_keyframe_tests {
    use super::*;

    /// A batch keeps the runtime field, and the collection file does not store it
    /// (ADR-0118). A live-settings copy carries it because it clones the graph.
    #[test]
    fn a_batch_keeps_placed_keyframes_and_the_file_omits_them() {
        let mut graph = Graph::new();
        graph.place_keyframe(SceneId::new("s"), Some(SceneId::new("kf-runtime")));
        graph
            .apply(
                &[Edit::SceneCreate {
                    scene_id: SceneId::new("s"),
                    name: "S".into(),
                    role: None,
                }],
                None,
            )
            .expect("the scene is created");
        assert_eq!(
            graph
                .placed_keyframes()
                .get(&SceneId::new("s"))
                .map(std::string::ToString::to_string),
            Some("kf-runtime".to_owned())
        );
        let json = graph.to_collection_json();
        assert!(
            !json.contains("kf-runtime"),
            "the file stored the runtime field: {json}"
        );
        let copy = graph.with_values(&[]);
        assert_eq!(
            copy.placed_keyframes()
                .get(&SceneId::new("s"))
                .map(std::string::ToString::to_string),
            Some("kf-runtime".to_owned())
        );
    }
}
