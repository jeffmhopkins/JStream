//! Folders, labels and organisation metadata (ADR-0024 §3 and §4): the `folder.*` and
//! `label.*` edits, `scene.set_folder`, `scene.set_meta` and `source.set_meta`.
//!
//! None of it changes rendering, switching or nesting, so none of it is a dependency
//! edge. A folder or label can't be deleted while something sits in or carries it; the
//! blockers are listed here, for the delete check and for `delete.plan`.

use crate::apply::{
    already_exists, blocked, check_id, check_index, check_name, invalid, not_found, wire_index,
};
use crate::model::{Folder, Graph, Label, Source, State};
use jstream_protocol::{
    Blocker, Edit, EntityKind, FolderId, LabelId, LabelMembers, LabelledScene, LabelledTimeline,
    ProtocolError, QueryResult, SceneId, SceneMeta, SceneOptions, SourceId, SourceMeta,
    TimelineInfo, check_color, check_icon,
};
use std::collections::BTreeSet;

/// The labels a new collection starts with: the prototype's four samples
/// (`DEFAULT_META.labels`), as ID, name, colour and icon.
const SAMPLE_LABELS: [(&str, &str, &str, &str); 4] = [
    ("lbl_intro_outro", "Intro / outro", "#E8A33D", "flag"),
    ("lbl_gameplay", "Gameplay", "#4C8DFF", "gamepad"),
    ("lbl_overlay", "Overlay", "#B07CFF", "layers"),
    ("lbl_sponsor", "Sponsor", "#E86BA6", "sparkle"),
];

impl Graph {
    /// This graph with the prototype's four sample labels, Intro / outro, Gameplay,
    /// Overlay and Sponsor, when it has no labels; else unchanged. The revision stays
    /// as it is: they are what a new collection starts with, not an edit, so there is
    /// nothing to undo. They are ordinary labels, which the user can rename or delete.
    #[must_use]
    pub fn with_sample_labels(mut self) -> Graph {
        if self.state.labels.is_empty() {
            self.state.labels = SAMPLE_LABELS
                .iter()
                .map(|(id, name, color, icon)| Label {
                    id: LabelId::new(*id),
                    name: (*name).to_owned(),
                    color: (*color).to_owned(),
                    icon: Some((*icon).to_owned()),
                })
                .collect();
        }
        self
    }
}

/// Applies the organisation edits and returns the edits that undo them. `None` for any
/// other edit.
pub(crate) fn apply(
    state: &mut State,
    edit: &Edit,
    at: usize,
) -> Option<Result<Vec<Edit>, ProtocolError>> {
    Some(match edit {
        Edit::FolderCreate {
            folder_id,
            name,
            parent,
            scene_id,
        } => create_folder(
            state,
            folder_id,
            name,
            parent.as_ref(),
            scene_id.as_ref(),
            at,
        ),
        Edit::FolderRename { folder_id, name } => rename_folder(state, folder_id, name, at),
        Edit::FolderSetParent { folder_id, parent } => {
            set_parent(state, folder_id, parent.as_ref(), at)
        }
        Edit::FolderReorder { folder_id, index } => reorder(
            &mut state.folders,
            |f| &f.id == folder_id,
            *index,
            at,
            "folders",
            || not_found(EntityKind::Folder, folder_id.as_str()),
        )
        .map(|from| {
            vec![Edit::FolderReorder {
                folder_id: folder_id.clone(),
                index: from,
            }]
        }),
        Edit::FolderDelete { folder_id } => delete_folder(state, folder_id, at),
        Edit::SceneSetFolder {
            scene_id,
            folder_id,
        } => set_folder(state, scene_id, folder_id.as_ref(), at),
        Edit::SceneSetMeta { scene_id, meta } => set_scene_meta(state, scene_id, meta, at),
        Edit::SceneSetOptions { scene_id, options } => {
            set_scene_options(state, scene_id, options, at)
        }
        Edit::LabelCreate {
            label_id,
            name,
            color,
            icon,
        } => create_label(state, label_id, name, color, icon.as_deref(), at),
        Edit::LabelUpdate {
            label_id,
            name,
            color,
            icon,
        } => update_label(state, label_id, name, color, icon.as_deref(), at),
        Edit::LabelReorder { label_id, index } => reorder(
            &mut state.labels,
            |l| &l.id == label_id,
            *index,
            at,
            "labels",
            || not_found(EntityKind::Label, label_id.as_str()),
        )
        .map(|from| {
            vec![Edit::LabelReorder {
                label_id: label_id.clone(),
                index: from,
            }]
        }),
        Edit::LabelDelete { label_id } => delete_label(state, label_id, at),
        Edit::SourceSetMeta { source_id, meta } => set_source_meta(state, source_id, meta, at),
        _ => return None,
    })
}

/// A source's metadata in its protocol form.
pub(crate) fn source_meta(source: &Source) -> SourceMeta {
    SourceMeta {
        labels: source.labels.iter().cloned().collect(),
        favourite: source.favourite,
    }
}

/// Everything that stops deleting folder `id`: the scenes filed in it (display order),
/// the timelines filed in it (by scene, then ID; ADR-0222), then the folders inside it
/// (folder order).
pub(crate) fn folder_blockers(state: &State, id: &FolderId) -> Vec<Blocker> {
    let scenes = state
        .scenes
        .iter()
        .filter(|s| s.folder.as_ref() == Some(id))
        .map(|s| Blocker {
            entity: EntityKind::Scene,
            id: s.id.as_str().to_owned(),
            field: "folder".into(),
        });
    let timelines = filed_timelines(state, id).map(|(_, t)| Blocker {
        entity: EntityKind::Timeline,
        id: t.timeline_id.as_str().to_owned(),
        field: "folder".into(),
    });
    let folders = state
        .folders
        .iter()
        .filter(|f| f.parent.as_ref() == Some(id))
        .map(|f| Blocker {
            entity: EntityKind::Folder,
            id: f.id.as_str().to_owned(),
            field: "parent".into(),
        });
    scenes.chain(timelines).chain(folders).collect()
}

