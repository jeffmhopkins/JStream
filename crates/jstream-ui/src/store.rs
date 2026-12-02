//! The UI's copy of the engine's state, shared by every panel: the collection as
//! `state.get` last reported it (a keyframe scene with its parent's items, its
//! overrides applied), the program scene, what is selected, the sources' sizes
//! (`source.sizes` and `source.size_changed`) and the kind descriptors read so far. The
//! app keeps it current from the session's events; panels
//! read it reactively and change the engine only through calls, never by editing it.
//!
//! Docs: crates/jstream-ui/README.md#design

use crate::session::Session;
use jstream_control::ControlError;
use jstream_control::protocol::{
    Action, Batch, BusInfo, Call, CallResult, Canvas, Chord, DeleteTarget, Edit, Event,
    FilterChains, FilterOwner, FolderId, FolderInfo, HotkeyBinding, ItemId, ItemInfo, ItemOverride,
    KindDescriptor, KindSummary, LabelInfo, MaterialTexture, ModelObject, OutputId, OutputInfo,
    OverrideField, PlacementForm, Query, QueryResult, Rev, SceneId, SceneInfo, SceneRole, SourceId,
    SourceInfo, SourceKind, SourceSize, TransitionPresetId, TransitionPresetInfo, TransitionsInfo,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::borrow::Cow;
use std::collections::HashMap;

/// The collection state at one revision, as `state.get` reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collection {
    /// The revision it was read at.
    pub rev: Rev,
    /// The canvas every scene is laid out on.
    pub canvas: Canvas,
    /// The base frame rate, 30 or 60 (ADR-0119).
    pub base_fps: u32,
    /// The space every blend mode mixes in (ADR-0126).
    pub blending: jstream_control::protocol::Blending,
    /// Every source, ordered by ID.
    pub sources: Vec<SourceInfo>,
    /// Every scene with its items, in display order. A keyframe scene's `items` are its
    /// parent's, each with the keyframe's overrides applied: what it shows, so every
    /// panel reads it as it reads any scene ([`shown_items`]).
    pub scenes: Vec<SceneInfo>,
    /// For each keyframe scene, the items of the groups in its parent's tree, at any
    /// depth, each with the keyframe's overrides applied: what it shows of a group's
    /// children, which it can override too (ADR-0024 §2, protocol 0.55). Keyed by the
    /// keyframe; a keyframe whose parent places no group has none.
    pub keyframe_children: HashMap<SceneId, Vec<ItemInfo>>,
    /// Every output, ordered by ID.
    pub outputs: Vec<OutputInfo>,
    /// Every audio bus, ordered by ID, the master among them: what a `bus` parameter
    /// picks from.
    pub buses: Vec<BusInfo>,
    /// The labels sources can carry, in label order (ADR-0024 §4).
    pub labels: Vec<LabelInfo>,
    /// The master stage's chains, which apply to everything leaving JStream (ADR-0080).
    pub master: FilterChains,
    /// Every hotkey binding, ordered by chord (ADR-0024 §5), then by the order a chord's
    /// actions were bound (ADR-0208).
    pub hotkeys: Vec<HotkeyBinding>,
    /// Every controller binding (ADR-0122), ordered by trigger, then by the order a
    /// trigger's actions were bound (ADR-0208).
    pub bindings: Vec<jstream_control::protocol::Binding>,
    /// The scene list's folders, in folder order (ADR-0024 §3, ADR-0064).
    pub folders: Vec<FolderInfo>,
    /// The transition presets and which one is the default.
    pub transitions: TransitionsInfo,
    /// The value bindings, ordered by ID (ADR-0178): which settings a controller drives.
    pub value_bindings: Vec<jstream_control::protocol::ValueBinding>,
    /// The channels, ordered by ID (ADR-0183): named live values that controls set and
    /// settings follow.
    pub channels: Vec<jstream_control::protocol::ChannelInfo>,
    /// The shows, ordered by ID (ADR-0210): what the Show panel lists and edits.
    pub shows: Vec<jstream_control::protocol::ShowInfo>,
}

impl Collection {
    /// The collection a `state.get` result carries, or `None` for any other result.
    pub fn from_result(result: QueryResult) -> Option<Collection> {
        match result {
            QueryResult::StateGet {
                rev,
                canvas,
                base_fps,
                blending,
                sources,
                scenes,
                outputs,
                buses,
                labels,
                master,
                hotkeys,
                bindings,
                folders,
                transitions,
                value_bindings,
                channels,
                shows,
                ..
            } => {
                let mut scenes = scenes;
                let keyframe_children = scenes
                    .iter()
                    .filter_map(|keyframe| {
                        let parent = scenes
                            .iter()
                            .find(|p| Some(&p.scene_id) == keyframe.variant_of.as_ref())?;
                        let children = group_children(&scenes, &sources, parent, keyframe);
                        (!children.is_empty()).then(|| (keyframe.scene_id.clone(), children))
                    })
                    .collect();
                let shown: Vec<Option<Vec<ItemInfo>>> = scenes
                    .iter()
                    .map(|scene| {
                        let parent = scenes
                            .iter()
                            .find(|p| Some(&p.scene_id) == scene.variant_of.as_ref())?;
                        Some(shown_items(&parent.items, &scene.overrides))
                    })
                    .collect();
                for (scene, items) in scenes.iter_mut().zip(shown) {
                    if let Some(items) = items {
                        scene.items = items;
                    }
                }
                Some(Collection {
                    rev,
                    canvas,
                    base_fps,
                    blending,
                    sources,
                    scenes,
                    keyframe_children,
                    outputs,
                    buses,
                    labels,
                    master: master.filters,
                    hotkeys,
                    bindings,
                    folders,
                    transitions: *transitions,
                    value_bindings: *value_bindings,
                    channels: *channels,
                    shows: *shows,
                })
            }
            _ => None,
        }
    }

    /// The channel with this ID.
    pub fn channel(&self, channel_id: &str) -> Option<&jstream_control::protocol::ChannelInfo> {
        self.channels.iter().find(|c| c.channel_id == channel_id)
    }

    /// A channel's name as the UI shows it: its name, or its ID when it has none.
    pub fn channel_name(&self, channel_id: &str) -> String {
        self.channel(channel_id)
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| channel_id.to_owned())
    }

    /// The timeline with this ID and the scene that holds it.
    pub fn timeline(
        &self,
        timeline_id: &jstream_control::protocol::TimelineId,
    ) -> Option<(&SceneInfo, &jstream_control::protocol::TimelineInfo)> {
        self.scenes.iter().find_map(|scene| {
            scene
                .timelines
                .iter()
                .find(|t| &t.timeline_id == timeline_id)
                .map(|t| (scene, t))
        })
    }

    /// The scene with this ID.
    pub fn scene(&self, scene_id: &SceneId) -> Option<&SceneInfo> {
        self.scenes.iter().find(|s| &s.scene_id == scene_id)
    }

    /// The source with this ID.
    pub fn source(&self, source_id: &SourceId) -> Option<&SourceInfo> {
        self.sources.iter().find(|s| &s.source_id == source_id)
    }

    /// The output with this ID.
    pub fn output(&self, output_id: &OutputId) -> Option<&OutputInfo> {
        self.outputs.iter().find(|o| &o.output_id == output_id)
    }

    /// The chains `owner` has, or `None` if it doesn't exist. An item's effects are its
    /// video chain (ADR-0065 §4), so they come back as a copy, as do its effects in a
    /// keyframe scene; every other owner's are borrowed.
    pub fn chains(&self, owner: &FilterOwner) -> Option<Cow<'_, FilterChains>> {
        match owner {
            FilterOwner::Source { source_id } => {
                self.source(source_id).map(|s| Cow::Borrowed(&s.filters))
            }
            FilterOwner::Master => Some(Cow::Borrowed(&self.master)),
            FilterOwner::Output { output_id } => {
                self.output(output_id).map(|o| Cow::Borrowed(&o.filters))
            }
            FilterOwner::Scene { scene_id } => {
                self.scene(scene_id).map(|s| Cow::Borrowed(&s.filters))
            }
            FilterOwner::Item { item_id } => self.item(item_id).map(|(_, item)| {
                Cow::Owned(FilterChains {
                    video: item.effects.clone(),
                    audio: Vec::new(),
                })
            }),
            // As the keyframe shows the item: its override, else the item's own
            // (ADR-0088).
            FilterOwner::Keyframe { scene_id, item_id } => self
                .is_keyframe(scene_id)
                .then(|| self.item_in(Some(scene_id), item_id))
                .flatten()
                .filter(|(scene, _)| &scene.scene_id == scene_id)
                .map(|(_, item)| {
                    Cow::Owned(FilterChains {
                        video: item.effects.clone(),
                        audio: Vec::new(),
                    })
                }),
            _ => None,
        }
    }

    /// The item with this ID, with the scene it is in: its own scene, never a keyframe
    /// scene that shows it.
    pub fn item(&self, item_id: &ItemId) -> Option<(&SceneInfo, &ItemInfo)> {
        self.scenes
            .iter()
            .filter(|scene| scene.variant_of.is_none())
            .find_map(|scene| {
                scene
                    .items
                    .iter()
                    .find(|i| &i.item_id == item_id)
                    .map(|item| (scene, item))
            })
    }

    /// The item as `scene_id` shows it, with that scene: in a keyframe scene, the
    /// parent's item with the keyframe's overrides, or a child of a group in its tree
    /// with them ([`Collection::keyframe_child`]). Else, as [`Collection::item`] finds
    /// it.
    pub fn item_in(
        &self,
        scene_id: Option<&SceneId>,
        item_id: &ItemId,
    ) -> Option<(&SceneInfo, &ItemInfo)> {
        scene_id
            .and_then(|id| self.scene(id))
            .and_then(|scene| {
                scene
                    .items
                    .iter()
                    .find(|i| &i.item_id == item_id)
                    .or_else(|| self.keyframe_child(&scene.scene_id, item_id))
                    .map(|item| (scene, item))
            })
            .or_else(|| self.item(item_id))
    }

    /// A child of a group in keyframe scene `keyframe`'s tree, as the keyframe shows it:
    /// with its overrides. `None` for any other item, or another scene.
    pub fn keyframe_child(&self, keyframe: &SceneId, item_id: &ItemId) -> Option<&ItemInfo> {
        self.keyframe_children
            .get(keyframe)?
            .iter()
            .find(|i| &i.item_id == item_id)
    }

    /// The scene `scene_id` is a keyframe scene of, if it is one.
    pub fn parent_of(&self, scene_id: &SceneId) -> Option<&SceneInfo> {
        self.scene(scene_id)?
            .variant_of
            .as_ref()
            .and_then(|parent| self.scene(parent))
    }

    /// The camera `scene_id` is seen through, when it is a 3D scene (ADR-0094): its own,
    /// or on a keyframe scene its override or else its parent's.
    pub fn camera_of(&self, scene_id: &SceneId) -> Option<jstream_control::protocol::SceneCamera> {
        let scene = self.scene(scene_id)?;
        scene
            .camera
            .or_else(|| self.parent_of(scene_id).and_then(|parent| parent.camera))
    }

    /// Whether `scene_id` names a keyframe scene, where only its items' geometry, crop,
    /// visibility, opacity and effects can change (ADR-0049, ADR-0088).
    pub fn is_keyframe(&self, scene_id: &SceneId) -> bool {
        self.scene(scene_id)
            .is_some_and(|scene| scene.variant_of.is_some())
    }

    /// The keyframe scenes of `scene_id`, in display order.
    pub fn keyframes_of<'a>(
        &'a self,
        scene_id: &'a SceneId,
    ) -> impl Iterator<Item = &'a SceneInfo> + 'a {
        self.scenes
            .iter()
            .filter(move |s| s.variant_of.as_ref() == Some(scene_id))
    }

    /// The chords bound to putting `scene_id` on program (`scene.switch`), in chord
    /// order.
    pub fn scene_chords(&self, scene_id: &SceneId) -> Vec<Chord> {
        self.hotkeys
            .iter()
            .filter(|binding| {
                matches!(binding.action(), Some(Action::SceneSwitch { scene_id: bound, .. }) if &bound == scene_id)
            })
            .map(|binding| binding.chord.clone())
            .collect()
    }

    /// The chords bound to `action`, in chord order: for a `scene.switch`, every chord
    /// that puts its scene on program ([`Self::scene_chords`]), whatever preset it names.
    pub fn chords_for(&self, action: &Action) -> Vec<Chord> {
        if let Action::SceneSwitch { scene_id, .. } = action {
            return self.scene_chords(scene_id);
        }
        self.hotkeys
            .iter()
            .filter(|binding| binding.action().as_ref() == Some(action))
            .map(|binding| binding.chord.clone())
            .collect()
    }

    /// The edits that stop `chord` running `action`, and nothing else it runs
    /// (ADR-0208): a `hotkey.clear` naming each bound action that matches, where a
    /// `scene.switch` matches any switch to its scene, as [`Self::chords_for`] reads it.
    pub fn unbind_edits(&self, chord: &Chord, action: &Action) -> Vec<Edit> {
        let matches = |bound: &Action| match (action, bound) {
            (
                Action::SceneSwitch { scene_id, .. },
                Action::SceneSwitch {
                    scene_id: bound, ..
                },
            ) => scene_id == bound,
            _ => action == bound,
        };
        self.hotkey_actions(chord)
            .into_iter()
            .filter(|bound| matches(bound))
            .map(|bound| Edit::HotkeyClear {
                chord: chord.clone(),
                action: Some(bound),
            })
            .collect()
    }

    /// The first action bound to `chord`, if any, and this version knows it.
    pub fn hotkey(&self, chord: &Chord) -> Option<Action> {
        self.hotkey_actions(chord).into_iter().next()
    }

    /// Every action bound to `chord` that this version knows, in the order they were
    /// bound: what a press runs (ADR-0208).
    pub fn hotkey_actions(&self, chord: &Chord) -> Vec<Action> {
        self.hotkeys
            .iter()
            .filter(|binding| &binding.chord == chord)
            .filter_map(HotkeyBinding::action)
            .collect()
    }

    /// Every action bound to the controller trigger `trigger` that this version knows,
    /// in the order they were bound (ADR-0208).
    pub fn trigger_actions(&self, trigger: &jstream_control::protocol::Trigger) -> Vec<Action> {
        self.bindings
            .iter()
            .filter(|binding| &binding.trigger == trigger)
            .filter_map(jstream_control::protocol::Binding::action)
            .collect()
    }

    /// The scenes the scene list shows, in display order: groups are left out
    /// (ADR-0024), since they are shown under the items that place them.
    pub fn listed_scenes(&self) -> impl Iterator<Item = &SceneInfo> {
        self.scenes.iter().filter(|s| s.role == SceneRole::Scene)
    }

    /// The transition preset with this ID.
    pub fn preset(&self, preset_id: &TransitionPresetId) -> Option<&TransitionPresetInfo> {
        self.transitions
            .presets
            .iter()
            .find(|p| &p.preset_id == preset_id)
    }

    /// A preset's display name, falling back to its ID.
    pub fn preset_name(&self, preset_id: &TransitionPresetId) -> String {
        self.preset(preset_id)
            .map_or_else(|| preset_id.to_string(), |p| p.name.clone())
    }

    /// The chord bound to switching to this scene (`scene.switch` naming it), if any.
    pub fn scene_hotkey(&self, scene_id: &SceneId) -> Option<&HotkeyBinding> {
        self.hotkeys.iter().find(|binding| {
            matches!(binding.action(), Some(Action::SceneSwitch { scene_id: id, .. }) if &id == scene_id)
        })
    }

    /// A source's display name, falling back to its ID.
    pub fn source_name(&self, source_id: &SourceId) -> String {
        self.source(source_id)
            .map_or_else(|| source_id.to_string(), |s| s.name.clone())
    }

    /// What a source shows, for a label: its kind's ID, or `scene: <name>` for a nested
    /// scene.
    pub fn kind_label(&self, kind: &SourceKind) -> String {
        match kind {
            SourceKind::Builtin { kind } => kind.clone(),
            SourceKind::Scene { scene_id } => {
                let name = self
                    .scene(scene_id)
                    .map_or_else(|| scene_id.to_string(), |s| s.name.clone());
                format!("scene: {name}")
            }
            _ => "unknown".into(),
        }
    }

    /// A source's own size in pixels, `(width, height)`: the one `source.sizes` last
    /// reported in `sizes`, else for a nested scene its own `size` (ADR-0306) or the
    /// canvas (ADR-0022). `None` while the engine knows no size for it: a source that
    /// hasn't drawn a frame yet, or has no picture.
    pub fn source_size(&self, sizes: &Sizes, source_id: &SourceId) -> Option<(u32, u32)> {
        sizes.get(source_id).copied().or_else(|| {
            let SourceKind::Scene { scene_id } = &self.source(source_id)?.kind else {
                return None;
            };
            Some(self.scene_size(scene_id))
        })
    }

    /// The size of the picture scene `scene_id` is where it is nested (ADR-0306): its own
    /// `size` (a keyframe scene's parent's), else the canvas; a 3D scene's is the canvas.
    pub fn scene_size(&self, scene_id: &SceneId) -> (u32, u32) {
        let scene = self.scene(scene_id);
        let decides = match scene.and_then(|s| s.variant_of.as_ref()) {
            Some(_) => self.parent_of(scene_id),
            None => scene,
        };
        // A 3D scene shows the whole canvas wherever it is nested (ADR-0306).
        let three_d = scene.is_some_and(|s| s.camera.is_some())
            || decides.is_some_and(|s| s.camera.is_some());
        decides
            .and_then(|s| s.options.size)
            .filter(|_| !three_d)
            .map_or((self.canvas.width, self.canvas.height), |size| {
                (size.width, size.height)
            })
    }

    /// Whether any scene, folder, source, item or output uses this ID. The engine rejects a
    /// creating edit whose ID exists, so new IDs are checked against all of them.
    pub fn id_taken(&self, id: &str) -> bool {
        self.scenes
            .iter()
            .any(|s| s.scene_id.as_str() == id || s.items.iter().any(|i| i.item_id.as_str() == id))
            || self.sources.iter().any(|s| s.source_id.as_str() == id)
            || self.outputs.iter().any(|o| o.output_id.as_str() == id)
            || self.labels.iter().any(|l| l.label_id.as_str() == id)
            || self.folders.iter().any(|f| f.folder_id.as_str() == id)
    }

    /// The folder with this ID.
    pub fn folder(&self, folder_id: &FolderId) -> Option<&FolderInfo> {
        self.folders.iter().find(|f| &f.folder_id == folder_id)
    }
}