/// The timelines filed in folder `id`, by scene in display order then by ID, each with
/// the scene that holds it.
fn filed_timelines<'a>(
    state: &'a State,
    id: &'a FolderId,
) -> impl Iterator<Item = (&'a SceneId, &'a TimelineInfo)> + 'a {
    state.scenes.iter().flat_map(move |scene| {
        scene
            .timelines
            .values()
            .filter(move |t| t.folder.as_ref() == Some(id))
            .map(move |t| (&scene.id, t))
    })
}

/// The scene whose folders can hold scene `si`'s timelines (ADR-0222): its parent for a
/// keyframe scene, else itself.
fn family(state: &State, si: usize) -> SceneId {
    let scene = &state.scenes[si];
    scene.variant_of.clone().unwrap_or_else(|| scene.id.clone())
}

/// Checks that folder `folder_id` exists (`not_found`) and belongs to `owner`: a scene,
/// or the scene list for `None` (`invalid_argument` on `field`).
pub(crate) fn check_folder_owner(
    state: &State,
    folder_id: &FolderId,
    owner: Option<&SceneId>,
    at: usize,
    field: &str,
) -> Result<(), ProtocolError> {
    let folder = &state.folders[folder_index(state, folder_id)?];
    if folder.scene.as_ref() == owner {
        return Ok(());
    }
    let has = |scene: Option<&SceneId>| match scene {
        Some(scene) => format!("scene `{scene}`'s"),
        None => "the scene list's".to_owned(),
    };
    Err(invalid(
        at,
        field,
        format!(
            "folder `{folder_id}` is one of {} folders, and this needs one of {}",
            has(folder.scene.as_ref()),
            has(owner)
        ),
    ))
}

/// Checks the folder a timeline held by scene `scene_id` names (ADR-0222): one of the
/// scene's family's folders, or none.
pub(crate) fn check_timeline_folder(
    state: &State,
    scene_id: &SceneId,
    folder: Option<&FolderId>,
    at: usize,
) -> Result<(), ProtocolError> {
    let (Some(folder), Some(si)) = (folder, state.scene_index(scene_id)) else {
        return Ok(());
    };
    check_folder_owner(
        state,
        folder,
        Some(&family(state, si)),
        at,
        "timeline.folder",
    )
}

/// Takes the folders that belong to `scene_id` out of `state` (ADR-0222: they go with
/// their scene) and returns the edits that put them back, in their places.
pub(crate) fn remove_scene_folders(
    state: &mut State,
    scene_id: &SceneId,
) -> Result<Vec<Edit>, ProtocolError> {
    let mut removed = Vec::new();
    let mut index = 0;
    state.folders.retain(|f| {
        let goes = f.scene.as_ref() == Some(scene_id);
        if goes {
            removed.push((index, f.clone()));
        }
        index += 1;
        !goes
    });
    // Created top level and appended, in their old order, then nested, then each moved
    // back to its index, lowest first, which puts every one where it was.
    let mut edits: Vec<Edit> = removed
        .iter()
        .map(|(_, f)| Edit::FolderCreate {
            folder_id: f.id.clone(),
            name: f.name.clone(),
            parent: None,
            scene_id: Some(scene_id.clone()),
        })
        .collect();
    edits.extend(
        removed
            .iter()
            .filter(|(_, f)| f.parent.is_some())
            .map(|(_, f)| Edit::FolderSetParent {
                folder_id: f.id.clone(),
                parent: f.parent.clone(),
            }),
    );
    for (len, (index, f)) in (state.folders.len()..).zip(&removed) {
        if *index != len {
            edits.push(Edit::FolderReorder {
                folder_id: f.id.clone(),
                index: wire_index(*index)?,
            });
        }
    }
    Ok(edits)
}

/// Everything that stops deleting label `id`: the sources carrying it, by ID, the
/// scenes carrying it, in display order, the hotkey bindings carrying it, by chord, and
/// the timelines carrying it, by scene then ID (ADR-0133).
pub(crate) fn label_blockers(state: &State, id: &LabelId) -> Vec<Blocker> {
    let sources = state
        .sources()
        .filter(|s| s.labels.contains(id))
        .map(|s| Blocker {
            entity: EntityKind::Source,
            id: s.id.as_str().to_owned(),
            field: "labels".into(),
        });
    let scenes = state
        .scenes
        .iter()
        .filter(|s| s.meta.labels.contains(id))
        .map(|s| Blocker {
            entity: EntityKind::Scene,
            id: s.id.as_str().to_owned(),
            field: "labels".into(),
        });
    let hotkeys = state
        .hotkey_labels
        .iter()
        .filter(|(_, labels)| labels.contains(id))
        .map(|(chord, _)| Blocker {
            entity: EntityKind::Hotkey,
            id: chord.as_str().to_owned(),
            field: "labels".into(),
        });
    let timelines = labelled_timelines(state, id).map(|(_, timeline)| Blocker {
        entity: EntityKind::Timeline,
        id: timeline.timeline_id.as_str().to_owned(),
        field: "labels".into(),
    });
    sources
        .chain(scenes)
        .chain(hotkeys)
        .chain(timelines)
        .collect()
}

impl Graph {
    /// The `label.members` result for label `id` (ADR-0133): the scenes carrying it,
    /// keyframe scenes among them, in display order; the sources, by ID; the hotkey
    /// bindings, by chord; and the timelines, by scene then ID. `not_found` if there is
    /// no such label.
    pub fn label_members(&self, id: &LabelId) -> Result<QueryResult, ProtocolError> {
        let state = &self.state;
        let label = &state.labels[label_index(state, id)?];
        let scenes = state
            .scenes
            .iter()
            .filter(|s| s.meta.labels.contains(id))
            .map(|s| LabelledScene {
                scene_id: s.id.clone(),
                name: s.name.clone(),
                variant_of: s.variant_of.clone(),
            })
            .collect();
        let sources = state
            .sources()
            .filter(|s| s.labels.contains(id))
            .map(|s| s.id.clone())
            .collect();
        let hotkeys = state
            .hotkeys()
            .filter(|(chord, _)| {
                state
                    .hotkey_labels
                    .get(*chord)
                    .is_some_and(|l| l.contains(id))
            })
            .map(|(chord, action)| state.binding(chord, action))
            .collect();
        let timelines = labelled_timelines(state, id)
            .map(|(scene_id, timeline)| LabelledTimeline {
                timeline_id: timeline.timeline_id.clone(),
                name: timeline.name.clone(),
                scene_id: scene_id.clone(),
            })
            .collect();
        Ok(QueryResult::LabelMembers {
            rev: self.rev,
            members: LabelMembers {
                label: label.to_info(),
                scenes,
                sources,
                hotkeys,
                timelines,
            },
        })
    }
}

/// The timelines carrying label `id`, by scene in display order then by ID, each with
/// the scene that holds it.
pub(crate) fn labelled_timelines<'a>(
    state: &'a State,
    id: &'a LabelId,
) -> impl Iterator<Item = (&'a SceneId, &'a TimelineInfo)> + 'a {
    state.scenes.iter().flat_map(move |scene| {
        scene
            .timelines
            .values()
            .filter(move |t| t.labels.contains(id))
            .map(move |t| (&scene.id, t))
    })
}

/// The `delete.plan` edits for folder `id`: what sits in it moves up to its parent,
/// scenes first, then the folder's delete. `not_found` if there is no such folder.
pub(crate) fn folder_plan(state: &State, id: &FolderId) -> Result<Vec<Edit>, ProtocolError> {
    let parent = state
        .folder(id)
        .ok_or_else(|| not_found(EntityKind::Folder, id.as_str()))?
        .parent
        .clone();
    let mut edits: Vec<Edit> = folder_blockers(state, id)
        .into_iter()
        .filter_map(|blocker| match blocker.entity {
            EntityKind::Scene => Some(Edit::SceneSetFolder {
                scene_id: SceneId::new(blocker.id),
                folder_id: parent.clone(),
            }),
            EntityKind::Timeline => {
                let (scene_id, timeline) =
                    state.timeline(&jstream_protocol::TimelineId::new(blocker.id))?;
                Some(Edit::TimelineSet {
                    scene_id: scene_id.id.clone(),
                    timeline: TimelineInfo {
                        folder: parent.clone(),
                        ..timeline.clone()
                    },
                })
            }
            _ => Some(Edit::FolderSetParent {
                folder_id: FolderId::new(blocker.id),
                parent: parent.clone(),
            }),
        })
        .collect();
    edits.push(Edit::FolderDelete {
        folder_id: id.clone(),
    });
    Ok(edits)
}

/// The `delete.plan` edits for label `id`: each source, then each scene, carrying it
/// keeps its other metadata without it, each hotkey binding and then each timeline
/// carrying it keeps its other labels (ADR-0133), then the label's delete. `not_found` if there
/// is no such label.
pub(crate) fn label_plan(state: &State, id: &LabelId) -> Result<Vec<Edit>, ProtocolError> {
    label_index(state, id)?;
    let sources = state
        .sources()
        .filter(|s| s.labels.contains(id))
        .map(|source| {
            let mut meta = source_meta(source);
            meta.labels.retain(|l| l != id);
            Edit::SourceSetMeta {
                source_id: source.id.clone(),
                meta,
            }
        });
    let scenes = state
        .scenes
        .iter()
        .filter(|s| s.meta.labels.contains(id))
        .map(|scene| {
            let mut meta = scene.meta.clone();
            meta.labels.retain(|l| l != id);
            Edit::SceneSetMeta {
                scene_id: scene.id.clone(),
                meta,
            }
        });
    let hotkeys = state
        .hotkey_labels
        .iter()
        .filter(|(_, labels)| labels.contains(id))
        .map(|(chord, labels)| Edit::HotkeySetLabels {
            chord: chord.clone(),
            labels: labels.iter().filter(|l| *l != id).cloned().collect(),
        });
    let timelines = labelled_timelines(state, id).map(|(scene_id, timeline)| {
        let mut timeline = timeline.clone();
        timeline.labels.retain(|l| l != id);
        Edit::TimelineSet {
            scene_id: scene_id.clone(),
            timeline,
        }
    });
    let mut edits: Vec<Edit> = sources
        .chain(scenes)
        .chain(hotkeys)
        .chain(timelines)
        .collect();
    edits.push(Edit::LabelDelete {
        label_id: id.clone(),
    });
    Ok(edits)
}

/// Moves the entry matching `is` to `index` in `list` and returns its old index, or
/// `missing()` if no entry matches.
fn reorder<T>(
    list: &mut Vec<T>,
    is: impl Fn(&T) -> bool,
    index: u32,
    at: usize,
    what: &str,
    missing: impl FnOnce() -> ProtocolError,
) -> Result<u32, ProtocolError> {
    let from = list.iter().position(is).ok_or_else(missing)?;
    let to = check_index(index, list.len(), at, what)?;
    let entry = list.remove(from);
    list.insert(to, entry);
    wire_index(from)
}

fn folder_index(state: &State, id: &FolderId) -> Result<usize, ProtocolError> {
    state
        .folders
        .iter()
        .position(|f| &f.id == id)
        .ok_or_else(|| not_found(EntityKind::Folder, id.as_str()))
}

fn label_index(state: &State, id: &LabelId) -> Result<usize, ProtocolError> {
    state
        .labels
        .iter()
        .position(|l| &l.id == id)
        .ok_or_else(|| not_found(EntityKind::Label, id.as_str()))
}

fn create_folder(
    state: &mut State,
    id: &FolderId,
    name: &str,
    parent: Option<&FolderId>,
    scene: Option<&SceneId>,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    check_id(id.as_str(), at, "folder_id")?;
    check_name(name, at)?;
    if state.folder(id).is_some() {
        return Err(already_exists(EntityKind::Folder, id.as_str()));
    }
    // A scene's folders hold its keyframe scenes and timelines (ADR-0222), so a keyframe
    // scene, which has neither of its own, has none.
    if let Some(scene_id) = scene {
        let si = state
            .scene_index(scene_id)
            .ok_or_else(|| not_found(EntityKind::Scene, scene_id.as_str()))?;
        if let Some(parent) = &state.scenes[si].variant_of {
            return Err(invalid(
                at,
                "scene_id",
                format!(
                    "scene `{scene_id}` is a keyframe scene of `{parent}`: its folders are its parent's"
                ),
            ));
        }
    }
    if let Some(parent) = parent {
        check_folder_owner(state, parent, scene, at, "parent")?;
    }
    state.folders.push(Folder {
        id: id.clone(),
        name: name.to_owned(),
        parent: parent.cloned(),
        scene: scene.cloned(),
    });
    Ok(vec![Edit::FolderDelete {
        folder_id: id.clone(),
    }])
}