/// Each source's current size in pixels, `(width, height)`, as `source.sizes` and
/// `source.size_changed` report them: runtime state, so no revision goes with it. A
/// source the engine knows no size for is absent.
pub type Sizes = HashMap<SourceId, (u32, u32)>;

/// The depth of each source with depth (a 3D model, ADR-0107 decision 8), in the
/// pixels of its size, as `source.sizes` and `source.size_changed` report it. Every
/// other source is absent.
pub type SourceDepths = HashMap<SourceId, u32>;

/// The named objects of each 3D model source that has two or more, as `source.sizes`
/// and `source.size_changed` list them (protocol 0.198). Every other source is absent.
pub type SourceObjects = HashMap<SourceId, Vec<ModelObject>>;

/// The named materials' base-colour textures of each 3D model source that has any, as
/// `source.sizes` and `source.size_changed` list them (protocol 0.222, ADR-0300). Every
/// other source is absent.
pub type SourceTextures = HashMap<SourceId, Vec<MaterialTexture>>;

/// Why a source shows nothing, or what of its file it leaves out, as `source.sizes`
/// and `source.size_changed` report it (protocol 0.202).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceProblem {
    /// Its last start failed: it shows nothing.
    Failed(String),
    /// It shows its file without some of it.
    Partial(String),
}

impl SourceProblem {
    /// The problem a source's `error` and `warning` say, the error first.
    pub fn of(error: Option<&String>, warning: Option<&String>) -> Option<Self> {
        match (error, warning) {
            (Some(error), _) => Some(Self::Failed(error.clone())),
            (None, Some(warning)) => Some(Self::Partial(warning.clone())),
            (None, None) => None,
        }
    }

    /// What it says.
    pub fn text(&self) -> &str {
        match self {
            Self::Failed(text) | Self::Partial(text) => text,
        }
    }
}

/// Each source with a problem. Every other source is absent.
pub type SourceProblems = HashMap<SourceId, SourceProblem>;

/// The problems a `source.sizes` result reports.
pub fn problems_of(sources: &[SourceSize]) -> SourceProblems {
    sources
        .iter()
        .filter_map(|s| {
            let problem = SourceProblem::of(s.error.as_ref(), s.warning.as_ref())?;
            Some((s.source_id.clone(), problem))
        })
        .collect()
}

/// The objects a `source.sizes` result lists, for the models with two or more.
pub fn objects_of(sources: &[SourceSize]) -> SourceObjects {
    sources
        .iter()
        .filter(|s| s.objects.len() >= 2)
        .map(|s| (s.source_id.clone(), s.objects.clone()))
        .collect()
}

/// The materials' textures a `source.sizes` result lists, for the models with any.
pub fn textures_of(sources: &[SourceSize]) -> SourceTextures {
    sources
        .iter()
        .filter(|s| !s.textures.is_empty())
        .map(|s| (s.source_id.clone(), s.textures.clone()))
        .collect()
}

/// The sizes a `source.sizes` result reports.
pub fn sizes_of(sources: Vec<SourceSize>) -> Sizes {
    sources
        .into_iter()
        .filter_map(|s| {
            let size = s.size?;
            Some((s.source_id, (size.width, size.height)))
        })
        .collect()
}

/// The depths a `source.sizes` result reports.
pub fn depths_of(sources: &[SourceSize]) -> SourceDepths {
    sources
        .iter()
        .filter_map(|s| Some((s.source_id.clone(), s.depth?)))
        .collect()
}

/// What is selected: a scene being edited, and items in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// The scene the sources list and the canvas show.
    pub scene: Option<SceneId>,
    /// The primary item: the one the properties form edits. Always an item of `scene`.
    pub item: Option<ItemId>,
    /// The other selected items, which the canvas moves, scales and rotates with the
    /// primary one. Items of `scene`, without `item`, and empty when `item` is `None`.
    pub also: Vec<ItemId>,
}

impl Selection {
    /// Whether `item_id` is selected, as the primary item or another.
    pub fn contains(&self, item_id: &ItemId) -> bool {
        self.item.as_ref() == Some(item_id) || self.also.contains(item_id)
    }

    /// Every selected item, the primary one first.
    pub fn items(&self) -> impl Iterator<Item = &ItemId> {
        self.item.iter().chain(&self.also)
    }

    /// The selection with `items` selected in the same scene: the first is the primary
    /// one. Duplicates are dropped.
    pub fn with_items(&self, items: impl IntoIterator<Item = ItemId>) -> Selection {
        let mut all: Vec<ItemId> = Vec::new();
        for id in items {
            if !all.contains(&id) {
                all.push(id);
            }
        }
        let mut all = all.into_iter();
        Selection {
            scene: self.scene.clone(),
            item: all.next(),
            also: all.collect(),
        }
    }

    /// The selection with `item_id` added, as the new primary item, or removed if it
    /// was selected; removing the primary item makes the next one primary.
    pub fn toggled(&self, item_id: &ItemId) -> Selection {
        if self.contains(item_id) {
            self.with_items(self.items().filter(|id| *id != item_id).cloned())
        } else {
            self.with_items(std::iter::once(item_id.clone()).chain(self.items().cloned()))
        }
    }

    /// The selection after the state or the program scene changed: the scene is kept
    /// while it exists, else falls back to the program scene, else to the first listed
    /// scene; the item is kept while it is still in that scene.
    pub fn reconcile(&self, collection: &Collection, program: Option<&SceneId>) -> Selection {
        let exists = |id: &SceneId| collection.scene(id).is_some();
        let scene = self
            .scene
            .clone()
            .filter(exists)
            .or_else(|| program.cloned().filter(exists))
            .or_else(|| {
                collection
                    .listed_scenes()
                    .next()
                    .map(|s| s.scene_id.clone())
            });
        // A keyframe scene shows its parent's items, so they are its items here, and so
        // are the children of the groups in its tree, which it overrides too.
        let in_scene = |item_id: &&ItemId| {
            scene
                .as_ref()
                .and_then(|id| collection.scene(id))
                .is_some_and(|s| {
                    s.items.iter().any(|i| &i.item_id == *item_id)
                        || collection.keyframe_child(&s.scene_id, item_id).is_some()
                })
        };
        let kept: Vec<ItemId> = self.items().filter(in_scene).cloned().collect();
        Selection {
            scene,
            ..Selection::default()
        }
        .with_items(kept)
    }
}

/// The scene `action` puts on program, which the UI shows there before the engine
/// confirms it ([`Studio::act`]): a `scene.switch`'s. Every other action leaves the
/// program to the engine's `studio.changed`.
pub fn optimistic_program(action: &Action) -> Option<SceneId> {
    match action {
        Action::SceneSwitch { scene_id, .. } => Some(scene_id.clone()),
        _ => None,
    }
}