fn rename_folder(
    state: &mut State,
    id: &FolderId,
    name: &str,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let fi = folder_index(state, id)?;
    check_name(name, at)?;
    let old = std::mem::replace(&mut state.folders[fi].name, name.to_owned());
    Ok(vec![Edit::FolderRename {
        folder_id: id.clone(),
        name: old,
    }])
}

fn set_parent(
    state: &mut State,
    id: &FolderId,
    parent: Option<&FolderId>,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let fi = folder_index(state, id)?;
    if let Some(parent) = parent {
        let scene = state.folders[fi].scene.clone();
        check_folder_owner(state, parent, scene.as_ref(), at, "parent")?;
        // Walk up from the new parent: reaching the folder means it would sit inside
        // itself. Parents always exist and never loop, so the walk ends.
        let mut path = vec![parent.clone()];
        let mut at_folder = Some(parent.clone());
        while let Some(current) = at_folder {
            if &current == id {
                let chain: Vec<String> = path.iter().rev().map(|f| format!("`{f}`")).collect();
                return Err(invalid(
                    at,
                    "parent",
                    format!(
                        "folder `{id}` would sit inside itself: {} -> `{id}`",
                        chain.join(" -> ")
                    ),
                ));
            }
            at_folder = state.folder(&current).and_then(|f| f.parent.clone());
            if let Some(next) = &at_folder {
                path.push(next.clone());
            }
        }
    }
    let old = std::mem::replace(&mut state.folders[fi].parent, parent.cloned());
    Ok(vec![Edit::FolderSetParent {
        folder_id: id.clone(),
        parent: old,
    }])
}

fn delete_folder(state: &mut State, id: &FolderId, at: usize) -> Result<Vec<Edit>, ProtocolError> {
    let fi = folder_index(state, id)?;
    let blockers = folder_blockers(state, id);
    if !blockers.is_empty() {
        return Err(blocked(
            at,
            "folder_id",
            &format!("folder `{id}`"),
            blockers,
        ));
    }
    let folder = state.folders.remove(fi);
    let mut inverse = vec![Edit::FolderCreate {
        folder_id: folder.id.clone(),
        name: folder.name,
        parent: folder.parent,
        scene_id: folder.scene,
    }];
    // Re-created folders are appended, so only a folder that wasn't last moves back.
    if fi != state.folders.len() {
        inverse.push(Edit::FolderReorder {
            folder_id: folder.id,
            index: wire_index(fi)?,
        });
    }
    Ok(inverse)
}

fn set_folder(
    state: &mut State,
    scene_id: &SceneId,
    folder_id: Option<&FolderId>,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let si = state
        .scene_index(scene_id)
        .ok_or_else(|| not_found(EntityKind::Scene, scene_id.as_str()))?;
    // A keyframe scene sits under its parent, so only in one of its parent's folders
    // (ADR-0222); any other scene only in a folder of the scene list.
    if let Some(folder_id) = folder_id {
        let owner = state.scenes[si].variant_of.clone();
        check_folder_owner(state, folder_id, owner.as_ref(), at, "folder_id")?;
    }
    let old = std::mem::replace(&mut state.scenes[si].folder, folder_id.cloned());
    Ok(vec![Edit::SceneSetFolder {
        scene_id: scene_id.clone(),
        folder_id: old,
    }])
}

fn set_scene_options(
    state: &mut State,
    scene_id: &SceneId,
    options: &SceneOptions,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let si = state
        .scene_index(scene_id)
        .ok_or_else(|| not_found(EntityKind::Scene, scene_id.as_str()))?;
    if let Some((name, reason)) = options.problem() {
        return Err(invalid(at, name, reason));
    }
    if options.background.is_some() && state.scenes[si].variant_of().is_some() {
        return Err(invalid(
            at,
            "background",
            "a keyframe scene shows its parent's background",
        ));
    }
    if options.keep_warm && state.scenes[si].variant_of().is_some() {
        return Err(invalid(
            at,
            "keep_warm",
            "a keyframe scene is shown through its parent, which is the one kept warm",
        ));
    }
    if options.reflections && state.scenes[si].variant_of().is_some() {
        return Err(invalid(
            at,
            "reflections",
            "a keyframe scene is drawn as its parent, whose reflections it shows",
        ));
    }
    if options.resolution.is_some() && state.scenes[si].variant_of().is_some() {
        return Err(invalid(
            at,
            "resolution",
            "a keyframe scene is drawn as its parent, whose resolution it has",
        ));
    }
    if options.size.is_some() && state.scenes[si].variant_of().is_some() {
        return Err(invalid(
            at,
            "size",
            "a keyframe scene is drawn as its parent, whose size it has",
        ));
    }
    let old = std::mem::replace(&mut state.scenes[si].options, options.clone());
    Ok(vec![Edit::SceneSetOptions {
        scene_id: scene_id.clone(),
        options: old,
    }])
}

fn set_scene_meta(
    state: &mut State,
    scene_id: &SceneId,
    meta: &SceneMeta,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let si = state
        .scene_index(scene_id)
        .ok_or_else(|| not_found(EntityKind::Scene, scene_id.as_str()))?;
    if let Some((name, reason)) = meta.problem() {
        return Err(invalid(at, name, reason));
    }
    let labels = checked_labels(state, &meta.labels, at)?;
    let meta = SceneMeta {
        labels: labels.into_iter().collect(),
        ..meta.clone()
    };
    let old = std::mem::replace(&mut state.scenes[si].meta, meta);
    Ok(vec![Edit::SceneSetMeta {
        scene_id: scene_id.clone(),
        meta: old,
    }])
}

/// Checks a label's name, colour and icon.
fn check_label(
    name: &str,
    color: &str,
    icon: Option<&str>,
    at: usize,
) -> Result<(), ProtocolError> {
    check_name(name, at)?;
    check_color(color).map_err(|reason| invalid(at, "color", reason))?;
    if let Some(icon) = icon {
        check_icon(icon).map_err(|reason| invalid(at, "icon", reason))?;
    }
    Ok(())
}

fn create_label(
    state: &mut State,
    id: &LabelId,
    name: &str,
    color: &str,
    icon: Option<&str>,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    check_id(id.as_str(), at, "label_id")?;
    if state.label(id).is_some() {
        return Err(already_exists(EntityKind::Label, id.as_str()));
    }
    check_label(name, color, icon, at)?;
    state.labels.push(Label {
        id: id.clone(),
        name: name.to_owned(),
        color: color.to_owned(),
        icon: icon.map(str::to_owned),
    });
    Ok(vec![Edit::LabelDelete {
        label_id: id.clone(),
    }])
}

fn update_label(
    state: &mut State,
    id: &LabelId,
    name: &str,
    color: &str,
    icon: Option<&str>,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    let li = label_index(state, id)?;
    check_label(name, color, icon, at)?;
    let label = &mut state.labels[li];
    let old = Edit::LabelUpdate {
        label_id: id.clone(),
        name: std::mem::replace(&mut label.name, name.to_owned()),
        color: std::mem::replace(&mut label.color, color.to_owned()),
        icon: std::mem::replace(&mut label.icon, icon.map(str::to_owned)),
    };
    Ok(vec![old])
}

fn delete_label(state: &mut State, id: &LabelId, at: usize) -> Result<Vec<Edit>, ProtocolError> {
    let li = label_index(state, id)?;
    let blockers = label_blockers(state, id);
    if !blockers.is_empty() {
        return Err(blocked(at, "label_id", &format!("label `{id}`"), blockers));
    }
    let label = state.labels.remove(li);
    let mut inverse = vec![Edit::LabelCreate {
        label_id: label.id.clone(),
        name: label.name,
        color: label.color,
        icon: label.icon,
    }];
    if li != state.labels.len() {
        inverse.push(Edit::LabelReorder {
            label_id: label.id,
            index: wire_index(li)?,
        });
    }
    Ok(inverse)
}

/// The labels `labels` as a set ordered by ID: `not_found` for a label that doesn't
/// exist, `invalid_argument` for one listed twice.
pub(crate) fn checked_labels(
    state: &State,
    labels: &[LabelId],
    at: usize,
) -> Result<BTreeSet<LabelId>, ProtocolError> {
    checked_labels_in(state, labels, at, "labels")
}

/// [`checked_labels`], naming `field` in an `invalid_argument`.
pub(crate) fn checked_labels_in(
    state: &State,
    labels: &[LabelId],
    at: usize,
    field: &str,
) -> Result<BTreeSet<LabelId>, ProtocolError> {
    let mut set = BTreeSet::new();
    for label in labels {
        label_index(state, label)?;
        if !set.insert(label.clone()) {
            return Err(invalid(
                at,
                field,
                format!("label `{label}` is listed more than once"),
            ));
        }
    }
    Ok(set)
}

fn set_source_meta(
    state: &mut State,
    source_id: &SourceId,
    meta: &SourceMeta,
    at: usize,
) -> Result<Vec<Edit>, ProtocolError> {
    if state.source(source_id).is_none() {
        return Err(not_found(EntityKind::Source, source_id.as_str()));
    }
    let labels = checked_labels(state, &meta.labels, at)?;
    let source = state
        .sources
        .get_mut(source_id)
        .ok_or_else(|| not_found(EntityKind::Source, source_id.as_str()))?;
    let old = source_meta(source);
    source.labels = labels;
    source.favourite = meta.favourite;
    Ok(vec![Edit::SourceSetMeta {
        source_id: source_id.clone(),
        meta: old,
    }])
}

#[cfg(test)]
mod tests {
    use super::check_label;
    use crate::{Graph, Label};
    use jstream_protocol::{
        DeleteTarget, Edit, EntityKind, FolderId, LabelId, ProtocolError, Query, QueryResult, Rev,
        SceneId, SceneMeta, SourceId, SourceKind, SourceMeta,
    };

    fn folder(id: &str, parent: Option<&str>) -> Edit {
        Edit::FolderCreate {
            scene_id: None,
            folder_id: FolderId::new(id),
            name: format!("Folder {id}"),
            parent: parent.map(FolderId::new),
        }
    }

    fn label(id: &str) -> Edit {
        Edit::LabelCreate {
            label_id: LabelId::new(id),
            name: format!("Label {id}"),
            color: "#ff8800".into(),
            icon: None,
        }
    }

    fn scene(id: &str) -> Edit {
        Edit::SceneCreate {
            scene_id: SceneId::new(id),
            name: format!("Scene {id}"),
            role: None,
        }
    }

    fn file(scene: &str, folder: Option<&str>) -> Edit {
        Edit::SceneSetFolder {
            scene_id: SceneId::new(scene),
            folder_id: folder.map(FolderId::new),
        }
    }

    fn scene_source(id: &str, scene: &str) -> Edit {
        Edit::SourceCreate {
            source_id: SourceId::new(id),
            name: format!("Source {id}"),
            kind: SourceKind::Scene {
                scene_id: SceneId::new(scene),
            },
            settings: Default::default(),
            duplicated_from: None,
        }
    }

    fn tag(source: &str, labels: &[&str], favourite: bool) -> Edit {
        Edit::SourceSetMeta {
            source_id: SourceId::new(source),
            meta: SourceMeta {
                labels: labels.iter().map(|l| LabelId::new(*l)).collect(),
                favourite,
            },
        }
    }