/// What a timeline action does to the play state at once, before the engine's
/// `timeline.changed` confirms it: `Some(Some(position))` for a `timeline.play` with no
/// delay (from 0) or a `timeline.seek` (from where it seeks), `Some(None)` for a
/// `timeline.stop`, and `None` for anything else, a play that waits included.
pub fn optimistic_timeline(
    action: &Action,
) -> Option<(jstream_control::protocol::TimelineId, Option<u32>)> {
    match action {
        Action::TimelinePlay {
            timeline_id,
            delay_ms: None | Some(0),
        } => Some((timeline_id.clone(), Some(0))),
        Action::TimelineSeek { timeline_id, at_ms } => Some((timeline_id.clone(), Some(*at_ms))),
        Action::TimelineStop { timeline_id } => Some((timeline_id.clone(), None)),
        _ => None,
    }
}

/// The scene the canvas moves to when program goes from `program.0` to `program.1` and
/// preview from `preview.0` to `preview.1`, while it shows `shown`. In studio mode the
/// canvas is the preview side, so a new preview scene (a swap after a transition,
/// another client's pick) is shown and selected. Outside it the canvas is the only
/// stage and stands for program, so a new program scene is shown, whatever moved it: a
/// click, a hotkey, a trigger, a sequence or another client. `None` when the side the canvas
/// follows didn't change, or the canvas already shows it.
pub fn followed_scene(
    studio_mode: bool,
    program: (Option<&SceneId>, Option<&SceneId>),
    preview: (Option<&SceneId>, Option<&SceneId>),
    shown: Option<&SceneId>,
) -> Option<SceneId> {
    let (before, after) = if studio_mode { preview } else { program };
    let after = after?;
    (before != Some(after) && shown != Some(after)).then(|| after.clone())
}

/// What a click on `scene_id` in the scene list sends: in studio mode a
/// `studio.set_preview`, else a `scene.switch` that lets the engine choose the preset.
/// It is sent even for a scene the page thinks is there already: the engine treats
/// both as no-ops then, and the page's copy may be stale.
pub fn scene_click(studio_mode: bool, scene_id: &SceneId) -> Action {
    if studio_mode {
        Action::StudioSetPreview {
            scene_id: scene_id.clone(),
        }
    } else {
        Action::SceneSwitch {
            scene_id: scene_id.clone(),
            preset_id: None,
            via: Vec::new(),
        }
    }
}

/// The items of every group in `parent`'s tree (each `group` scene a `scene` source
/// places, through groups only, at any depth, as the engine's tree is), each scene's in
/// its order and each with `keyframe`'s overrides applied ([`shown_items`]).
fn group_children(
    scenes: &[SceneInfo],
    sources: &[SourceInfo],
    parent: &SceneInfo,
    keyframe: &SceneInfo,
) -> Vec<ItemInfo> {
    let mut out = Vec::new();
    let mut seen = vec![parent.scene_id.clone()];
    let mut todo = vec![parent];
    while let Some(scene) = todo.pop() {
        for item in &scene.items {
            let nested = sources.iter().find_map(|s| match &s.kind {
                SourceKind::Scene { scene_id } if s.source_id == item.source_id => Some(scene_id),
                _ => None,
            });
            let Some(group) = nested
                .filter(|id| !seen.contains(id))
                .and_then(|id| scenes.iter().find(|s| &s.scene_id == id))
                .filter(|g| g.role == SceneRole::Group)
            else {
                continue;
            };
            seen.push(group.scene_id.clone());
            out.extend(shown_items(&group.items, &keyframe.overrides));
            todo.push(group);
        }
    }
    out
}

/// The items a keyframe scene shows: its parent's, in their order, each with the fields
/// the keyframe overrides replaced (ADR-0049 §2). An overridden geometry in the 0.3 form
/// stays in that form, which the canvas can't draw.
pub fn shown_items(parent: &[ItemInfo], overrides: &[ItemOverride]) -> Vec<ItemInfo> {
    parent
        .iter()
        .map(|item| {
            let mut item = item.clone();
            let Some(o) = overrides.iter().find(|o| o.item_id == item.item_id) else {
                return item;
            };
            if let Some(geometry) = o.geometry {
                item.placement = PlacementForm::Geometry;
                item.geometry = Some(geometry);
            } else if let Some(transform) = o.transform {
                item.placement = PlacementForm::Legacy;
                item.transform = transform;
                item.geometry = None;
            }
            if let Some(crop) = o.crop {
                item.crop = crop;
            }
            if let Some(visible) = o.visible {
                item.visible = visible;
            }
            if let Some(opacity) = o.opacity {
                item.opacity = opacity;
            }
            if let Some(effects) = &o.effects {
                item.effects = effects.clone();
            }
            if let Some(motion) = &o.motion {
                item.motion = motion.clone();
            }
            item
        })
        .collect()
}

/// The `item.clear_override`s that reset keyframe scene `scene` to its parent: one
/// per field it overrides, so every item follows the parent again.
pub fn reset_edits(scene: &SceneInfo) -> Vec<Edit> {
    scene
        .overrides
        .iter()
        .flat_map(|o| {
            [
                (
                    o.geometry.is_some() || o.transform.is_some(),
                    OverrideField::Geometry,
                ),
                (o.crop.is_some(), OverrideField::Crop),
                (o.visible.is_some(), OverrideField::Visible),
                (o.opacity.is_some(), OverrideField::Opacity),
                (o.effects.is_some(), OverrideField::Effects),
                (o.motion.is_some(), OverrideField::Motion),
            ]
            .into_iter()
            .filter(|(set, _)| *set)
            .map(|(_, field)| Edit::ItemClearOverride {
                scene_id: scene.scene_id.clone(),
                item_id: o.item_id.clone(),
                field,
            })
        })
        .collect()
}

/// The items of `moved` that a placement edit of keyframe scene `scene` gives a
/// placement of their own for the first time, so they stop following the parent there
/// and every glide to and from the keyframe moves them. Empty when `scene` is not a
/// keyframe scene, or each item already had its own placement there.
pub fn newly_placed(collection: &Collection, scene: &SceneId, moved: &[ItemId]) -> Vec<ItemId> {
    let Some(keyframe) = collection.scene(scene).filter(|s| s.variant_of.is_some()) else {
        return Vec::new();
    };
    let placed = |id: &ItemId| {
        keyframe
            .overrides
            .iter()
            .any(|o| o.item_id == *id && (o.geometry.is_some() || o.transform.is_some()))
    };
    moved.iter().filter(|id| !placed(id)).cloned().collect()
}

/// The toast after a canvas drag first places `items` in keyframe scene `keyframe` on
/// their own (#1967): what moved, that it moved only there, and that glides carry it.
pub fn newly_placed_note(collection: &Collection, items: &[ItemId], keyframe: &str) -> String {
    let what = match items {
        [one] => collection.item_in(None, one).map_or_else(
            || "The item".to_owned(),
            |(_, i)| format!("“{}”", collection.source_name(&i.source_id)),
        ),
        many => format!("{} items", many.len()),
    };
    format!(
        "{what} moved in “{keyframe}” only: glides to and from it move {} too",
        if items.len() == 1 { "it" } else { "them" }
    )
}

/// The `item.clear_override`s that put `items` back where keyframe scene `scene`'s
/// parent places them.
pub fn unplace_edits(scene: &SceneId, items: &[ItemId]) -> Vec<Edit> {
    items
        .iter()
        .map(|item_id| Edit::ItemClearOverride {
            scene_id: scene.clone(),
            item_id: item_id.clone(),
            field: OverrideField::Geometry,
        })
        .collect()
}

/// A short account of what a `delete.plan` does beyond deleting its target, for the
/// confirmation: `None` when it deletes the target alone.
pub fn plan_summary(edits: &[Edit]) -> Option<String> {
    let (mut items, mut sources, mut references) = (0_usize, 0_usize, 0_usize);
    let (mut scenes, mut folders, mut sequences) = (0_usize, 0_usize, 0_usize);
    // The last edit is the delete of the target itself.
    for edit in edits.iter().take(edits.len().saturating_sub(1)) {
        match edit {
            Edit::ItemRemove { .. } => items += 1,
            Edit::SourceDelete { .. } | Edit::SceneDelete { .. } => sources += 1,
            Edit::SourceSetSettings { patch, .. } => references += patch.0.len(),
            Edit::SceneSetFolder { .. } => scenes += 1,
            Edit::FolderSetParent { .. } => folders += 1,
            // A folder's plan moves the sequences filed in it out (ADR-0222).
            Edit::TimelineSet { .. } => sequences += 1,
            _ => {}
        }
    }
    let count = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    let parts: Vec<String> = [
        count(items, "item", "items").map(|p| format!("removes {p}")),
        count(sources, "nested-scene source", "nested-scene sources")
            .map(|p| format!("deletes {p}")),
        count(
            references,
            "setting that refers to it",
            "settings that refer to it",
        )
        .map(|p| format!("clears {p}")),
        [
            count(scenes, "scene", "scenes"),
            count(sequences, "sequence", "sequences"),
            count(folders, "folder", "folders"),
        ]
        .into_iter()
        .flatten()
        .reduce(|a, b| format!("{a} and {b}"))
        .map(|p| format!("moves {p} up a level")),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| format!("This also {}.", parts.join(", ")))
}

/// A new ID for a scene, source or item: `<prefix>-<client>-<n>`, with the smallest `n`
/// from `next` on that `taken` refuses. The client ID keeps two UIs on one engine from
/// choosing the same ID.
pub fn fresh_id(
    prefix: &str,
    client: &str,
    next: &mut u64,
    taken: impl Fn(&str) -> bool,
) -> String {
    loop {
        *next += 1;
        let id = format!("{prefix}-{client}-{next}");
        if !taken(&id) {
            return id;
        }
    }
}

/// The shared state, provided as Leptos context by the app. Copyable: every field is a
/// handle.
#[derive(Clone, Copy)]
pub struct Studio {
    /// The collection, once the first `state.get` answered.
    pub collection: RwSignal<Option<Collection>>,
    /// The scene on program.
    pub program: RwSignal<Option<SceneId>>,
    /// The scene on preview.
    pub preview: RwSignal<Option<SceneId>>,
    /// The scenes kept warm beside the program, as the engine last reported them
    /// (ADR-0288): the Scenes list marks each, and whether it is ready.
    pub warm: RwSignal<Vec<jstream_control::protocol::WarmScene>>,
    /// Whether studio mode is on: clicking a scene puts it on preview, and the
    /// Transitions panel shows preview and program. The engine has no such switch, so
    /// this is the page's, kept in the browser's storage.
    pub studio_mode: RwSignal<bool>,
    /// What is selected.
    pub selection: RwSignal<Selection>,
    /// Each source's size, as the engine last reported it.
    pub sizes: RwSignal<Sizes>,
    /// Each source's depth, for a source with depth, as the engine last reported it.
    pub depths: RwSignal<SourceDepths>,
    /// The named objects of each model source with two or more, as the engine last
    /// listed them: the Sources panel lists them under the model's item.
    pub objects: RwSignal<SourceObjects>,
    /// The named materials' textures of each model source with any, as the engine last
    /// listed them: the Sources panel lists them under the model's item (ADR-0300).
    pub textures: RwSignal<SourceTextures>,
    /// Each source that failed to start, or shows its file only in part, as the engine
    /// last reported it: Sources marks its row and the Inspector says why.
    pub problems: RwSignal<SourceProblems>,
    /// Every file a video filter reads and how its load went, as the engine last
    /// reported it (protocol 0.205): a filter whose file failed says why.
    pub filter_assets: RwSignal<Vec<jstream_protocol::FilterAsset>>,
    /// The object of a model item the pointer is over in the Sources panel, by its
    /// index in [`Self::objects`]: the canvas shows that object's box.
    pub hovered_object: RwSignal<Option<(ItemId, usize)>>,
    /// The object of a model item picked in the Sources panel (ADR-0268), by its name:
    /// while that item is the one selected, the Inspector edits the object's pose and
    /// the canvas's gizmo moves it. Any other selection lets it go.
    pub selected_object: RwSignal<Option<(ItemId, String)>>,
    /// Whether the canvas is in crop mode, where every handle crops (CV-08). The canvas
    /// and the item menu toggle it.
    pub crop_mode: RwSignal<bool>,
    /// The source kinds `kind.list` reported, once it answered.
    pub kinds: RwSignal<Option<Vec<KindSummary>>>,
    /// The kind descriptors read so far, by kind ID.
    pub descriptors: RwSignal<HashMap<String, KindDescriptor>>,
    /// The last call that failed, for the problem bar.
    pub problem: RwSignal<Option<String>>,
    /// The confirmation the toast shows, numbered so a repeat of the same text restarts
    /// its timer (spec-workspace.md 6.7).
    pub toast: RwSignal<Option<Toast>>,
    /// Bumped when an output's stream key was set or cleared, which no event reports, so
    /// the header re-reads the outputs Go Live may start.
    pub keys_changed: RwSignal<u64>,
    /// Bumped by each `jtunnel.senders_changed` (0.114), so the JTunnel setting re-reads
    /// the senders heard on the LAN.
    pub jtunnel_changed: RwSignal<u64>,
    /// The camera controls each Phone camera source's device offers (ADR-0289), from
    /// `camera.controls` as a dialog opens and each `camera.controls_changed` after.
    pub phone_controls:
        RwSignal<HashMap<SourceId, Vec<jstream_control::protocol::CameraControlInfo>>>,
    /// The channel the Channels panel shows (ADR-0183), by ID.
    pub channel: RwSignal<Option<String>>,
    /// The sequence the Sequence panel edits (ADR-0184): a timeline, by ID.
    pub sequence: RwSignal<Option<jstream_control::protocol::TimelineId>>,
    /// Each playing timeline, as the engine last reported it or a Play or Stop just set
    /// it ([`Studio::act`]): where it was, and when (`performance.now()`, in ms), so a
    /// play head can run on between reports.
    pub playing: RwSignal<HashMap<jstream_control::protocol::TimelineId, Playing>>,
    /// The running show as the engine last reported it (ADR-0210), and when the UI heard
    /// it (`performance.now()`, in ms), so the Show panel's play head can run on between
    /// reports. `None` while no show runs.
    pub show: RwSignal<Option<(jstream_control::protocol::RunningShow, f64)>>,
    /// Whether a `state.get` is in flight, and whether another is due after it.
    refresh: StoredValue<(bool, bool)>,
    /// Bumped by each `studio.changed`, so a `studio.get` answer that an event
    /// overtook is dropped.
    studio_seq: StoredValue<u64>,
    /// Bumped by each `studio.warm_changed`, so an older `studio.get` keeps the warm
    /// scenes it brings no longer.
    warm_seq: StoredValue<u64>,
    /// Bumped by each `timeline.changed` and each play or stop [`Studio::act`] shows at
    /// once, so a `studio.get` answer they overtook doesn't put back what played before.
    timeline_seq: StoredValue<u64>,
    /// The counter [`fresh_id`] continues from.
    next_id: StoredValue<u64>,
    /// The number the next toast takes. It only grows, so a timer left from an earlier
    /// toast never matches a later one.
    next_toast: StoredValue<u64>,
}