    /// Applies `edits` as one batch and checks that its inverse restores the state.
    fn apply_ok(graph: &mut Graph, edits: Vec<Edit>) {
        let before = graph.clone();
        let applied = graph.apply(&edits, None).expect("applies");
        let mut undone = graph.clone();
        undone
            .apply(&applied.inverse.edits, None)
            .expect("inverse applies");
        assert_eq!(undone.state(), before.state(), "inverse of {edits:?}");
    }

    fn apply_err(graph: &mut Graph, edits: Vec<Edit>) -> ProtocolError {
        let before = graph.clone();
        let error = graph.apply(&edits, None).expect_err("is refused");
        assert_eq!(graph, &before, "a refused batch changed the graph");
        error
    }

    fn field(error: ProtocolError) -> String {
        match error {
            ProtocolError::InvalidArgument { field, .. } => field,
            other => panic!("expected invalid_argument, got {other:?}"),
        }
    }

    /// Folders `top` > `mid` > `leaf`, and `side`; scenes `a` in `mid` and `b` in none;
    /// labels `red` then `blue`; scene source `sa` carrying both.
    fn fixture() -> Graph {
        let mut graph = Graph::new();
        apply_ok(
            &mut graph,
            vec![
                folder("top", None),
                folder("mid", Some("top")),
                folder("leaf", Some("mid")),
                folder("side", None),
                scene("a"),
                scene("b"),
                file("a", Some("mid")),
                label("red"),
                label("blue"),
                scene_source("sa", "a"),
                tag("sa", &["red", "blue"], true),
            ],
        );
        graph
    }

    #[test]
    fn state_get_reports_folders_labels_and_metadata() {
        let graph = fixture();
        let Some(Ok(QueryResult::StateGet {
            folders,
            labels,
            scenes,
            sources,
            ..
        })) = graph.query(&Query::StateGet)
        else {
            panic!("state.get answers");
        };
        let order: Vec<_> = folders.iter().map(|f| f.folder_id.as_str()).collect();
        assert_eq!(order, ["top", "mid", "leaf", "side"]);
        assert_eq!(folders[2].parent, Some(FolderId::new("mid")));
        let order: Vec<_> = labels.iter().map(|l| l.label_id.as_str()).collect();
        assert_eq!(order, ["red", "blue"]);
        assert_eq!(scenes[0].folder, Some(FolderId::new("mid")));
        assert_eq!(scenes[1].folder, None);
        // Labels are stored ordered by ID, whatever order they were sent in.
        assert_eq!(
            sources[0].meta.labels,
            [LabelId::new("blue"), LabelId::new("red")]
        );
        assert!(sources[0].meta.favourite);
    }

    #[test]
    fn a_folder_cannot_sit_inside_itself() {
        let mut graph = fixture();
        for parent in ["top", "mid", "leaf"] {
            let error = apply_err(
                &mut graph,
                vec![Edit::FolderSetParent {
                    folder_id: FolderId::new("top"),
                    parent: Some(FolderId::new(parent)),
                }],
            );
            assert_eq!(field(error), "edits.0.parent", "{parent}");
        }
        // Moving a subtree elsewhere, or to the top level, is fine and undoes exactly.
        apply_ok(
            &mut graph,
            vec![
                Edit::FolderSetParent {
                    folder_id: FolderId::new("mid"),
                    parent: Some(FolderId::new("side")),
                },
                Edit::FolderSetParent {
                    folder_id: FolderId::new("leaf"),
                    parent: None,
                },
            ],
        );
    }

    #[test]
    fn missing_folders_and_labels_are_not_found() {
        let mut graph = fixture();
        let missing = |entity, id: &str| ProtocolError::NotFound {
            entity,
            id: id.into(),
        };
        assert_eq!(
            apply_err(&mut graph, vec![folder("x", Some("nope"))]),
            missing(EntityKind::Folder, "nope")
        );
        assert_eq!(
            apply_err(&mut graph, vec![file("a", Some("nope"))]),
            missing(EntityKind::Folder, "nope")
        );
        assert_eq!(
            apply_err(&mut graph, vec![tag("sa", &["nope"], false)]),
            missing(EntityKind::Label, "nope")
        );
        assert_eq!(
            apply_err(
                &mut graph,
                vec![Edit::LabelDelete {
                    label_id: LabelId::new("nope"),
                }]
            ),
            missing(EntityKind::Label, "nope")
        );
        assert_eq!(
            apply_err(&mut graph, vec![folder("top", None)]),
            ProtocolError::AlreadyExists {
                entity: EntityKind::Folder,
                id: "top".into(),
            }
        );
    }

    #[test]
    fn values_are_checked() {
        let mut graph = fixture();
        let bad_label = Edit::LabelCreate {
            label_id: LabelId::new("x"),
            name: "X".into(),
            color: "orange".into(),
            icon: None,
        };
        assert_eq!(
            field(apply_err(&mut graph, vec![bad_label])),
            "edits.0.color"
        );
        let bad_icon = Edit::LabelUpdate {
            label_id: LabelId::new("red"),
            name: "Red".into(),
            color: "#ff0000".into(),
            icon: Some("x".repeat(65)),
        };
        assert_eq!(field(apply_err(&mut graph, vec![bad_icon])), "edits.0.icon");
        let bad_meta = Edit::SceneSetMeta {
            scene_id: SceneId::new("a"),
            meta: SceneMeta {
                color: Some("#12345".into()),
                ..SceneMeta::default()
            },
        };
        assert_eq!(
            field(apply_err(&mut graph, vec![bad_meta])),
            "edits.0.color"
        );
        assert_eq!(
            field(apply_err(
                &mut graph,
                vec![tag("sa", &["red", "red"], false)]
            )),
            "edits.0.labels"
        );
        assert_eq!(
            field(apply_err(
                &mut graph,
                vec![folder("x", None), folder("", None)]
            )),
            "edits.1.folder_id"
        );
    }