/// A playing timeline as the engine last reported it (ADR-0115).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playing {
    /// Where it was, in ms from its start.
    pub position_ms: u32,
    /// When the UI heard it, as `performance.now()` in ms.
    pub at: f64,
}

impl Playing {
    /// Where it is at `now` (`performance.now()` in ms), at most `duration_ms`.
    pub fn position_at(&self, now: f64, duration_ms: u32) -> u32 {
        let run = (now - self.at).max(0.0) as u64;
        (u64::from(self.position_ms) + run).min(u64::from(duration_ms)) as u32
    }
}

/// `performance.now()`, or 0 outside a browser.
pub fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// A confirmation in the toast (spec-workspace.md 6.7).
#[derive(Clone)]
pub struct Toast {
    /// Its number: a repeat of the same text is a new toast, with its own timer.
    pub n: u64,
    /// What it says.
    pub text: String,
    /// Its buttons, most often none.
    pub actions: Vec<ToastAction>,
}

/// A button in the toast, which hides the toast once pressed.
#[derive(Clone)]
pub struct ToastAction {
    /// The button's label.
    pub label: String,
    /// What pressing it does.
    pub run: std::sync::Arc<dyn Fn() + Send + Sync>,
}

impl ToastAction {
    /// The button `label`, which runs `run`.
    pub fn new(label: impl Into<String>, run: impl Fn() + Send + Sync + 'static) -> Self {
        ToastAction {
            label: label.into(),
            run: std::sync::Arc::new(run),
        }
    }
}

impl Studio {
    /// Empty state, before a session opens.
    pub fn new() -> Studio {
        Studio {
            collection: RwSignal::new(None),
            program: RwSignal::new(None),
            preview: RwSignal::new(None),
            warm: RwSignal::new(Vec::new()),
            studio_mode: RwSignal::new(false),
            selection: RwSignal::new(Selection::default()),
            sizes: RwSignal::new(Sizes::new()),
            depths: RwSignal::new(SourceDepths::new()),
            objects: RwSignal::new(SourceObjects::new()),
            textures: RwSignal::new(SourceTextures::new()),
            problems: RwSignal::new(SourceProblems::new()),
            filter_assets: RwSignal::new(Vec::new()),
            hovered_object: RwSignal::new(None),
            selected_object: RwSignal::new(None),
            crop_mode: RwSignal::new(false),
            kinds: RwSignal::new(None),
            descriptors: RwSignal::new(HashMap::new()),
            problem: RwSignal::new(None),
            toast: RwSignal::new(None),
            keys_changed: RwSignal::new(0),
            jtunnel_changed: RwSignal::new(0),
            phone_controls: RwSignal::new(HashMap::new()),
            channel: RwSignal::new(None),
            sequence: RwSignal::new(None),
            playing: RwSignal::new(HashMap::new()),
            show: RwSignal::new(None),
            refresh: StoredValue::new((false, false)),
            studio_seq: StoredValue::new(0),
            warm_seq: StoredValue::new(0),
            timeline_seq: StoredValue::new(0),
            next_id: StoredValue::new(0),
            next_toast: StoredValue::new(0),
        }
    }

    /// Forgets everything: a new session starts from its own `state.get`.
    pub fn reset(&self) {
        self.collection.set(None);
        self.program.set(None);
        self.preview.set(None);
        self.selection.set(Selection::default());
        self.sizes.set(Sizes::new());
        self.depths.set(SourceDepths::new());
        self.objects.set(SourceObjects::new());
        self.textures.set(SourceTextures::new());
        self.selected_object.set(None);
        self.crop_mode.set(false);
        self.kinds.set(None);
        self.descriptors.set(HashMap::new());
        self.problem.set(None);
        self.toast.set(None);
        self.playing.set(HashMap::new());
        self.refresh.set_value((false, false));
    }

    /// Reads everything a new session needs: the state, the program scene and the kinds.
    pub fn load(&self, session: &Session) {
        let studio = *self;
        let first = session.clone();
        spawn_local(async move {
            studio.read_studio(&first).await;
            // The state is read after the program scene, so the first selection is the
            // scene on program.
            studio.refresh(&first);
            studio.read_sizes(&first).await;
            studio.read_filter_assets(&first).await;
        });
        let kinds = session.clone();
        spawn_local(async move {
            studio.take_kinds(list_kinds(&kinds).await);
        });
    }

    /// Reads the program and preview scenes and what plays with `studio.get`. A
    /// `studio.changed` that comes while it is in flight is newer than its scenes, and a
    /// `timeline.changed` or a Play or Stop shown at once ([`Studio::act`]) is newer than
    /// what it says plays.
    async fn read_studio(&self, session: &Session) {
        let asked = self.studio_seq.get_value();
        let timelines_asked = self.timeline_seq.get_value();
        let warm_asked = self.warm_seq.get_value();
        if let Ok(QueryResult::StudioGet {
            program_scene,
            preview_scene,
            timelines,
            show,
            warm,
            ..
        }) = query(session, Query::StudioGet).await
        {
            // A `studio.warm_changed` since is newer.
            if self.warm_seq.get_value() == warm_asked {
                self.warm.set(warm);
            }
            // The running show's play head is heard now, whatever else is newer.
            let heard = now_ms();
            self.show.set(show.map(|s| (*s, heard)));
            if self.timeline_seq.get_value() == timelines_asked {
                let at = now_ms();
                self.playing.set(
                    timelines
                        .into_iter()
                        .map(|t| {
                            (
                                t.timeline_id,
                                Playing {
                                    position_ms: t.position_ms,
                                    at,
                                },
                            )
                        })
                        .collect(),
                );
            }
            self.take_studio(asked, program_scene, preview_scene);
        }
    }

    /// Keeps a `studio.get` answer asked for at `asked` (the [`Studio::studio_seq`] then),
    /// unless a `studio.changed` came in since. Returns whether it was kept.
    fn take_studio(&self, asked: u64, program: Option<SceneId>, preview: Option<SceneId>) -> bool {
        if self.studio_seq.get_value() != asked {
            return false;
        }
        self.take_program_and_preview(program, preview);
        true
    }

    /// Follows a `studio.changed`.
    fn studio_changed(&self, program: Option<SceneId>, preview: Option<SceneId>) {
        self.studio_seq.update_value(|seq| *seq += 1);
        self.take_program_and_preview(program, preview);
    }

    /// Keeps the program and preview scenes the engine reported. The canvas follows a
    /// new preview scene in studio mode, and a new program scene outside it
    /// ([`followed_scene`]).
    fn take_program_and_preview(&self, program: Option<SceneId>, preview: Option<SceneId>) {
        let before = (self.program.get_untracked(), self.preview.get_untracked());
        self.program.set(program.clone());
        self.preview.set(preview.clone());
        self.reconcile();
        self.follow(
            (before.0.as_ref(), program.as_ref()),
            (before.1.as_ref(), preview.as_ref()),
        );
    }

    /// Shows on the canvas the scene [`followed_scene`] names for these changes of
    /// program and preview, if it names one.
    fn follow(
        &self,
        program: (Option<&SceneId>, Option<&SceneId>),
        preview: (Option<&SceneId>, Option<&SceneId>),
    ) {
        let shown = self.selection.with_untracked(|s| s.scene.clone());
        if let Some(next) = followed_scene(
            self.studio_mode.get_untracked(),
            program,
            preview,
            shown.as_ref(),
        ) {
            self.select_scene(next);
        }
    }

    /// Turns studio mode on or off. Turned off, the canvas stands for program again, so
    /// it shows the program scene.
    pub fn set_studio_mode(&self, on: bool) {
        self.studio_mode.set(on);
        if !on && let Some(program) = self.program.get_untracked() {
            self.follow((None, Some(&program)), (None, None));
        }
    }

    /// Keeps the kinds `kind.list` answered. A failed `kind.list` shows its error in the
    /// problem bar and leaves "New source" empty, as an engine that lists no kinds does;
    /// existing sources and scenes can still be placed.
    fn take_kinds(&self, listed: Result<Vec<KindSummary>, ControlError>) {
        let kinds = listed.unwrap_or_else(|error| {
            self.report(&error);
            Vec::new()
        });
        self.kinds.set(Some(kinds));
    }

    /// Re-enables the quarantined effect-pack kind `kind_id` with `effect.enable`
    /// (ADR-0087), then re-reads the kinds, since no event reports a lifted quarantine.
    /// A failure shows in the problem bar.
    pub fn enable_effect(&self, session: &Session, kind_id: String) {
        let studio = *self;
        let session = session.clone();
        spawn_local(async move { studio.lift(&session, kind_id).await });
    }

    /// [`Studio::enable_effect`], awaited.
    async fn lift(&self, session: &Session, kind_id: String) {
        let action = Action::EffectEnable { kind_id };
        match session.control.call(Call::Action { action }).await {
            Ok(_) => self.relist_kinds(session).await,
            Err(error) => self.report(&error),
        }
    }

    /// Re-reads the kinds with `kind.list`. A failure shows in the problem bar and keeps
    /// the kinds read before.
    pub async fn relist_kinds(&self, session: &Session) {
        match list_kinds(session).await {
            Ok(kinds) => self.kinds.set(Some(kinds)),
            Err(error) => self.report(&error),
        }
    }