    #[test]
    fn a_folder_or_label_in_use_cannot_be_deleted_and_the_plan_clears_it() {
        let mut graph = fixture();
        let delete_mid = Edit::FolderDelete {
            folder_id: FolderId::new("mid"),
        };
        match apply_err(&mut graph, vec![delete_mid.clone()]) {
            ProtocolError::InvalidArgument { blockers, .. } => {
                let found: Vec<_> = blockers
                    .iter()
                    .map(|b| (b.entity, b.id.as_str(), b.field.as_str()))
                    .collect();
                assert_eq!(
                    found,
                    [
                        (EntityKind::Scene, "a", "folder"),
                        (EntityKind::Folder, "leaf", "parent")
                    ]
                );
            }
            other => panic!("expected blockers, got {other:?}"),
        }
        let Ok(QueryResult::DeletePlan { edits, .. }) = graph.delete_plan(&DeleteTarget::Folder {
            folder_id: FolderId::new("mid"),
        }) else {
            panic!("plans");
        };
        assert_eq!(
            edits,
            [
                file("a", Some("top")),
                Edit::FolderSetParent {
                    folder_id: FolderId::new("leaf"),
                    parent: Some(FolderId::new("top")),
                },
                delete_mid,
            ]
        );
        apply_ok(&mut graph, edits);

        let Ok(QueryResult::DeletePlan { edits, .. }) = graph.delete_plan(&DeleteTarget::Label {
            label_id: LabelId::new("red"),
        }) else {
            panic!("plans");
        };
        assert_eq!(
            edits,
            [
                tag("sa", &["blue"], true),
                Edit::LabelDelete {
                    label_id: LabelId::new("red"),
                },
            ]
        );
        apply_ok(&mut graph, edits);
    }

    #[test]
    fn a_new_collection_gets_the_sample_labels_only_when_it_has_none() {
        let seeded = Graph::new().with_sample_labels();
        assert_eq!(seeded.rev(), Rev::default(), "seeding is not an edit");
        let names: Vec<_> = seeded.state().labels().iter().map(Label::name).collect();
        assert_eq!(names, ["Intro / outro", "Gameplay", "Overlay", "Sponsor"]);
        for label in seeded.state().labels() {
            check_label(label.name(), label.color(), label.icon(), 0).expect("a valid label");
        }
        // They are ordinary labels: one can be deleted like any other.
        let mut graph = seeded.clone();
        apply_ok(
            &mut graph,
            vec![Edit::LabelDelete {
                label_id: LabelId::new("lbl_sponsor"),
            }],
        );
        // A graph that has labels keeps its own.
        let mine = fixture();
        assert_eq!(mine.clone().with_sample_labels(), mine);
    }

    #[test]
    fn scenes_carry_labels_that_block_a_delete_until_the_plan_clears_them() {
        let mut graph = fixture();
        let set = |labels: &[&str]| Edit::SceneSetMeta {
            scene_id: SceneId::new("b"),
            meta: SceneMeta {
                labels: labels.iter().map(|l| LabelId::new(*l)).collect(),
                favourite: true,
                ..SceneMeta::default()
            },
        };
        assert!(matches!(
            apply_err(&mut graph, vec![set(&["nope"])]),
            ProtocolError::NotFound { .. }
        ));
        assert_eq!(
            field(apply_err(&mut graph, vec![set(&["red", "red"])])),
            "edits.0.labels"
        );
        // Stored ordered by ID, whatever order they were sent in.
        apply_ok(&mut graph, vec![set(&["red", "blue"])]);
        let Some(Ok(QueryResult::StateGet { scenes, .. })) = graph.query(&Query::StateGet) else {
            panic!("state.get answers");
        };
        assert_eq!(
            scenes[1].meta.labels,
            [LabelId::new("blue"), LabelId::new("red")]
        );

        let delete_red = Edit::LabelDelete {
            label_id: LabelId::new("red"),
        };
        match apply_err(&mut graph, vec![delete_red.clone()]) {
            ProtocolError::InvalidArgument { blockers, .. } => {
                let found: Vec<_> = blockers
                    .iter()
                    .map(|b| (b.entity, b.id.as_str(), b.field.as_str()))
                    .collect();
                assert_eq!(
                    found,
                    [
                        (EntityKind::Source, "sa", "labels"),
                        (EntityKind::Scene, "b", "labels")
                    ]
                );
            }
            other => panic!("expected blockers, got {other:?}"),
        }
        let Ok(QueryResult::DeletePlan { edits, .. }) = graph.delete_plan(&DeleteTarget::Label {
            label_id: LabelId::new("red"),
        }) else {
            panic!("plans");
        };
        assert_eq!(
            edits,
            [tag("sa", &["blue"], true), set(&["blue"]), delete_red]
        );
        apply_ok(&mut graph, edits);
    }

    #[test]
    fn deleting_a_filed_scene_or_tagged_source_undoes_exactly() {
        let mut graph = fixture();
        apply_ok(
            &mut graph,
            vec![Edit::SceneSetMeta {
                scene_id: SceneId::new("a"),
                meta: SceneMeta {
                    labels: vec![LabelId::new("red")],
                    icon: Some("star".into()),
                    color: Some("#00aa00".into()),
                    favourite: true,
                    show_in_multiview: false,
                },
            }],
        );
        // `apply_ok` checks each inverse restores the folder, metadata and labels.
        apply_ok(
            &mut graph,
            vec![
                Edit::SourceDelete {
                    source_id: SourceId::new("sa"),
                },
                Edit::SceneDelete {
                    scene_id: SceneId::new("a"),
                },
            ],
        );
        // Deleting the middle folder and label puts them back in place.
        apply_ok(
            &mut graph,
            vec![
                Edit::FolderDelete {
                    folder_id: FolderId::new("side"),
                },
                Edit::LabelReorder {
                    label_id: LabelId::new("blue"),
                    index: 0,
                },
            ],
        );
    }

    #[test]
    fn a_duplicate_copies_the_labels_and_favourite() {
        let mut graph = fixture();
        apply_ok(
            &mut graph,
            vec![Edit::SourceDuplicate {
                source_id: SourceId::new("sa"),
                new_source_id: SourceId::new("sa2"),
                name: "Copy".into(),
            }],
        );
        let copy = graph.state().source(&SourceId::new("sa2")).expect("copied");
        assert_eq!(copy.labels().len(), 2);
        assert!(copy.favourite());
    }