    /// Follows one engine event.
    pub fn on_event(&self, session: &Session, event: &Event) {
        match event {
            Event::StateChanged { rev, .. } => {
                let current = self
                    .collection
                    .with_untracked(|c| c.as_ref().map(|c| c.rev));
                if current.is_none_or(|current| current < *rev) {
                    self.refresh(session);
                }
            }
            // A dropped `studio.changed` or `kinds.changed` is recovered too.
            Event::EventsDropped { .. } => {
                self.refresh(session);
                let studio = *self;
                let session = session.clone();
                spawn_local(async move {
                    studio.read_studio(&session).await;
                    studio.read_sizes(&session).await;
                    studio.read_filter_assets(&session).await;
                    studio.relist_kinds(&session).await;
                });
            }
            Event::FilterAssetsChanged { assets } => {
                if self.filter_assets.with_untracked(|known| known != assets) {
                    self.filter_assets.set(assets.clone());
                }
            }
            Event::SourceSizeChanged {
                source_id,
                size,
                depth,
                objects,
                textures,
                error,
                warning,
                ..
            } => {
                let same = self.textures.with_untracked(|known| {
                    known
                        .get(source_id)
                        .map_or(textures.is_empty(), |known| known == textures)
                });
                if !same {
                    self.textures.update(|known| {
                        if textures.is_empty() {
                            known.remove(source_id);
                        } else {
                            known.insert(source_id.clone(), textures.clone());
                        }
                    });
                }
                let problem = SourceProblem::of(error.as_ref(), warning.as_ref());
                if self
                    .problems
                    .with_untracked(|p| p.get(source_id) != problem.as_ref())
                {
                    self.problems.update(|problems| match problem {
                        Some(problem) => _ = problems.insert(source_id.clone(), problem),
                        None => _ = problems.remove(source_id),
                    });
                }
                let listed = objects.len() >= 2;
                let same = self
                    .objects
                    .with_untracked(|known| match known.get(source_id) {
                        Some(known) => listed && known == objects,
                        None => !listed,
                    });
                if !same {
                    self.objects.update(|known| {
                        if listed {
                            known.insert(source_id.clone(), objects.clone());
                        } else {
                            known.remove(source_id);
                        }
                    });
                }
                // Only a change of depth touches the depths, so a resize of a flat
                // source doesn't re-lay the canvas twice.
                let known = self.depths.with_untracked(|d| d.get(source_id).copied());
                if known != *depth {
                    self.depths.update(|depths| match depth {
                        Some(depth) => _ = depths.insert(source_id.clone(), *depth),
                        None => _ = depths.remove(source_id),
                    });
                }
                self.sizes.update(|sizes| match size {
                    Some(size) => _ = sizes.insert(source_id.clone(), (size.width, size.height)),
                    None => _ = sizes.remove(source_id),
                });
            }
            Event::StudioChanged {
                program_scene,
                preview_scene,
                ..
            } => self.studio_changed(program_scene.clone(), preview_scene.clone()),
            // The warm scenes changed, or one became ready (ADR-0288).
            Event::StudioWarmChanged { warm } => {
                self.warm_seq.update_value(|seq| *seq += 1);
                self.warm.set(warm.clone());
            }
            // A CLAP scan or an effect pack changed the kinds (0.107), perhaps from
            // another client.
            // The JTunnel senders heard on the LAN changed (0.114).
            Event::JtunnelSendersChanged {} => self.jtunnel_changed.update(|n| *n += 1),
            // A phone's camera reported its controls, or its feed ended (ADR-0289).
            Event::CameraControlsChanged {
                source_id,
                controls,
            } => self.phone_controls.update(|known| {
                known.insert(source_id.clone(), controls.clone());
            }),
            // A timeline played, looped, was sought or stopped (ADR-0115): the Sequence
            // panel's play head follows it.
            Event::TimelineChanged {
                timeline_id,
                playing,
                position_ms,
                ..
            } => {
                self.timeline_seq.update_value(|seq| *seq += 1);
                let at = now_ms();
                self.playing.update(|map| {
                    if *playing {
                        map.insert(
                            timeline_id.clone(),
                            Playing {
                                position_ms: *position_ms,
                                at,
                            },
                        );
                    } else {
                        map.remove(timeline_id);
                    }
                });
            }
            // A show started, paused, continued, jumped, looped or stopped (ADR-0210): the
            // play head moves to where it is now at once, and `studio.get` then reports the
            // rest (its state, the bookmark it waits at, the loop and the armed spot).
            Event::ShowChanged {
                show_id,
                running,
                at_ms,
                ..
            } => {
                let at = now_ms();
                if *running {
                    self.show.update(|show| match show {
                        Some((s, heard)) if &s.show_id == show_id => {
                            s.at_ms = *at_ms;
                            *heard = at;
                        }
                        _ => {}
                    });
                } else {
                    self.show.set(None);
                }
                let studio = *self;
                let session = session.clone();
                spawn_local(async move {
                    studio.read_studio(&session).await;
                });
            }
            Event::KindsChanged { .. } => {
                let studio = *self;
                let session = session.clone();
                spawn_local(async move { studio.relist_kinds(&session).await });
            }
            // The kinds it quarantined are marked in `kind.list` now.
            Event::GpuDeviceLost { quarantined, .. } | Event::GpuEffectSlow { quarantined, .. }
                if !quarantined.is_empty() =>
            {
                let studio = *self;
                let session = session.clone();
                spawn_local(async move { studio.relist_kinds(&session).await });
            }
            _ => {}
        }
    }

    /// Reads every source's size with `source.sizes`; `source.size_changed` keeps them
    /// current after it. A failure shows in the problem bar and leaves no size known, so
    /// the canvas can't crop by dragging until a size arrives.
    async fn read_sizes(&self, session: &Session) {
        match query(session, Query::SourceSizes).await {
            Ok(QueryResult::SourceSizes { sources }) => {
                self.depths.set(depths_of(&sources));
                self.objects.set(objects_of(&sources));
                self.textures.set(textures_of(&sources));
                self.problems.set(problems_of(&sources));
                self.sizes.set(sizes_of(sources));
            }
            Ok(other) => self.report(&unexpected(other.name())),
            Err(error) => self.report(&error),
        }
    }

    /// Reads how the video filters' files loaded with `filter.assets`;
    /// `filter.assets_changed` keeps it current after it. A server older than 0.205
    /// doesn't answer it: then no file is known to have failed, as before.
    async fn read_filter_assets(&self, session: &Session) {
        if let Ok(QueryResult::FilterAssets { assets }) = query(session, Query::FilterAssets).await
        {
            self.filter_assets.set(assets);
        }
    }

    /// Re-reads the state with `state.get`. While one read is in flight, further
    /// requests coalesce into one more read after it, so a burst of `state.changed`
    /// costs two reads, not one per event.
    pub fn refresh(&self, session: &Session) {
        let (busy, _) = self.refresh.get_value();
        if busy {
            self.refresh.set_value((true, true));
            return;
        }
        self.refresh.set_value((true, false));
        let studio = *self;
        let session = session.clone();
        spawn_local(async move {
            loop {
                match query(&session, Query::StateGet).await {
                    Ok(result) => {
                        if let Some(collection) = Collection::from_result(result) {
                            studio.collection.set(Some(collection));
                            studio.reconcile();
                        }
                    }
                    Err(error) => studio.report(&error),
                }
                let (_, again) = studio.refresh.get_value();
                studio.refresh.set_value((again, false));
                if !again {
                    break;
                }
            }
        });
    }

    /// Fixes the selection up after the state or the program scene changed.
    fn reconcile(&self) {
        let next = self.collection.with_untracked(|collection| {
            let program = self.program.get_untracked();
            collection.as_ref().map(|c| {
                self.selection
                    .with_untracked(|s| s.reconcile(c, program.as_ref()))
            })
        });
        if let Some(next) = next
            && self.selection.with_untracked(|s| *s != next)
        {
            self.leave_crop_mode_for(next.scene.as_ref());
            self.selection.set(next);
        }
    }

    /// What a click on a scene in the list does besides selecting it: in studio mode it
    /// goes on preview, else on program (with the transition the engine resolves).
    pub fn click_action(&self, scene_id: &SceneId) -> Action {
        scene_click(self.studio_mode.get_untracked(), scene_id)
    }

    /// Selects a scene, and no item.
    pub fn select_scene(&self, scene_id: SceneId) {
        self.leave_crop_mode_for(Some(&scene_id));
        self.selection.set(Selection {
            scene: Some(scene_id),
            ..Selection::default()
        });
    }

    /// Leaves crop mode when the canvas is about to show another scene than `next`, as
    /// a scene switch does in the prototype.
    fn leave_crop_mode_for(&self, next: Option<&SceneId>) {
        if self.selection.with_untracked(|s| s.scene.as_ref() != next)
            && self.crop_mode.get_untracked()
        {
            self.crop_mode.set(false);
        }
    }

    /// Selects one item of the selected scene alone, or none.
    pub fn select_item(&self, item_id: Option<ItemId>) {
        self.select_items(item_id);
    }

    /// Selects these items of the selected scene, the first as the primary one.
    pub fn select_items(&self, items: impl IntoIterator<Item = ItemId>) {
        if self.selected_object.with_untracked(Option::is_some) {
            self.selected_object.set(None);
        }
        let next = self.selection.with_untracked(|s| s.with_items(items));
        if self.selection.with_untracked(|s| *s != next) {
            self.selection.set(next);
        }
    }

    /// Adds an item to the selection, or removes it if it was selected.
    pub fn toggle_item(&self, item_id: &ItemId) {
        if self.selected_object.with_untracked(Option::is_some) {
            self.selected_object.set(None);
        }
        let next = self.selection.with_untracked(|s| s.toggled(item_id));
        self.selection.set(next);
    }

    /// Selects the model item `item_id` alone and its object `name` (ADR-0268).
    pub fn select_object(&self, item_id: ItemId, name: String) {
        self.select_items([item_id.clone()]);
        self.selected_object.set(Some((item_id, name)));
    }

    /// The object picked of the one selected item, while it is still the selection.
    pub fn picked_object(&self) -> Option<(ItemId, String)> {
        let picked = self.selected_object.get()?;
        let alone = self.selection.with(|s| {
            let mut items = s.items();
            items.next() == Some(&picked.0) && items.next().is_none()
        });
        alone.then_some(picked)
    }

    /// A new ID with this prefix, unused in the current collection.
    pub fn fresh_id(&self, session: &Session, prefix: &str) -> String {
        let client = session.welcome.client_id.to_string();
        let mut next = self.next_id.get_value();
        let id = self.collection.with_untracked(|c| {
            fresh_id(prefix, &client, &mut next, |id| {
                c.as_ref().is_some_and(|c| c.id_taken(id))
            })
        });
        self.next_id.set_value(next);
        id
    }

    /// Shows a failed call in the problem bar.
    pub fn report(&self, error: &ControlError) {
        self.problem.set(Some(error.to_string()));
    }

    /// Sends `edits` as one batch, reporting a failure in the problem bar. The state
    /// follows from the `state.changed` the batch causes.
    pub fn apply(&self, session: &Session, edits: Vec<Edit>) {
        let studio = *self;
        let session = session.clone();
        spawn_local(async move {
            if let Err(error) = apply(&session, edits, None).await {
                studio.report(&error);
            }
        });
    }

    /// Shows `text` in the toast, in place of the one shown.
    pub fn notify(&self, text: impl Into<String>) {
        self.notify_with(text, Vec::new());
    }

    /// Shows `text` in the toast with a button for each of `actions`, in place of the one
    /// shown: a saved screenshot's Open and Show in folder. It shows longer than a toast
    /// without buttons, so there is time to press one.
    pub fn notify_with(&self, text: impl Into<String>, actions: Vec<ToastAction>) {
        let n = self.next_toast.get_value();
        self.next_toast.set_value(n + 1);
        self.toast.set(Some(Toast {
            n,
            text: text.into(),
            actions,
        }));
    }

    /// Sends `edits` as one batch, as [`Studio::apply`] does, and once it is applied shows
    /// `note` in the toast.
    pub fn apply_noting(&self, session: &Session, edits: Vec<Edit>, note: String) {
        let studio = *self;
        let session = session.clone();
        spawn_local(async move {
            match apply(&session, edits, None).await {
                Ok(_) => studio.notify(note),
                Err(error) => studio.report(&error),
            }
        });
    }