    /// ADR-0133: hotkey bindings and timelines carry labels, checked as a source's
    /// are; `label.members` lists everything carrying one; deleting a label is blocked
    /// by them and its plan clears them; and a binding's labels go and come back with it.
    #[test]
    fn hotkeys_and_timelines_carry_labels() {
        use jstream_protocol::{
            Action, Chord, HotkeyBinding, LabelledScene, LabelledTimeline, TimelineId,
            TimelineInfo, TimelineLoop,
        };
        let ids = |l: &[&str]| l.iter().map(|l| LabelId::new(*l)).collect::<Vec<_>>();
        let switch_b = Action::SceneSwitch {
            scene_id: SceneId::new("b"),
            preset_id: None,
            via: Vec::new(),
        };
        let set_labels = |chord: &str, labels: &[&str]| Edit::HotkeySetLabels {
            chord: Chord::new(chord),
            labels: ids(labels),
        };
        let timeline = |labels: &[&str]| Edit::TimelineSet {
            scene_id: SceneId::new("a"),
            timeline: TimelineInfo {
                folder: None,
                lanes: Vec::new(),
                starts: Vec::new(),
                stops: Vec::new(),
                labels: ids(labels),
                timeline_id: TimelineId::new("t1"),
                name: "Cues".into(),
                duration_ms: 1000,
                looping: TimelineLoop::Once,
                cues: Vec::new(),
            },
        };
        let mut graph = fixture();
        apply_ok(
            &mut graph,
            vec![
                Edit::HotkeySet {
                    chord: Chord::new("F1"),
                    action: switch_b.clone(),
                },
                set_labels("F1", &["red", "blue"]),
                timeline(&["red"]),
                Edit::SceneSetMeta {
                    scene_id: SceneId::new("a"),
                    meta: SceneMeta {
                        labels: ids(&["red"]),
                        ..SceneMeta::default()
                    },
                },
            ],
        );
        let bound =
            HotkeyBinding::new(Chord::new("F1"), &switch_b).with_labels(ids(&["blue", "red"]));
        assert_eq!(
            graph.state().hotkey_bindings(),
            std::slice::from_ref(&bound)
        );

        // Checked as a source's labels are.
        assert_eq!(
            field(apply_err(
                &mut graph,
                vec![set_labels("F1", &["red", "red"])]
            )),
            "edits.0.labels"
        );
        assert_eq!(
            field(apply_err(&mut graph, vec![timeline(&["red", "red"])])),
            "edits.0.timeline.labels"
        );
        assert!(matches!(
            apply_err(&mut graph, vec![set_labels("F1", &["green"])]),
            ProtocolError::NotFound { .. }
        ));
        assert!(matches!(
            apply_err(&mut graph, vec![timeline(&["green"])]),
            ProtocolError::NotFound { .. }
        ));
        assert!(matches!(
            apply_err(&mut graph, vec![set_labels("F2", &["red"])]),
            ProtocolError::NotFound { .. }
        ));

        let Some(Ok(QueryResult::LabelMembers { members, .. })) =
            graph.query(&Query::LabelMembers {
                label_id: LabelId::new("red"),
            })
        else {
            panic!("lists the members");
        };
        assert_eq!(
            members.scenes,
            [LabelledScene {
                scene_id: SceneId::new("a"),
                name: "Scene a".into(),
                variant_of: None,
            }]
        );
        assert_eq!(members.sources, [SourceId::new("sa")]);
        assert_eq!(members.hotkeys, std::slice::from_ref(&bound));
        assert_eq!(
            members.timelines,
            [LabelledTimeline {
                timeline_id: TimelineId::new("t1"),
                name: "Cues".into(),
                scene_id: SceneId::new("a"),
            }]
        );
        assert!(matches!(
            graph.query(&Query::LabelMembers {
                label_id: LabelId::new("green"),
            }),
            Some(Err(ProtocolError::NotFound { .. }))
        ));

        // Deleting the label is blocked by each, and its plan clears each.
        let delete_red = Edit::LabelDelete {
            label_id: LabelId::new("red"),
        };
        match apply_err(&mut graph, vec![delete_red.clone()]) {
            ProtocolError::InvalidArgument { blockers, .. } => {
                let found: Vec<_> = blockers.iter().map(|b| (b.entity, b.id.as_str())).collect();
                assert_eq!(
                    found,
                    [
                        (EntityKind::Source, "sa"),
                        (EntityKind::Scene, "a"),
                        (EntityKind::Hotkey, "F1"),
                        (EntityKind::Timeline, "t1"),
                    ]
                );
            }
            other => panic!("expected blockers, got {other:?}"),
        }
        let Ok(QueryResult::DeletePlan { edits, .. }) = graph.delete_plan(&DeleteTarget::Label {
            label_id: LabelId::new("red"),
        }) else {
            panic!("plans");
        };
        assert_eq!(edits[2], set_labels("F1", &["blue"]));
        assert_eq!(edits[3], timeline(&[]));
        assert_eq!(edits.last(), Some(&delete_red));
        let mut planned = graph.clone();
        apply_ok(&mut planned, edits);

        // A cleared binding, or one its target's delete takes, takes its labels with it
        // and gets them back on undo (`apply_ok` checks the inverse).
        let mut cleared = graph.clone();
        apply_ok(
            &mut cleared,
            vec![Edit::HotkeyClear {
                action: None,
                chord: Chord::new("F1"),
            }],
        );
        assert!(cleared.state().hotkey_labels(&Chord::new("F1")).is_empty());
        let mut deleted = graph.clone();
        let applied = deleted
            .apply(
                &[Edit::SceneDelete {
                    scene_id: SceneId::new("b"),
                }],
                None,
            )
            .expect("deletes");
        assert_eq!(applied.removed_hotkeys, [bound]);
        deleted.apply(&applied.inverse.edits, None).expect("undoes");
        assert_eq!(deleted.state(), graph.state());
        // An empty list removes them.
        apply_ok(&mut graph, vec![set_labels("F1", &[])]);
        assert!(graph.state().hotkey_labels(&Chord::new("F1")).is_empty());
    }
}