    /// Runs an action, reporting a failure in the problem bar.
    ///
    /// A `scene.switch` shows its scene on program at once, before the engine's
    /// `studio.changed` confirms it, so the "program" badge moves on the click and the
    /// canvas keeps the program stream rather than wanting the new scene on its own for
    /// the round trip. A `timeline.play`, `timeline.seek` or `timeline.stop` shows its
    /// sequence playing or stopped at once too ([`optimistic_timeline`]), so a second
    /// click on a Play button stops what the first started instead of starting it
    /// again. The call is queued before that change wakes the panels, so the request
    /// leaves before they redraw. A refused switch or play reads the studio back.
    pub fn act(&self, session: &Session, action: Action) {
        let studio = *self;
        let switched = optimistic_program(&action);
        let played = optimistic_timeline(&action);
        let reread = switched.is_some() || played.is_some();
        let session = session.clone();
        spawn_local(async move {
            if let Err(error) = session.control.call(Call::Action { action }).await {
                studio.report(&error);
                if reread {
                    studio.read_studio(&session).await;
                }
            }
        });
        if let Some(scene_id) = switched
            && self
                .program
                .with_untracked(|p| p.as_ref() != Some(&scene_id))
        {
            // Newer than any `studio.get` in flight, which `take_studio` then drops.
            self.studio_seq.update_value(|seq| *seq += 1);
            let before = self.program.get_untracked();
            self.program.set(Some(scene_id.clone()));
            let preview = self.preview.get_untracked();
            self.follow(
                (before.as_ref(), Some(&scene_id)),
                (preview.as_ref(), preview.as_ref()),
            );
        }
        if let Some((timeline_id, from)) = played {
            // Newer than what any `studio.get` in flight says plays.
            self.timeline_seq.update_value(|seq| *seq += 1);
            let at = now_ms();
            self.playing.update(|map| match from {
                Some(position_ms) => {
                    map.insert(timeline_id, Playing { position_ms, at });
                }
                None => {
                    map.remove(&timeline_id);
                }
            });
        }
    }

    /// The descriptor of `kind_id`, reading it with `kind.describe` the first time.
    pub async fn descriptor(
        &self,
        session: &Session,
        kind_id: &str,
    ) -> Result<KindDescriptor, ControlError> {
        if let Some(known) = self.descriptors.with_untracked(|d| d.get(kind_id).cloned()) {
            return Ok(known);
        }
        let query_kind = Query::KindDescribe {
            kind_id: kind_id.to_owned(),
            source_id: None,
        };
        match query(session, query_kind).await? {
            QueryResult::KindDescribe { kind, .. } => {
                self.descriptors
                    .update(|d| _ = d.insert(kind_id.to_owned(), kind.clone()));
                Ok(kind)
            }
            other => Err(unexpected(other.name())),
        }
    }

    /// `kind_id`'s descriptor with `source_id`'s own additions (ADR-0151 decision 7): a
    /// `model`'s animation names. Asked each time, since they follow the source's file.
    pub async fn source_descriptor(
        &self,
        session: &Session,
        kind_id: &str,
        source_id: &SourceId,
    ) -> Result<KindDescriptor, ControlError> {
        let describe = Query::KindDescribe {
            kind_id: kind_id.to_owned(),
            source_id: Some(source_id.clone()),
        };
        match query(session, describe).await? {
            QueryResult::KindDescribe { kind, .. } => Ok(kind),
            other => Err(unexpected(other.name())),
        }
    }
}

impl Default for Studio {
    fn default() -> Self {
        Studio::new()
    }
}

/// Runs a query and returns its result.
pub async fn query(session: &Session, query: Query) -> Result<QueryResult, ControlError> {
    match session.control.call(Call::Query { query }).await?.result {
        CallResult::Query { result } => Ok(result),
        _ => Err(unexpected("a query")),
    }
}

/// Sends `edits` as one batch, applied only at `expected_rev` when one is given.
pub async fn apply(
    session: &Session,
    edits: Vec<Edit>,
    expected_rev: Option<Rev>,
) -> Result<Rev, ControlError> {
    let mut batch = Batch {
        edits,
        expected_rev: None,
        idempotency_key: None,
        ends_gesture: None,
    };
    if let Some(rev) = expected_rev {
        batch = batch.expecting(rev);
    }
    match session.control.call(Call::Batch(batch)).await?.result {
        CallResult::Batch { rev, .. } => Ok(rev),
        _ => Err(unexpected("a batch")),
    }
}

/// Reads the source kinds the engine offers, with `kind.list`.
pub async fn list_kinds(session: &Session) -> Result<Vec<KindSummary>, ControlError> {
    match query(session, Query::KindList).await? {
        QueryResult::KindList { kinds } => Ok(kinds),
        other => Err(unexpected(other.name())),
    }
}

/// Reads the `delete.plan` for `target`: the revision it was made at and its edits.
pub async fn plan_delete(
    session: &Session,
    target: DeleteTarget,
) -> Result<(Rev, Vec<Edit>), ControlError> {
    match query(session, Query::DeletePlan { target }).await? {
        QueryResult::DeletePlan { rev, edits, .. } => Ok((rev, edits)),
        other => Err(unexpected(other.name())),
    }
}

/// An answer of the wrong kind, which only a broken engine sends.
fn unexpected(what: &str) -> ControlError {
    ControlError::Disconnected {
        reason: format!("the engine answered {what} with the wrong kind of result"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Collection, Selection, Studio, apply, followed_scene, fresh_id, list_kinds, newly_placed,
        newly_placed_note, objects_of, optimistic_program, optimistic_timeline, plan_summary,
        query, reset_edits, scene_click, sizes_of, textures_of, unplace_edits,
    };
    use crate::session::Session;
    use jstream_control::protocol::MaterialTexture;
    use jstream_control::protocol::{
        Action, Batch, Call, CallResult, Edit, Hello, ItemId, KindCategory, KindSummary,
        OverrideField, ProtocolError, Query, QueryResult, RequestId, Response, SceneId, SceneRole,
        Settings, SourceId, SourceKind, SourceSize, Welcome,
    };
    use jstream_control::{BoxFuture, Control, ControlError, EventStream, MockEngine};
    use leptos::prelude::*;
    use serde_json::json;
    use std::pin::pin;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    /// Polls a future that is ready at once, as the mock's are.
    fn now<F: Future>(future: F) -> F::Output {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("the mock's futures are ready at once"),
        }
    }

    /// A mock engine's collection after `edits`: two scenes and a group, a colour
    /// source placed twice, and a nested-scene source.
    fn collection() -> Collection {
        let engine = MockEngine::new();
        let session = now(Session::open(Rc::new(engine.connect())))
            .unwrap_or_else(|e| panic!("hello failed: {e}"));
        let edits = vec![
            Edit::SceneCreate {
                scene_id: "a".into(),
                name: "Main".into(),
                role: None,
            },
            Edit::SceneCreate {
                scene_id: "g".into(),
                name: "Group".into(),
                role: None,
            },
            Edit::SceneSetRole {
                scene_id: "g".into(),
                role: SceneRole::Group,
            },
            Edit::SceneCreate {
                scene_id: "b".into(),
                name: "Break".into(),
                role: None,
            },
            Edit::SourceCreate {
                source_id: "red".into(),
                name: "Red".into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            },
            Edit::SourceCreate {
                source_id: "nest".into(),
                name: "Nested".into(),
                kind: SourceKind::Scene {
                    scene_id: "b".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            },
            Edit::ItemAdd {
                scene_id: "a".into(),
                item_id: "i1".into(),
                source_id: "red".into(),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
            Edit::ItemAdd {
                scene_id: "a".into(),
                item_id: "i2".into(),
                source_id: "nest".into(),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
            Edit::ItemAdd {
                scene_id: "b".into(),
                item_id: "i3".into(),
                source_id: "red".into(),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
        ];
        let batch = session.control.call(Call::Batch(Batch {
            edits,
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        }));
        now(batch).unwrap_or_else(|e| panic!("batch failed: {e}"));
        let state = now(session.control.call(Call::Query {
            query: Query::StateGet,
        }))
        .unwrap_or_else(|e| panic!("state.get failed: {e}"));
        let CallResult::Query { result } = state.result else {
            panic!("not a query result");
        };
        Collection::from_result(result).unwrap_or_else(|| panic!("not a state.get result"))
    }

    #[test]
    fn the_collection_reads_state_get() {
        let c = collection();
        let listed: Vec<&str> = c.listed_scenes().map(|s| s.scene_id.as_str()).collect();
        assert_eq!(listed, ["a", "b"], "groups are not listed");
        let (scene, item) = c
            .item(&ItemId::new("i3"))
            .unwrap_or_else(|| panic!("no i3"));
        assert_eq!(scene.scene_id.as_str(), "b");
        assert_eq!(c.source_name(&item.source_id), "Red");
        assert_eq!(c.source_name(&SourceId::new("gone")), "gone");
        let nest = c
            .source(&SourceId::new("nest"))
            .map(|s| c.kind_label(&s.kind));
        assert_eq!(nest.as_deref(), Some("scene: Break"));
        for id in ["a", "g", "red", "i2"] {
            assert!(c.id_taken(id), "{id}");
        }
        assert!(!c.id_taken("z"));
        let other = QueryResult::StudioGet {
            waiting: Vec::new(),
            program_scene: None,
            preview_scene: None,
            timelines: Vec::new(),
            keyframes: Vec::new(),
            warm_scenes: None,
            warm_gpu_mib: None,
            warm: Vec::new(),
            rendering: None,
            show: None,
            overlays: Vec::new(),
        };
        assert_eq!(Collection::from_result(other), None);
    }

    /// Protocol 0.198: only a model with two or more objects lists them, so a model of
    /// one object has no caret in the Sources panel.
    #[test]
    fn a_model_with_several_objects_lists_them() {
        let object = |name: &str| jstream_control::protocol::ModelObject {
            name: name.into(),
            min: [0.0; 3],
            max: [1.0; 3],
        };
        let size = |id: &str, objects: Vec<jstream_control::protocol::ModelObject>| SourceSize {
            source_id: SourceId::new(id),
            size: Some(jstream_control::protocol::PixelSize {
                width: 100,
                height: 100,
            }),
            depth: Some(100),
            duration_ms: None,
            objects,
            textures: Vec::new(),
            error: None,
            warning: None,
        };
        let listed = objects_of(&[
            size("ship", vec![object("hull"), object("canopy")]),
            size("rock", vec![object("rock")]),
            size("cube", Vec::new()),
        ]);
        assert_eq!(listed.len(), 1);
        let names: Vec<&str> = listed[&SourceId::new("ship")]
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(names, ["hull", "canopy"]);
    }

    /// Protocol 0.222 (ADR-0300): a model with one textured material lists it, and a
    /// source with none is left out.
    #[test]
    fn a_model_lists_its_materials_textures() {
        let size = |id: &str, textures: Vec<MaterialTexture>| SourceSize {
            source_id: SourceId::new(id),
            size: None,
            depth: None,
            duration_ms: None,
            objects: Vec::new(),
            textures,
            error: None,
            warning: None,
        };
        let glaze = MaterialTexture {
            material: "glaze".into(),
            map: jstream_control::protocol::TextureMap::Emissive,
            size: jstream_control::protocol::PixelSize {
                width: 64,
                height: 64,
            },
        };
        let listed = textures_of(&[size("pot", vec![glaze.clone()]), size("cube", Vec::new())]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[&SourceId::new("pot")], [glaze]);
    }

    #[test]
    fn source_sizes_come_from_the_engine_or_the_canvas_for_a_scene() {
        let c = collection();
        let sizes = sizes_of(vec![
            SourceSize {
                source_id: SourceId::new("red"),
                size: Some(jstream_control::protocol::PixelSize {
                    width: 640,
                    height: 360,
                }),
                depth: None,
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
            SourceSize {
                source_id: SourceId::new("dark"),
                size: None,
                depth: None,
                duration_ms: None,
                objects: Vec::new(),
                textures: Vec::new(),
                error: None,
                warning: None,
            },
        ]);
        assert_eq!(sizes.len(), 1, "a source with no size is left out");
        assert_eq!(
            c.source_size(&sizes, &SourceId::new("red")),
            Some((640, 360))
        );
        assert_eq!(c.source_size(&sizes, &SourceId::new("dark")), None);
        assert_eq!(
            c.source_size(&sizes, &SourceId::new("nest")),
            Some((c.canvas.width, c.canvas.height)),
            "a nested scene is the canvas's size"
        );
        // Unless it has a size of its own (ADR-0306).
        let mut sized = c.clone();
        let nested = sized
            .source(&SourceId::new("nest"))
            .and_then(|source| match &source.kind {
                SourceKind::Scene { scene_id } => Some(scene_id.clone()),
                _ => None,
            })
            .expect("nest shows a scene");
        for scene in &mut sized.scenes {
            if scene.scene_id == nested {
                scene.options.size = Some(jstream_control::protocol::PixelSize {
                    width: 512,
                    height: 256,
                });
            }
        }
        assert_eq!(
            sized.source_size(&sizes, &SourceId::new("nest")),
            Some((512, 256))
        );
        // A 3D scene shows the whole canvas wherever it is nested, sized or not.
        for scene in &mut sized.scenes {
            if scene.scene_id == nested {
                scene.camera = Some(
                    serde_json::from_value(serde_json::json!({
                        "position": { "x": 960.0, "y": 540.0, "z": -1000.0 },
                        "target": { "x": 960.0, "y": 540.0, "z": 0.0 }
                    }))
                    .expect("a camera"),
                );
            }
        }
        assert_eq!(
            sized.source_size(&sizes, &SourceId::new("nest")),
            Some((sized.canvas.width, sized.canvas.height))
        );
    }

    #[test]
    fn the_selection_follows_the_state() {
        let c = collection();
        let b = SceneId::new("b");
        let empty = Selection::default();
        assert_eq!(
            empty.reconcile(&c, Some(&b)).scene,
            Some(b.clone()),
            "nothing selected: the program scene"
        );
        assert_eq!(
            empty.reconcile(&c, None).scene,
            Some(SceneId::new("a")),
            "no program scene: the first listed scene"
        );
        let kept = Selection {
            scene: Some(SceneId::new("a")),
            item: Some(ItemId::new("i2")),
            also: vec![ItemId::new("i1")],
        };
        assert_eq!(kept.reconcile(&c, Some(&b)), kept);
        let gone = Selection {
            scene: Some(SceneId::new("deleted")),
            item: Some(ItemId::new("i2")),
            also: Vec::new(),
        };
        assert_eq!(
            gone.reconcile(&c, Some(&b)),
            Selection {
                scene: Some(b.clone()),
                ..Selection::default()
            },
            "an item outside the selected scene is dropped"
        );
        let moved = Selection {
            scene: Some(b.clone()),
            item: Some(ItemId::new("i2")),
            also: vec![ItemId::new("i3")],
        };
        assert_eq!(
            moved.reconcile(&c, None),
            Selection {
                scene: Some(b),
                item: Some(ItemId::new("i3")),
                also: Vec::new(),
            },
            "the next selected item in the scene becomes the primary one"
        );
    }

    /// A drag in a keyframe scene that first gives an item a placement of its own is
    /// noted, with the edits that put it back; one the keyframe already placed, or a
    /// drag in the parent, isn't (#1967).
    #[test]
    fn a_keyframe_notes_items_it_places_for_the_first_time() {
        let engine = MockEngine::new();
        let session = now(Session::open(Rc::new(engine.connect())))
            .unwrap_or_else(|e| panic!("hello failed: {e}"));
        let at = |x: f32| {
            jstream_control::protocol::ItemGeometry::try_new(
                jstream_control::protocol::Vec2::new(x, 100.0).unwrap_or_else(|| panic!("finite")),
                jstream_control::protocol::Size::try_new(200.0, 100.0)
                    .unwrap_or_else(|e| panic!("size: {e:?}")),
            )
            .unwrap_or_else(|e| panic!("geometry: {e:?}"))
        };
        let item = |id: &str| Edit::ItemAdd {
            scene_id: "a".into(),
            item_id: id.into(),
            source_id: "red".into(),
            transform: None,
            geometry: Some(at(100.0)),
            opacity: None,
            blend: None,
        };
        let edits = vec![
            Edit::SceneCreate {
                scene_id: "a".into(),
                name: "Set".into(),
                role: None,
            },
            Edit::SourceCreate {
                source_id: "red".into(),
                name: "Red".into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            },
            item("i1"),
            item("i2"),
            Edit::SceneCreateVariant {
                scene_id: "k".into(),
                variant_of: "a".into(),
                name: "Wide".into(),
            },
            Edit::ItemSetGeometry {
                item_id: "i2".into(),
                scene_id: Some("k".into()),
                geometry: at(300.0),
            },
        ];
        now(apply(&session, edits, None)).unwrap_or_else(|e| panic!("batch failed: {e}"));
        let c = now(query(&session, Query::StateGet))
            .ok()
            .and_then(Collection::from_result)
            .unwrap_or_else(|| panic!("no state"));
        let (a, k) = (SceneId::new("a"), SceneId::new("k"));
        let (i1, i2) = (ItemId::new("i1"), ItemId::new("i2"));
        let both = [i1.clone(), i2.clone()];
        assert_eq!(newly_placed(&c, &k, &both), vec![i1.clone()]);
        assert!(newly_placed(&c, &k, std::slice::from_ref(&i2)).is_empty());
        assert!(
            newly_placed(&c, &a, &both).is_empty(),
            "the parent has no overrides"
        );
        assert_eq!(
            newly_placed_note(&c, std::slice::from_ref(&i1), "Wide"),
            "“Red” moved in “Wide” only: glides to and from it move it too"
        );
        assert_eq!(
            newly_placed_note(&c, &both, "Wide"),
            "2 items moved in “Wide” only: glides to and from it move them too"
        );
        assert_eq!(
            unplace_edits(&k, std::slice::from_ref(&i1)),
            vec![Edit::ItemClearOverride {
                scene_id: k,
                item_id: i1,
                field: OverrideField::Geometry,
            }]
        );
    }

    /// A keyframe scene shows its parent's items at its overrides; an item is still
    /// found in its own scene, and a selection in the keyframe keeps it.
    #[test]
    fn keyframe_scenes_show_their_parents_items() {
        let engine = MockEngine::new();
        let session = now(Session::open(Rc::new(engine.connect())))
            .unwrap_or_else(|e| panic!("hello failed: {e}"));
        let edits = vec![
            Edit::SceneCreate {
                scene_id: "a".into(),
                name: "Main".into(),
                role: None,
            },
            Edit::SourceCreate {
                source_id: "red".into(),
                name: "Red".into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            },
            Edit::ItemAdd {
                scene_id: "a".into(),
                item_id: "i1".into(),
                source_id: "red".into(),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
            Edit::SceneCreateVariant {
                scene_id: "k".into(),
                variant_of: "a".into(),
                name: "Keyframe 1".into(),
            },
            Edit::ItemSetVisible {
                item_id: "i1".into(),
                scene_id: Some("k".into()),
                visible: false,
            },
        ];
        now(apply(&session, edits, None)).unwrap_or_else(|e| panic!("batch failed: {e}"));
        let c = now(query(&session, Query::StateGet))
            .ok()
            .and_then(Collection::from_result)
            .unwrap_or_else(|| panic!("no state"));
        let (a, k) = (SceneId::new("a"), SceneId::new("k"));
        let i1 = ItemId::new("i1");
        assert!(c.is_keyframe(&k) && !c.is_keyframe(&a));
        assert_eq!(c.parent_of(&k).map(|p| p.name.as_str()), Some("Main"));
        assert_eq!(c.keyframes_of(&a).count(), 1);
        let (home, item) = c.item(&i1).unwrap_or_else(|| panic!("no i1"));
        assert_eq!((home.scene_id.as_str(), item.visible), ("a", true));
        let (shown, item) = c.item_in(Some(&k), &i1).unwrap_or_else(|| panic!("no i1"));
        assert_eq!((shown.scene_id.as_str(), item.visible), ("k", false));
        let selected = Selection {
            scene: Some(k.clone()),
            item: Some(i1.clone()),
            also: Vec::new(),
        };
        assert_eq!(selected.reconcile(&c, None), selected);
        let keyframe = c.scene(&k).unwrap_or_else(|| panic!("no k"));
        assert_eq!(
            reset_edits(keyframe),
            vec![Edit::ItemClearOverride {
                scene_id: k.clone(),
                item_id: i1,
                field: OverrideField::Visible,
            }]
        );
    }

    /// A keyframe shows the children of the groups in its parent's tree at its
    /// overrides, through groups only, and keeps one selected (#846, protocol 0.55).
    #[test]
    fn keyframe_scenes_show_their_groups_children() {
        let engine = MockEngine::new();
        let session = now(Session::open(Rc::new(engine.connect())))
            .unwrap_or_else(|e| panic!("hello failed: {e}"));
        let scene = |id: &str, role: Option<SceneRole>| Edit::SceneCreate {
            scene_id: id.into(),
            name: id.to_uppercase(),
            role,
        };
        let source = |id: &str, kind: SourceKind| Edit::SourceCreate {
            source_id: id.into(),
            name: id.into(),
            kind,
            settings: Settings::new(),
            duplicated_from: None,
        };
        let item = |scene: &str, id: &str, source: &str| Edit::ItemAdd {
            scene_id: scene.into(),
            item_id: id.into(),
            source_id: source.into(),
            transform: None,
            geometry: None,
            opacity: None,
            blend: None,
        };
        let nests = |id: &str| SourceKind::Scene {
            scene_id: id.into(),
        };
        // Main places group G (which holds `c` and nests group H with `d`) and the plain
        // scene S with `e`; K is Main's keyframe.
        let edits = vec![
            scene("main", None),
            scene("g", Some(SceneRole::Group)),
            scene("h", Some(SceneRole::Group)),
            scene("s", None),
            source(
                "red",
                SourceKind::Builtin {
                    kind: "color".into(),
                },
            ),
            source("n-g", nests("g")),
            source("n-h", nests("h")),
            source("n-s", nests("s")),
            item("main", "ig", "n-g"),
            item("main", "is", "n-s"),
            item("g", "c", "red"),
            item("g", "ih", "n-h"),
            item("h", "d", "red"),
            item("s", "e", "red"),
            Edit::SceneCreateVariant {
                scene_id: "k".into(),
                variant_of: "main".into(),
                name: "Keyframe 1".into(),
            },
            Edit::ItemSetVisible {
                item_id: "d".into(),
                scene_id: Some("k".into()),
                visible: false,
            },
        ];
        now(apply(&session, edits, None)).unwrap_or_else(|e| panic!("batch failed: {e}"));
        let c = now(query(&session, Query::StateGet))
            .ok()
            .and_then(Collection::from_result)
            .unwrap_or_else(|| panic!("no state"));
        let k = SceneId::new("k");
        let ids = |items: &[jstream_control::protocol::ItemInfo]| -> Vec<String> {
            let mut ids: Vec<String> = items.iter().map(|i| i.item_id.to_string()).collect();
            ids.sort();
            ids
        };
        // Through the groups only: S isn't a group, so `e` isn't in the tree.
        assert_eq!(
            ids(c.keyframe_children.get(&k).map_or(&[][..], Vec::as_slice)),
            ["c", "d", "ih"]
        );
        let d = ItemId::new("d");
        let (shown, child) = c.item_in(Some(&k), &d).unwrap_or_else(|| panic!("no d"));
        assert_eq!((shown.scene_id.as_str(), child.visible), ("k", false));
        let (home, own) = c.item(&d).unwrap_or_else(|| panic!("no d"));
        assert_eq!((home.scene_id.as_str(), own.visible), ("h", true));
        assert!(c.keyframe_child(&k, &ItemId::new("e")).is_none());
        assert!(c.keyframe_child(&SceneId::new("main"), &d).is_none());
        // Selected in the keyframe, a group's child stays selected; `e` doesn't.
        let selected = |item: &str| Selection {
            scene: Some(k.clone()),
            item: Some(ItemId::new(item)),
            also: Vec::new(),
        };
        assert_eq!(selected("d").reconcile(&c, None), selected("d"));
        assert_eq!(selected("e").reconcile(&c, None).item, None);
        // Reset to the parent clears the child's override too.
        let keyframe = c.scene(&k).unwrap_or_else(|| panic!("no k"));
        assert_eq!(
            reset_edits(keyframe),
            vec![Edit::ItemClearOverride {
                scene_id: k.clone(),
                item_id: d,
                field: OverrideField::Visible,
            }]
        );
    }

    #[test]
    fn items_are_added_and_removed() {
        let one = Selection::default().with_items([ItemId::new("i1")]);
        let two = one.toggled(&ItemId::new("i2"));
        assert_eq!(two.item, Some(ItemId::new("i2")));
        assert_eq!(two.also, vec![ItemId::new("i1")]);
        assert!(two.contains(&ItemId::new("i1")) && two.contains(&ItemId::new("i2")));
        let back = two.toggled(&ItemId::new("i2"));
        assert_eq!(back, one, "removing the primary item promotes the next");
        assert_eq!(back.toggled(&ItemId::new("i1")), Selection::default());
        let dup = Selection::default().with_items(["a", "b", "a"].map(ItemId::new));
        assert_eq!(dup.items().count(), 2);
    }

    #[test]
    fn delete_plans_are_summarised() {
        let target = Edit::SourceDelete {
            source_id: "s".into(),
        };
        assert_eq!(plan_summary(std::slice::from_ref(&target)), None);
        let mut patch = Settings::new();
        patch.insert("mask", json!(null));
        let edits = vec![
            Edit::ItemRemove {
                item_id: "i1".into(),
            },
            Edit::ItemRemove {
                item_id: "i2".into(),
            },
            Edit::SourceSetSettings {
                source_id: "t".into(),
                patch,
            },
            target,
        ];
        assert_eq!(
            plan_summary(&edits).as_deref(),
            Some("This also removes 2 items, clears 1 setting that refers to it.")
        );
        // A folder's plan moves what it holds up to its parent.
        let edits = vec![
            Edit::SceneSetFolder {
                scene_id: "a".into(),
                folder_id: None,
            },
            Edit::SceneSetFolder {
                scene_id: "b".into(),
                folder_id: None,
            },
            Edit::FolderSetParent {
                folder_id: "inner".into(),
                parent: None,
            },
            Edit::FolderDelete {
                folder_id: "outer".into(),
            },
        ];
        assert_eq!(
            plan_summary(&edits).as_deref(),
            Some("This also moves 2 scenes and 1 folder up a level.")
        );
    }

    /// An engine whose connection closed: every call fails.
    struct Closed;

    impl Control for Closed {
        fn hello(&self, _: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
            panic!("the session is already open")
        }

        fn call(&self, _: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
            Box::pin(std::future::ready(Err(ControlError::Disconnected {
                reason: "the engine closed the connection".into(),
            })))
        }

        fn events(&self) -> EventStream {
            Box::pin(futures_util::stream::empty())
        }
    }

    /// An engine that lists no kinds offers none, quietly; a failed `kind.list` offers
    /// none either, but says why in the problem bar (#401).
    #[test]
    fn a_failed_kind_list_is_reported() {
        let engine = MockEngine::new();
        let session = now(Session::open(Rc::new(engine.connect())))
            .unwrap_or_else(|e| panic!("hello failed: {e}"));
        let studio = Studio::new();
        studio.take_kinds(now(list_kinds(&session)));
        assert_eq!(studio.kinds.get_untracked(), Some(Vec::new()));
        assert_eq!(
            studio.problem.get_untracked(),
            None,
            "no kinds is no problem"
        );

        let studio = Studio::new();
        let closed = Session {
            control: Rc::new(Closed),
            welcome: session.welcome,
        };
        studio.take_kinds(now(list_kinds(&closed)));
        assert_eq!(studio.kinds.get_untracked(), Some(Vec::new()));
        let problem = studio.problem.get_untracked().unwrap_or_default();
        assert!(
            problem.contains("the engine closed the connection"),
            "{problem:?}"
        );
    }

    /// An engine holding `fx/blur` quarantined until `effect.enable` lifts it, which
    /// refuses the action when `refuse`.
    struct Quarantine {
        held: std::sync::Mutex<bool>,
        enabled: std::sync::Mutex<Vec<String>>,
        refuse: bool,
    }

    impl Quarantine {
        fn session(refuse: bool) -> (Session, Rc<Quarantine>) {
            let engine = MockEngine::new();
            let welcome = now(Session::open(Rc::new(engine.connect())))
                .unwrap_or_else(|e| panic!("hello failed: {e}"))
                .welcome;
            let control = Rc::new(Quarantine {
                held: std::sync::Mutex::new(true),
                enabled: std::sync::Mutex::new(Vec::new()),
                refuse,
            });
            let session = Session {
                control: control.clone(),
                welcome,
            };
            (session, control)
        }
    }

    impl Control for Quarantine {
        fn hello(&self, _: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
            panic!("the session is already open")
        }

        fn call(&self, call: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
            let held = &mut *self.held.lock().expect("not poisoned");
            let result = match call {
                Call::Action {
                    action: Action::EffectEnable { kind_id },
                } if self.refuse => Err(ControlError::from(ProtocolError::invalid_argument(
                    "kind_id",
                    format!("no effect pack has a kind `{kind_id}`"),
                ))),
                Call::Action {
                    action: Action::EffectEnable { kind_id },
                } => {
                    *held = false;
                    self.enabled.lock().expect("not poisoned").push(kind_id);
                    Ok(CallResult::action())
                }
                Call::Query {
                    query: Query::KindList,
                } => Ok(CallResult::Query {
                    result: QueryResult::KindList {
                        kinds: vec![KindSummary {
                            kind_id: "fx/blur".into(),
                            category: KindCategory::VideoFilter,
                            name: "Blur".into(),
                            version: 1,
                            quarantined: *held,
                        }],
                    },
                }),
                other => panic!("unexpected call {other:?}"),
            };
            Box::pin(std::future::ready(result.map(|result| Response {
                id: RequestId::new("req_1"),
                result,
            })))
        }

        fn events(&self) -> EventStream {
            Box::pin(futures_util::stream::empty())
        }
    }

    /// Re-enabling a quarantined effect sends `effect.enable` for its kind and re-reads
    /// the kinds, so its badge goes; a refusal shows in the problem bar and keeps the
    /// kinds read before.
    #[test]
    fn re_enabling_an_effect_lifts_its_quarantine() {
        let held = |studio: &Studio| {
            studio.kinds.with_untracked(|k| {
                crate::panels::filters::quarantined(k.as_deref().unwrap_or_default(), "fx/blur")
            })
        };
        let (session, engine) = Quarantine::session(false);
        let studio = Studio::new();
        studio.take_kinds(now(list_kinds(&session)));
        assert!(held(&studio));
        now(studio.lift(&session, "fx/blur".into()));
        assert_eq!(*engine.enabled.lock().expect("not poisoned"), ["fx/blur"]);
        assert!(!held(&studio), "the kinds were read again");
        assert_eq!(studio.problem.get_untracked(), None);

        let (session, _) = Quarantine::session(true);
        let studio = Studio::new();
        studio.take_kinds(now(list_kinds(&session)));
        now(studio.lift(&session, "fx/blur".into()));
        assert!(held(&studio), "still quarantined");
        let problem = studio.problem.get_untracked().unwrap_or_default();
        assert!(problem.contains("no effect pack has"), "{problem:?}");
    }

    #[test]
    fn fresh_ids_skip_taken_ones() {
        let mut next = 0;
        let taken = |id: &str| id == "scene-c1-1";
        assert_eq!(fresh_id("scene", "c1", &mut next, taken), "scene-c1-2");
        assert_eq!(fresh_id("scene", "c1", &mut next, taken), "scene-c1-3");
    }

    /// Outside studio mode a click puts the scene on program; in it, on preview.
    #[test]
    fn a_click_on_a_scene_switches_or_previews_it() {
        use jstream_control::protocol::Action;
        let b = SceneId::new("b");
        assert_eq!(
            scene_click(false, &b),
            Action::SceneSwitch {
                scene_id: b.clone(),
                preset_id: None,
                via: Vec::new()
            }
        );
        assert_eq!(
            scene_click(true, &b),
            Action::StudioSetPreview { scene_id: b }
        );
    }

    /// Only a `scene.switch` shows its scene on program before the engine confirms it;
    /// a preview, which leaves the program, doesn't.
    #[test]
    fn only_a_switch_moves_the_program_before_the_engine_answers() {
        let b = SceneId::new("b");
        assert_eq!(optimistic_program(&scene_click(false, &b)), Some(b.clone()));
        let named = Action::SceneSwitch {
            scene_id: b.clone(),
            preset_id: Some("fade".into()),
            via: Vec::new(),
        };
        assert_eq!(optimistic_program(&named), Some(b.clone()));
        assert_eq!(optimistic_program(&scene_click(true, &b)), None);
        assert_eq!(
            optimistic_program(&Action::SceneZoomCamera {
                scene_id: b,
                steps: 1
            }),
            None
        );
    }

    /// In studio mode the canvas is the preview side: a new preview scene (the old
    /// program, swapped back after a transition) is shown there, and a switch leaves it.
    /// When the preview didn't move or is shown already, the canvas stays.
    #[test]
    fn in_studio_mode_the_canvas_follows_a_new_preview_scene() {
        let (a, b) = (SceneId::new("a"), SceneId::new("b"));
        let same = (Some(&b), Some(&b));
        assert_eq!(
            followed_scene(true, (Some(&a), Some(&b)), (Some(&b), Some(&a)), Some(&b)),
            Some(a.clone()),
            "a swap after a transition"
        );
        assert_eq!(
            followed_scene(true, (Some(&a), Some(&b)), same, Some(&a)),
            None,
            "a switch keeps the preview side on preview"
        );
        assert_eq!(
            followed_scene(true, same, (Some(&a), Some(&a)), Some(&b)),
            None,
            "the preview didn't move: the scene the canvas shows was picked since"
        );
        assert_eq!(
            followed_scene(true, same, (Some(&b), Some(&a)), Some(&a)),
            None
        );
        assert_eq!(followed_scene(true, same, (Some(&b), None), Some(&b)), None);
        assert_eq!(followed_scene(true, same, (None, Some(&a)), None), Some(a));
    }

    /// Outside studio mode the canvas stands for program: every new program scene is
    /// shown there, whatever switched it (#1733), and a new preview scene isn't.
    #[test]
    fn outside_studio_mode_the_canvas_follows_every_new_program_scene() {
        let (a, b) = (SceneId::new("a"), SceneId::new("b"));
        let still = (Some(&a), Some(&a));
        assert_eq!(
            followed_scene(false, (Some(&a), Some(&b)), still, Some(&a)),
            Some(b.clone()),
            "a hotkey, a trigger or another client switched"
        );
        assert_eq!(
            followed_scene(false, (Some(&a), Some(&b)), still, None),
            Some(b.clone())
        );
        assert_eq!(
            followed_scene(false, (Some(&a), Some(&b)), still, Some(&b)),
            None,
            "a click shows its scene already"
        );
        assert_eq!(
            followed_scene(false, (Some(&b), Some(&b)), still, Some(&a)),
            None,
            "program didn't move: a nested scene opened since stays"
        );
        assert_eq!(
            followed_scene(false, (Some(&b), Some(&b)), (Some(&b), Some(&a)), Some(&b)),
            None,
            "another client's preview is not this canvas's"
        );
        assert_eq!(
            followed_scene(false, (Some(&a), None), still, Some(&a)),
            None
        );
    }

    /// A Play, a seek or a Stop shows at once; a play that waits, and anything else,
    /// waits for the engine.
    #[test]
    fn a_timeline_action_shows_at_once_unless_it_waits() {
        use jstream_control::protocol::TimelineId;
        let id = TimelineId::new("seq_1");
        let play = |delay_ms| Action::TimelinePlay {
            timeline_id: id.clone(),
            delay_ms,
        };
        assert_eq!(
            optimistic_timeline(&play(None)),
            Some((id.clone(), Some(0)))
        );
        assert_eq!(
            optimistic_timeline(&play(Some(0))),
            Some((id.clone(), Some(0)))
        );
        assert_eq!(optimistic_timeline(&play(Some(500))), None);
        let seek = Action::TimelineSeek {
            timeline_id: id.clone(),
            at_ms: 1200,
        };
        assert_eq!(optimistic_timeline(&seek), Some((id.clone(), Some(1200))));
        let stop = Action::TimelineStop {
            timeline_id: id.clone(),
        };
        assert_eq!(optimistic_timeline(&stop), Some((id, None)));
        let switch = Action::SceneSwitch {
            scene_id: SceneId::new("main"),
            preset_id: None,
            via: Vec::new(),
        };
        assert_eq!(optimistic_timeline(&switch), None);
    }

    /// A `studio.get` answer that a `studio.changed` overtook is stale, and dropped;
    /// one that nothing overtook is kept.
    #[test]
    fn a_studio_get_answer_overtaken_by_an_event_is_dropped() {
        let (main, intro) = (SceneId::new("main"), SceneId::new("intro"));
        let studio = Studio::new();
        let asked = studio.studio_seq.get_value();
        studio.studio_changed(Some(main.clone()), Some(intro.clone()));
        assert!(!studio.take_studio(asked, Some(main.clone()), Some(main.clone())));
        assert_eq!(studio.preview.get_untracked(), Some(intro.clone()));

        let asked = studio.studio_seq.get_value();
        assert!(studio.take_studio(asked, Some(intro.clone()), Some(main.clone())));
        assert_eq!(studio.program.get_untracked(), Some(intro));
        assert_eq!(studio.preview.get_untracked(), Some(main));
    }

    #[test]
    fn a_scene_s_hotkey_is_the_binding_that_switches_to_it() {
        use jstream_control::protocol::{Action, Chord, HotkeyBinding};
        let switch = |id: &str| Action::SceneSwitch {
            scene_id: SceneId::new(id),
            preset_id: None,
            via: Vec::new(),
        };
        let c = Collection {
            hotkeys: vec![
                HotkeyBinding::new(Chord::new("F1"), &switch("a")),
                HotkeyBinding::new(Chord::new("F2"), &switch("b")),
            ],
            ..Collection::default()
        };
        let chord = |id: &str| {
            c.scene_hotkey(&SceneId::new(id))
                .map(|b| b.chord.as_str().to_owned())
        };
        assert_eq!(chord("b").as_deref(), Some("F2"));
        assert_eq!(chord("c"), None);
    }
}
